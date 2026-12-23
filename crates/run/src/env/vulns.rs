//! Known vulnerabilities of the project's packages, from the public database of osv.dev.
//!
//! What goes out: the name and version of each package, and nothing else. Packages that were
//! installed from a folder, Git or a build of one's own are left out. When the project or pip
//! uses another package index, only packages the project's `uv.lock` ascribes to pypi.org are
//! asked about: any other name may be private.
//!
//! The answers are kept in one file with their date, so they are there without a network too.
//! Sending the requests is the caller's part ([`Send`]).

use super::declared::{self, Declared};
use super::installed;
use super::packages::{normalize, PYPI};
use super::version::Version;
use super::versions::{self, dependencies};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Sends a request to this address: a POST with a JSON body, or a GET. The answer's text.
pub type Send<'a> = &'a (dyn Fn(&str, Option<String>) -> Result<String, String> + Sync);

/// Who is asked, as the question to the user names it.
pub const SITE: &str = "osv.dev";
const API: &str = "https://api.osv.dev/v1";
/// How long an answer is used before the database is asked again.
const FRESH: Duration = Duration::from_secs(12 * 3600);
const KEEP: Duration = Duration::from_secs(90 * 24 * 3600);
/// The most packages the database takes at once.
const BATCH: usize = 1000;
/// Descriptions fetched by one check, a few at a time.
const MAX_DETAILS: usize = 400;
const AT_ONCE: usize = 6;

/// A package as it is asked about.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Package {
    /// Normalized.
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Packages {
    pub list: Vec<Package>,
    /// Packages that are not asked about.
    pub private: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vulnerability {
    pub id: String,
    pub aliases: Vec<String>,
    pub summary: String,
    /// `CRITICAL`, `HIGH`, `MODERATE`, `LOW`, or empty.
    pub severity: String,
    modified: String,
    withdrawn: bool,
    /// By normalized name: ranges (from, fixed).
    ranges: BTreeMap<String, Vec<(String, Option<String>)>>,
}

impl Vulnerability {
    /// The name people know it by.
    pub fn title(&self) -> &str {
        self.aliases.iter().find(|a| a.starts_with("CVE-")).unwrap_or(&self.id)
    }

    /// The first version after `v` without it.
    fn fixed(&self, package: &str, v: &Version) -> Option<(Version, String)> {
        let ranges = self.ranges.get(package)?;
        let fixes = ranges.iter().filter(|(from, _)| from == "0" || Version::parse(from).is_some_and(|f| f <= *v));
        fixes.filter_map(|(_, f)| f.as_ref().and_then(|f| Some((Version::parse(f)?, f.clone())))).filter(|(f, _)| f > v).min_by(|a, b| a.0.cmp(&b.0))
    }
}

/// A package with vulnerabilities.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub package: Package,
    pub vulnerabilities: Vec<Vulnerability>,
    /// The lowest version without any of them; `None` when one has no fix yet.
    pub fixed: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub findings: Vec<Finding>,
    /// When the oldest of the answers was given (seconds since 1970); `None` without any.
    pub at: Option<u64>,
    /// Packages nothing is known of, because the database could not be reached.
    pub unknown: usize,
    pub asked: usize,
    pub private: usize,
    pub error: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    /// `name@version` → when, and the ids found.
    packages: BTreeMap<String, (u64, Vec<String>)>,
    vulnerabilities: BTreeMap<String, Vulnerability>,
}

fn cache_file() -> PathBuf {
    platform::dirs::config_dir().join("vulnerabilities.json")
}

/// The address of the database: a local one in tests.
fn api() -> Option<String> {
    match std::env::var("LITEBRISK_IDE_OSV_API") {
        Ok(url) => Some(url),
        Err(_) => (!super::offline()).then(|| API.into()),
    }
}

/// `==1.2` in a requirement.
fn pinned(spec: &str) -> Option<String> {
    let v = spec.split_once("==")?.1.trim_start_matches('=').trim_start();
    let end = v.find([',', ';', ' ', ')', '"', '\'']).unwrap_or(v.len());
    Version::parse(&v[..end]).filter(|v| !v.local).map(|_| v[..end].to_string())
}

/// The packages `uv.lock` took from pypi.org.
fn locked_from_pypi(lock: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut name = "";
    for l in lock.lines() {
        if let Some(n) = l.strip_prefix("name = ") {
            name = n.trim_matches('"');
        } else if l.starts_with("source = ") && l.contains("registry = \"https://pypi.org/simple") {
            out.insert(normalize(name));
        }
    }
    out
}

