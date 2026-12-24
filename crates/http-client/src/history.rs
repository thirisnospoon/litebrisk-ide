//! The last responses, kept so they can be opened again after a restart: one JSON file per
//! response and an `index.json` listing them (newest first) in a folder the caller picks
//! (the project state folder's `http-responses`). Only the newest [`KEEP`] stay, fewer when
//! one request has many ([`KEEP_EACH`]) or all are large ([`MAX_TOTAL`]).
//!
//! Secrets are not saved: the values of headers and URL parameters that may carry one are
//! replaced by [`MASK`]. What a server puts into its answer's body is saved as it came.

use crate::client::is_credential;
use crate::{Cancel, Prepared, Request};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const KEEP: usize = 200;
/// Of one request.
pub const KEEP_EACH: usize = 20;
/// Bytes of all saved responses together.
const MAX_TOTAL: u64 = 64 << 20;
pub const MASK: &str = "•••";
const INDEX: &str = "index.json";
/// A body longer than this is saved cut.
pub const MAX_SAVED_BODY: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    /// Milliseconds since the epoch when the request was sent; also the file name.
    pub id: u64,
    /// The `.http` file, relative to the project.
    pub file: String,
    /// The request's line in it.
    pub line: usize,
    pub title: String,
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub reason: String,
    /// The request failed: why (no status then).
    pub error: Option<String>,
    pub elapsed_ms: u64,
    /// Body size in bytes as received.
    pub size: usize,
    pub request_headers: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    /// Empty in the index; the body as text (lossy for binary bodies) when loaded.
    pub body: Vec<u8>,
}

impl Saved {
    /// Sends `ready`, made of `r` by [`crate::prepare`], and tells how it went; `id` is the time
    /// it is sent at. `sign` adds what is not to be kept: it changes the request after its
    /// headers were noted.
    pub fn exchange(id: u64, r: &Request, ready: Result<Prepared, String>, sign: impl FnOnce(&mut Prepared) -> Result<(), String>, cancel: &Cancel) -> Saved {
        let mut s = Saved { id, line: r.line, title: r.title(), method: r.method.clone(), url: r.url.clone(), ..Default::default() };
        let sent = ready.and_then(|mut p| {
            s.url = p.url.clone();
            s.request_headers = p.headers.clone();
            sign(&mut p)?;
            crate::send(&p, cancel)
        });
        match sent {
            Ok(resp) => {
                s.status = Some(resp.status);
                s.reason = resp.reason;
                s.elapsed_ms = resp.elapsed.as_millis() as u64;
                s.size = resp.body.len();
                s.headers = resp.headers;
                s.body = resp.body;
            }
            Err(e) => s.error = Some(e),
        }
        s
    }
}

fn pairs(v: &[(String, String)]) -> Value {
    Value::Array(v.iter().map(|(k, v)| json!([k, v])).collect())
}