/// The packages of the project: the installed ones, and pinned ones that are not. Blocks.
pub fn packages(python: Option<&Path>, root: &Path) -> Packages {
    let mut found: BTreeMap<String, (String, bool)> = BTreeMap::new();
    for (name, d) in python.and_then(installed::dists).unwrap_or_default() {
        let own = d.is_direct() || Version::parse(&d.version).is_none_or(|v| v.local);
        found.insert(name, (d.version, own));
    }
    let mut elsewhere = python.is_some_and(|p| versions::public_index(p, root).is_none_or(|i| i != PYPI && !i.starts_with("file:")));
    for f in declared::files(root) {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        elsewhere |= dependencies(&f, &text).private;
        for d in declared::declared(&f, &text) {
            if let Some(v) = pinned(&d.spec).filter(|_| !d.spec.contains('@')) {
                found.entry(normalize(&d.name)).or_insert((v, false));
            }
        }
    }
    let public = if elsewhere { Some(locked_from_pypi(&std::fs::read_to_string(root.join("uv.lock")).unwrap_or_default())) } else { None };
    let mut out = Packages::default();
    for (name, (version, own)) in found {
        if own || public.as_ref().is_some_and(|p| !p.contains(&name)) {
            out.private += 1;
        } else {
            out.list.push(Package { name, version });
        }
    }
    out
}

fn vulnerability(v: &Value) -> Option<Vulnerability> {
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let mut ranges: BTreeMap<String, Vec<(String, Option<String>)>> = BTreeMap::new();
    for a in v.get("affected").and_then(Value::as_array).into_iter().flatten() {
        let p = &a["package"];
        let Some(name) = p["name"].as_str().filter(|_| p["ecosystem"] == "PyPI") else { continue };
        let list = ranges.entry(normalize(name)).or_default();
        for r in a.get("ranges").and_then(Value::as_array).into_iter().flatten().filter(|r| r["type"] == "ECOSYSTEM") {
            let mut from = "0".to_string();
            let mut open = false;
            for e in r.get("events").and_then(Value::as_array).into_iter().flatten() {
                if let Some(i) = e["introduced"].as_str() {
                    (from, open) = (i.to_string(), true);
                } else if let Some(f) = e["fixed"].as_str() {
                    list.push((from.clone(), Some(f.to_string())));
                    open = false;
                }
            }
            if open {
                list.push((from, None));
            }
        }
    }
    let details = text("details");
    let summary = Some(text("summary")).filter(|s| !s.is_empty()).unwrap_or_else(|| details.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim().chars().take(200).collect());
    Some(Vulnerability {
        id: Some(text("id")).filter(|i| !i.is_empty())?,
        aliases: v.get("aliases").and_then(Value::as_array).into_iter().flatten().filter_map(|a| Some(a.as_str()?.to_string())).collect(),
        summary,
        severity: v["database_specific"]["severity"].as_str().unwrap_or_default().to_uppercase(),
        modified: text("modified"),
        withdrawn: v.get("withdrawn").is_some(),
        ranges,
    })
}

/// An id is put in an address: only what ids are made of.
fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() < 80 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

fn ask(url: &str, wanted: &[&Package], cache: &mut Cache, now: u64, send: Send) -> Result<(), String> {
    let bad = |e: serde_json::Error| format!("{SITE}: {e}");
    let mut details: Vec<(String, String)> = Vec::new();
    for part in wanted.chunks(BATCH) {
        let queries: Vec<Value> = part.iter().map(|p| json!({"package": {"name": p.name, "ecosystem": "PyPI"}, "version": p.version})).collect();
        let answer: Value = serde_json::from_str(&send(&format!("{url}/querybatch"), Some(json!({ "queries": queries }).to_string()))?).map_err(bad)?;
        let results = answer["results"].as_array().filter(|r| r.len() == part.len()).ok_or_else(|| format!("{SITE}: unexpected answer"))?;
        for (p, r) in part.iter().zip(results) {
            let mut ids = Vec::new();
            for v in r["vulns"].as_array().into_iter().flatten() {
                let Some(id) = v["id"].as_str().filter(|i| is_id(i)) else { continue };
                let modified = v["modified"].as_str().unwrap_or_default();
                ids.push(id.to_string());
                let known = cache.vulnerabilities.get(id).is_some_and(|k| k.modified == modified);
                if !known && !details.iter().any(|d| d.0 == id) {
                    details.push((id.to_string(), modified.to_string()));
                }
            }
            cache.packages.insert(format!("{}@{}", p.name, p.version), (now, ids));
        }
    }
    details.truncate(MAX_DETAILS);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let fetch = || {
        let mut got = Vec::new();
        while let Some((id, _)) = details.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            got.push(send(&format!("{url}/vulns/{id}"), None).and_then(|t| serde_json::from_str::<Value>(&t).map_err(bad)));
        }
        got
    };
    let answers: Vec<Result<Value, String>> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..AT_ONCE.min(details.len())).map(|_| s.spawn(fetch)).collect();
        threads.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
    });
    let mut failed = None;
    for a in answers {
        match a {
            Ok(v) => cache.vulnerabilities.extend(vulnerability(&v).map(|v| (v.id.clone(), v))),
            Err(e) => failed = Some(e),
        }
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// What is known about `packages`: from the kept answers, and with `anew` or for those that
/// are missing or old from the database. Blocks.
pub fn check(packages: &Packages, anew: bool, send: Send) -> Report {
    check_with(&cache_file(), api(), packages, anew, versions::now(), send)
}

fn check_with(file: &Path, api: Option<String>, packages: &Packages, anew: bool, now: u64, send: Send) -> Report {
    let mut cache: Cache = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let key = |p: &Package| format!("{}@{}", p.name, p.version);
    let age = |at: u64| Duration::from_secs(now.saturating_sub(at));
    let old = |p: &&Package| anew || cache.packages.get(&key(p)).is_none_or(|(at, ids)| age(*at) >= FRESH || ids.iter().any(|i| !cache.vulnerabilities.contains_key(i)));
    let wanted: Vec<&Package> = packages.list.iter().filter(old).collect();
    let mut error = None;
    if !wanted.is_empty() {
        match &api {
            Some(url) => {
                error = ask(url, &wanted, &mut cache, now, send).err();
                cache.packages.retain(|_, (at, _)| age(*at) < KEEP);
                let used: HashSet<&String> = cache.packages.values().flat_map(|(_, ids)| ids).collect();
                cache.vulnerabilities.retain(|id, _| used.contains(id));
                let written = serde_json::to_vec(&cache).map_err(std::io::Error::from).and_then(|b| platform::fs::write_atomic(file, &b));
                if let Err(e) = written {
                    eprintln!("vulnerable packages: cannot write {}: {e}", file.display());
                }
            }
            None => error = Some(format!("{SITE}: offline")),
        }
    }
    let mut out = Report { asked: packages.list.len(), private: packages.private, error, ..Default::default() };
    for p in &packages.list {
        let Some((at, ids)) = cache.packages.get(&key(p)) else {
            out.unknown += 1;
            continue;
        };
        out.at = Some(out.at.map_or(*at, |o| o.min(*at)));
        let found = ids.iter().filter_map(|i| cache.vulnerabilities.get(i)).filter(|v| !v.withdrawn).cloned().collect();
        out.findings.extend(finding(p, once(found)));
    }
    out
}

/// The same one under several ids (GHSA, PYSEC): the one that says most.
fn once(mut all: Vec<Vulnerability>) -> Vec<Vulnerability> {
    all.sort_by_key(|v| (v.severity.is_empty(), v.id.clone()));
    let mut out: Vec<Vulnerability> = Vec::new();
    for v in all {
        let same = |o: &Vulnerability| o.aliases.contains(&v.id) || v.aliases.iter().any(|a| *a == o.id || o.aliases.contains(a));
        if !out.iter().any(same) {
            out.push(v);
        }
    }
    let grave = |v: &Vulnerability| ["CRITICAL", "HIGH", "MODERATE", "LOW"].iter().position(|s| *s == v.severity).unwrap_or(4);
    out.sort_by_key(grave);
    out
}

fn finding(p: &Package, vulnerabilities: Vec<Vulnerability>) -> Option<Finding> {
    if vulnerabilities.is_empty() {
        return None;
    }
    let v = Version::parse(&p.version);
    // A fix may itself be in the range of another one: go on until none is left.
    let fixed = v.and_then(|v| {
        let mut at: Option<(Version, String)> = None;
        for _ in 0..=vulnerabilities.len() {
            let now = at.as_ref().map_or(&v, |a| &a.0);
            let mut next: Option<(Version, String)> = None;
            for x in &vulnerabilities {
                let affected = x.ranges.get(&p.name).is_none_or(|r| r.iter().any(|(from, to)| {
                    let after = from == "0" || Version::parse(from).is_some_and(|f| f <= *now);
                    after && to.as_ref().and_then(|t| Version::parse(t)).is_none_or(|t| *now < t)
                }));
                if affected {
                    let f = x.fixed(&p.name, now)?;
                    if next.as_ref().is_none_or(|n| f.0 > n.0) {
                        next = Some(f);
                    }
                }
            }
            match next {
                Some(n) => at = Some(n),
                None => return at.map(|a| a.1),
            }
        }
        None
    });
    Some(Finding { package: p.clone(), vulnerabilities, fixed })
}

/// The packages a file declares that have vulnerabilities: where the name stands, and which.
/// A pinned version is what counts there, else the installed one.
pub fn in_file<'a>(path: &Path, text: &str, findings: &'a [Finding]) -> Vec<(Range<usize>, &'a Finding)> {
    let by_name: HashMap<&str, &Finding> = findings.iter().map(|f| (f.package.name.as_str(), f)).collect();
    let mut out = Vec::new();
    for Declared { name, spec, range, .. } in declared::declared(path, text) {
        let Some(f) = by_name.get(normalize(&name).as_str()) else { continue };
        if pinned(&spec).and_then(|v| Version::parse(&v)).is_none_or(|v| Version::parse(&f.package.version).is_some_and(|have| have == v)) {
            let at = range.start + text[range.clone()].find(&name).unwrap_or(0);
            out.push((at..at + name.len(), *f));
        }
    }
    out
}