fn from_pairs(v: Option<&Value>) -> Vec<(String, String)> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let p = p.as_array()?;
                    Some((p.first()?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

impl Saved {
    /// Is it an answer to the same request, wherever that has moved in its file?
    pub fn same_request(&self, other: &Saved) -> bool {
        (&self.file, &self.method, &self.title) == (&other.file, &other.method, &other.title)
    }

    fn without_secrets(&self) -> Saved {
        Saved { url: masked_url(&self.url), headers: masked_headers(&self.headers), request_headers: masked_headers(&self.request_headers), ..self.clone() }
    }

    fn meta(&self) -> Value {
        json!({
            "id": self.id, "file": self.file, "line": self.line, "title": self.title, "method": self.method, "url": self.url,
            "status": self.status, "reason": self.reason, "error": self.error, "elapsed_ms": self.elapsed_ms, "size": self.size,
        })
    }

    fn full(&self) -> Value {
        let mut v = self.meta();
        let body = &self.body[..self.body.len().min(MAX_SAVED_BODY)];
        v["request_headers"] = pairs(&self.request_headers);
        v["headers"] = pairs(&self.headers);
        v["body"] = Value::String(String::from_utf8_lossy(body).into_owned());
        v
    }

    fn from_json(v: &Value) -> Option<Saved> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        Some(Saved {
            id: v.get("id")?.as_u64()?,
            file: s("file"),
            line: n("line") as usize,
            title: s("title"),
            method: s("method"),
            url: s("url"),
            status: v.get("status").and_then(Value::as_u64).and_then(|s| u16::try_from(s).ok()),
            reason: s("reason"),
            error: v.get("error").and_then(Value::as_str).map(str::to_string),
            elapsed_ms: n("elapsed_ms"),
            size: n("size") as usize,
            request_headers: from_pairs(v.get("request_headers")),
            headers: from_pairs(v.get("headers")),
            body: v.get("body").and_then(Value::as_str).map(|b| b.as_bytes().to_vec()).unwrap_or_default(),
        })
    }
}

/// `Authorization: Bearer •••`: the value of a header that may be a secret, without it.
pub fn masked_headers(h: &[(String, String)]) -> Vec<(String, String)> {
    h.iter()
        .map(|(k, v)| {
            let scheme = v.split_once(' ').map(|(s, _)| s).filter(|s| ["basic", "bearer", "digest", "token"].iter().any(|x| s.eq_ignore_ascii_case(x)));
            let v = match (is_credential(k), scheme) {
                (true, Some(s)) => format!("{s} {MASK}"),
                (true, None) => MASK.to_string(),
                _ => v.clone(),
            };
            (k.clone(), v)
        })
        .collect()
}

/// A URL without its password and the parameters that may be secrets.
pub fn masked_url(url: &str) -> String {
    let (url, fragment) = url.split_once('#').map_or((url, None), |(u, f)| (u, Some(f)));
    let (place, query) = url.split_once('?').map_or((url, None), |(p, q)| (p, Some(q)));
    let mut out = place.to_string();
    if let Some((scheme, rest)) = place.split_once("://") {
        let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        if let Some((user, host)) = host.rsplit_once('@') {
            out = format!("{scheme}://{}:{MASK}@{host}{path}", user.split(':').next().unwrap_or(""));
        }
    }
    if let Some(q) = query {
        let pairs = q.split('&').map(|p| match p.split_once('=') {
            Some((k, _)) if is_credential(k) => format!("{k}={MASK}"),
            _ => p.to_string(),
        });
        out.push('?');
        out.push_str(&pairs.collect::<Vec<_>>().join("&"));
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// The file is written whole or not at all: a temp file, flushed to disk before it is renamed
/// over the old one (unflushed, a crash after the rename could leave an empty index).
fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(data).and_then(|_| f.sync_all())?;
    drop(f);
    std::fs::rename(&tmp, path)
}

fn entry_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// The saved responses, newest first, without headers and bodies.
pub fn index(dir: &Path) -> Vec<Saved> {
    std::fs::read_to_string(dir.join(INDEX))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_array().map(|a| a.iter().filter_map(Saved::from_json).collect()))
        .unwrap_or_default()
}

/// One saved response in full.
pub fn load(dir: &Path, id: u64) -> Result<Saved, String> {
    let path = entry_path(dir, id);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read the saved response: {e}"))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("The saved response is damaged: {e}"))?;
    Saved::from_json(&v).ok_or_else(|| "The saved response is damaged".to_string())
}

/// Keeps the folder out of git: saved requests carry the secrets substituted from
/// `http-client.private.env.json` and the responses may hold tokens.
const GITIGNORE: &str = "# Saved HTTP responses: they can hold secrets. Never commit them.\n*\n";

/// Says that the folder has no secrets of versions that saved them.
const MASKED: &str = "masked";

/// Which of `list` (newest first) stay, given the size of each one's file.
fn kept(list: &[Saved], size: impl Fn(&Saved) -> u64) -> Vec<bool> {
    let mut total = 0;
    let mut kept: Vec<bool> = Vec::with_capacity(list.len());
    for (i, s) in list.iter().enumerate() {
        let same = list[..i].iter().zip(&kept).filter(|(x, k)| **k && x.same_request(s)).count();
        let stays = i < KEEP && same < KEEP_EACH && {
            total += size(s);
            // The newest stays whatever its size.
            i == 0 || total <= MAX_TOTAL
        };
        kept.push(stays);
    }
    kept
}

fn write_entry(dir: &Path, s: &Saved) -> std::io::Result<()> {
    write_atomic(&entry_path(dir, s.id), &serde_json::to_vec(&s.full()).map_err(std::io::Error::other)?)
}

/// Save a response without its secrets and drop what is over the limits.
pub fn save(dir: &Path, s: &Saved) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let ignore = dir.join(".gitignore");
    if std::fs::read_to_string(&ignore).ok().as_deref() != Some(GITIGNORE) {
        std::fs::write(&ignore, GITIGNORE)?;
    }
    let mut list = index(dir);
    if !dir.join(MASKED).exists() {
        for old in &mut list {
            old.url = masked_url(&old.url);
            if let Ok(o) = load(dir, old.id) {
                write_entry(dir, &o.without_secrets())?;
            }
        }
        std::fs::write(dir.join(MASKED), "")?;
    }
    let s = s.without_secrets();
    write_entry(dir, &s)?;
    list.retain(|x| x.id != s.id);
    list.insert(0, s);
    let stays = kept(&list, |s| std::fs::metadata(entry_path(dir, s.id)).map_or(0, |m| m.len()));
    let mut stays = stays.iter();
    list.retain(|old| {
        let stays = stays.next() == Some(&true);
        if !stays {
            let _ = std::fs::remove_file(entry_path(dir, old.id));
        }
        stays
    });
    let idx = Value::Array(list.iter().map(Saved::meta).collect());
    write_atomic(&dir.join(INDEX), serde_json::to_string_pretty(&idx).map_err(std::io::Error::other)?.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_masked() {
        let h = |k: &str, v: &str| (k.to_string(), v.to_string());
        let m = masked_headers(&[h("Authorization", "Bearer abc"), h("X-Api-Key", "a b"), h("Set-Cookie", "s=1"), h("Accept", "x y")]);
        assert_eq!(m, [h("Authorization", "Bearer •••"), h("X-Api-Key", "•••"), h("Set-Cookie", "•••"), h("Accept", "x y")]);
        assert_eq!(masked_url("http://me:pw@h:1/a@b?x=1&api_key=2&token=#f"), "http://me:•••@h:1/a@b?x=1&api_key=•••&token=•••#f");
        assert_eq!(masked_url("http://h/a"), "http://h/a");
        // A folder of a version that saved them is cleaned with the next answer.
        let dir = std::env::temp_dir().join(format!("litebrisk-http-mask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = Saved { id: 1, url: "http://h/?key=s3cret".into(), request_headers: vec![h("Authorization", "s3cret")], ..Default::default() };
        write_entry(&dir, &old).unwrap();
        std::fs::write(dir.join(INDEX), serde_json::to_string(&vec![old.meta()]).unwrap()).unwrap();
        save(&dir, &Saved { id: 2, title: "b".into(), headers: vec![h("X-Token", "s3cret")], ..Default::default() }).unwrap();
        assert_eq!(index(&dir).len(), 2);
        for f in std::fs::read_dir(&dir).unwrap() {
            assert!(!std::fs::read_to_string(f.unwrap().path()).unwrap().contains("s3cret"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn limits_of_one_request_and_of_all() {
        let s = |id, title: &str| Saved { id, title: title.into(), ..Default::default() };
        let mut list: Vec<Saved> = (0..30).map(|i| s(i, "a")).collect();
        list.push(s(99, "b"));
        let k = kept(&list, |_| 1);
        assert_eq!(k.iter().filter(|k| **k).count(), KEEP_EACH + 1);
        assert!(k[30] && !k[29]);
        assert_eq!(kept(&[s(1, "a"), s(2, "b"), s(3, "c")], |s| if s.id == 1 { MAX_TOTAL * 2 } else { 1 }), [true, false, false]);
    }

    #[test]
    fn save_index_load_and_prune() {
        let dir = std::env::temp_dir().join(format!("litebrisk-http-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for i in 0..(KEEP as u64 + 3) {
            let s = Saved {
                id: 1000 + i,
                file: "api/requests.http".into(),
                line: 3,
                title: format!("GET /items/{i}"),
                method: "GET".into(),
                url: format!("http://x/items/{i}"),
                status: Some(200),
                reason: "OK".into(),
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: format!("{{\"i\": {i}}}").into_bytes(),
                size: 9,
                ..Default::default()
            };
            save(&dir, &s).unwrap();
        }
        let idx = index(&dir);
        assert_eq!(idx.len(), KEEP);
        assert_eq!(idx[0].id, 1000 + KEEP as u64 + 2);
        assert!(idx[0].body.is_empty() && idx[0].headers.is_empty());
        assert!(!entry_path(&dir, 1000).exists() && !entry_path(&dir, 1002).exists() && entry_path(&dir, 1003).exists());
        let s = load(&dir, idx[0].id).unwrap();
        assert_eq!(s.headers[0].1, "application/json");
        assert_eq!(s.body, format!("{{\"i\": {}}}", KEEP + 2).into_bytes());
        let e = Saved { id: 5, error: Some("Cannot connect".into()), ..Default::default() };
        save(&dir, &e).unwrap();
        assert_eq!(load(&dir, 5).unwrap().error.as_deref(), Some("Cannot connect"));
        assert!(load(&dir, 6).is_err());
        // Saved secrets stay out of git.
        assert_eq!(std::fs::read_to_string(dir.join(".gitignore")).unwrap(), GITIGNORE);
        assert!(GITIGNORE.lines().any(|l| l == "*"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