/// The change to `text` that lets the version `fixed` of `name` in; `None` when it already
/// does or when the file has no version for it.
pub fn update(path: &Path, text: &str, name: &str, fixed: &str) -> Option<(Range<usize>, String)> {
    dependencies(path, text).list.iter().find(|d| d.name == name)?.update_to(fixed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn package(name: &str, version: &str) -> Package {
        Package { name: name.into(), version: version.into() }
    }

    fn osv(id: &str, aliases: &[&str], name: &str, events: Value, severity: &str) -> Value {
        json!({"id": id, "modified": "m1", "aliases": aliases, "summary": format!("about {id}"), "database_specific": {"severity": severity},
            "affected": [{"package": {"name": name, "ecosystem": "PyPI"}, "ranges": [{"type": "ECOSYSTEM", "events": events}, {"type": "GIT", "events": [{"introduced": "0"}, {"fixed": "abc"}]}]}]})
    }

    #[test]
    fn asks_once_and_remembers() {
        let dir = std::env::temp_dir().join(format!("litebrisk-vulns-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("v.json");
        let asked = Mutex::new(Vec::new());
        let send = |url: &str, body: Option<String>| {
            asked.lock().unwrap().push(format!("{url} {}", body.clone().unwrap_or_default()));
            if url.ends_with("/querybatch") {
                return Ok(json!({"results": [{"vulns": [{"id": "GHSA-1", "modified": "m1"}, {"id": "PYSEC-1", "modified": "m1"}, {"id": "../x", "modified": ""}]}, {}]}).to_string());
            }
            let v = if url.ends_with("GHSA-1") {
                osv("GHSA-1", &["CVE-1"], "Old_Pkg", json!([{"introduced": "0"}, {"fixed": "1.4"}, {"introduced": "2.0"}, {"fixed": "2.2"}]), "high")
            } else {
                osv("PYSEC-1", &["CVE-1"], "old-pkg", json!([{"introduced": "0"}, {"fixed": "1.4"}]), "")
            };
            Ok(v.to_string())
        };
        let packages = Packages { list: vec![package("old-pkg", "1.0"), package("fine", "3")], private: 2 };
        let api = || Some("http://127.0.0.1:1/v1".to_string());
        let r = check_with(&file, api(), &packages, false, 1000, &send);
        assert_eq!((r.asked, r.private, r.unknown, r.at, r.error.clone()), (2, 2, 0, Some(1000), None));
        let [f] = &r.findings[..] else { panic!("{r:?}") };
        assert_eq!((f.fixed.as_deref(), f.vulnerabilities.len(), f.vulnerabilities[0].title(), f.vulnerabilities[0].severity.as_str()), (Some("1.4"), 1, "CVE-1", "HIGH"));
        let sent = asked.lock().unwrap().clone();
        assert_eq!(sent.len(), 3);
        assert_eq!(
            sent[0].split_once(' ').map(|(url, body)| (url, serde_json::from_str::<Value>(body).unwrap())),
            Some((
                "http://127.0.0.1:1/v1/querybatch",
                json!({"queries": [
                    {"package": {"ecosystem": "PyPI", "name": "old-pkg"}, "version": "1.0"},
                    {"package": {"ecosystem": "PyPI", "name": "fine"}, "version": "3"},
                ]})
            ))
        );
        // Still fresh; then without a network, with the date of the data.
        assert_eq!(check_with(&file, api(), &packages, false, 2000, &|_, _| panic!("asked again")), r);
        let later = 1000 + 13 * 3600;
        let off = check_with(&file, api(), &packages, false, later, &|_, _| Err("no network".into()));
        assert_eq!((off.findings.len(), off.at, off.error.as_deref()), (1, Some(1000), Some("no network")));
        let new = Packages { list: vec![package("new", "1")], private: 0 };
        let none = check_with(&file, None, &new, false, later, &|_, _| panic!("offline"));
        assert_eq!((none.unknown, none.at, none.error.is_some()), (1, None, true));
        let odd = check_with(&file, api(), &new, true, later, &|_, _| Ok("<html>".into()));
        assert!(odd.error.is_some() && odd.findings.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_fixed_version_has_none_of_them() {
        let v = |id: &str, events: Value| vulnerability(&osv(id, &[], "x", events, "")).unwrap();
        let fixed = |list: Vec<Vulnerability>| finding(&package("x", "1.5"), list).unwrap().fixed;
        assert_eq!(fixed(vec![v("a", json!([{"introduced": "0"}, {"fixed": "2.0"}])), v("b", json!([{"introduced": "1.9"}, {"fixed": "2.1.3"}]))]).as_deref(), Some("2.1.3"));
        assert_eq!(fixed(vec![v("a", json!([{"introduced": "0"}, {"fixed": "2.0"}])), v("b", json!([{"introduced": "1.0"}]))]), None);
        assert!(finding(&package("x", "1"), vec![]).is_none());
    }

    #[test]
    fn private_packages_stay_here() {
        assert_eq!(locked_from_pypi("[[package]]\nname = \"A_b\"\nversion = \"1\"\nsource = { registry = \"https://pypi.org/simple\" }\n[[package]]\nname = \"own\"\nsource = { registry = \"https://corp/simple\" }\n"), HashSet::from(["a-b".to_string()]));
        let root = std::env::temp_dir().join(format!("litebrisk-vulns-private-й-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("requirements.txt"), "requests==2.0\r\nloose>=1\r\nown==1+corp\r\n").unwrap();
        assert_eq!(packages(None, &root), Packages { list: vec![package("requests", "2.0")], private: 0 });
        std::fs::write(root.join("requirements.txt"), "--extra-index-url https://corp/simple\nrequests==2.0\n").unwrap();
        assert_eq!(packages(None, &root), Packages { list: vec![], private: 1 });
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn places_in_files() {
        let f = Finding { package: package("old-pkg", "1.0"), vulnerabilities: vec![], fixed: Some("1.4".into()) };
        let t = "# x\nOld.Pkg==1.0  # why\nold_pkg==1.2\nold-pkg\n";
        let p = Path::new("requirements.txt");
        assert_eq!(in_file(p, t, std::slice::from_ref(&f)).into_iter().map(|(r, _)| &t[r]).collect::<Vec<_>>(), ["Old.Pkg", "old-pkg"]);
        assert_eq!(update(p, t, "old-pkg", "1.4"), Some((13..16, "1.4".into())));
        let t = "[project]\ndependencies = [\"old_pkg>=1.0\"]\n";
        let p = Path::new("pyproject.toml");
        assert_eq!(in_file(p, t, &[f]).into_iter().map(|(r, _)| &t[r]).collect::<Vec<_>>(), ["old_pkg"]);
        assert_eq!(update(p, t, "old-pkg", "1.4").map(|e| e.1), Some("1.4".into()));
    }
}
