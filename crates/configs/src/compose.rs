//! Compose files beyond their structure: what names in them point at (services, networks,
//! volumes, configs, secrets, the Dockerfile, files, variables), and names of nothing.

use crate::tree::{Node, Step, Value};
use std::ops::Range;

/// What a name stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Service,
    Network,
    Volume,
    Config,
    Secret,
    /// A file or folder, seen from the Compose file.
    File,
    /// The folder of the build context.
    Context,
    /// The Dockerfile, seen from the build context, which is `context`.
    Dockerfile { context: String },
    /// A stage of the Dockerfile `file` in `context`.
    Stage { context: String, file: String },
    /// `${NAME}`.
    Variable,
}

impl Kind {
    /// The section that defines it.
    pub fn section(&self) -> Option<&'static str> {
        Some(match self {
            Kind::Service => "services",
            Kind::Network => "networks",
            Kind::Volume => "volumes",
            Kind::Config => "configs",
            Kind::Secret => "secrets",
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ref {
    pub range: Range<usize>,
    pub name: String,
    pub kind: Kind,
}

/// The names of `services`, `volumes`, … in a file that may be half typed: the keys one level
/// below the section.
pub fn names(text: &str, section: &str) -> Vec<String> {
    let (mut inside, mut level, mut out) = (false, None, Vec::new());
    for l in text.lines() {
        let t = l.trim_end();
        let indent = t.len() - t.trim_start().len();
        if t.trim_start().is_empty() || t.trim_start().starts_with('#') {
            continue;
        }
        if indent == 0 {
            inside = t.strip_prefix(section).is_some_and(|r| r.starts_with(':'));
            level = None;
            continue;
        }
        if inside && *level.get_or_insert(indent) == indent {
            if let Some((k, _)) = t.trim_start().split_once(':') {
                out.push(k.trim_matches(['"', '\'']).to_string());
            }
        }
    }
    out
}

/// The section whose names fit at this path.
pub fn wanted(path: &[Step]) -> Option<Kind> {
    let keys: Vec<&str> = path.iter().map(|s| if let Step::Key(k) = s { k.as_str() } else { "#" }).collect();
    match keys[..] {
        ["services", _, "depends_on" | "links" | "volumes_from", ..] if keys.len() <= 4 => Some(Kind::Service),
        ["services", _, "networks", ..] if keys.len() <= 4 => Some(Kind::Network),
        ["services", _, "volumes", "#"] => Some(Kind::Volume),
        ["services", _, "secrets", "#"] | ["services", _, "secrets", "#", "source"] => Some(Kind::Secret),
        ["services", _, "configs", "#"] | ["services", _, "configs", "#", "source"] => Some(Kind::Config),
        ["services", _, "extends"] | ["services", _, "extends", "service"] => Some(Kind::Service),
        _ => None,
    }
}

/// A list of names, or a map by them.
fn listed<'a>(n: &'a Node, out: &mut Vec<(&'a str, Range<usize>)>) {
    match &n.value {
        Value::Seq(items) => out.extend(items.iter().filter_map(|i| Some((i.text()?, i.range.clone())))),
        Value::Map(pairs) => out.extend(pairs.iter().filter(|p| p.key != "<<").map(|p| (p.key.as_str(), p.key_range.clone()))),
        _ => {}
    }
}

/// The part `len` bytes long at the start of a value that may be in quotes.
fn head(n: &Node, text: &str, len: usize) -> Range<usize> {
    let q = usize::from(text[n.range.clone()].starts_with(['"', '\'']));
    n.range.start + q..(n.range.start + q + len).min(n.range.end)
}

pub fn refs(file: &Node, text: &str) -> Vec<Ref> {
    let mut out = Vec::new();
    let mut add = |range, name: &str, kind| {
        if !name.is_empty() && !name.contains('$') {
            out.push(Ref { range, name: name.to_string(), kind });
        }
    };
    let plain = |n: &Node, len| head(n, text, len);
    for s in file.get("services").map(Node::pairs).unwrap_or_default() {
        let s = &s.value;
        for (key, kind) in [("depends_on", Kind::Service), ("networks", Kind::Network), ("links", Kind::Service)] {
            let mut found = Vec::new();
            s.get(key).into_iter().for_each(|n| listed(n, &mut found));
            for (name, r) in found {
                add(r, name.split(':').next().unwrap_or(name), kind.clone());
            }
        }
        for (key, kind) in [("secrets", Kind::Secret), ("configs", Kind::Config)] {
            for item in s.get(key).map(Node::items).unwrap_or_default() {
                let item = item.get("source").unwrap_or(item);
                if let Some(t) = item.text() {
                    add(item.range.clone(), t, kind.clone());
                }
            }
        }
        for v in s.get("volumes").map(Node::items).unwrap_or_default() {
            // `name:/path`, `./folder:/path`, `C:\folder:/path`, `/path`.
            let long = v.get("type").and_then(Node::text);
            let Some((at, source)) = v.get("source").and_then(|n| Some((n, n.text()?))).or_else(|| Some((v, v.text()?))) else { continue };
            let source = match long {
                Some(_) => source,
                None => source.split_once(':').map_or("", |(a, _)| a),
            };
            let path = source.starts_with(['.', '/', '~', '\\']) || source.len() == 1;
            match (path || long == Some("bind"), long) {
                (true, _) if source.starts_with('.') => add(plain(at, source.len()), source, Kind::File),
                (false, None | Some("volume")) => add(plain(at, source.len()), source, Kind::Volume),
                _ => {}
            }
        }
        if let Some(e) = s.get("extends") {
            let other_file = e.get("file").is_some();
            if let Some((n, t)) = e.get("service").or(Some(e)).filter(|_| !other_file).and_then(|n| Some((n, n.text()?))) {
                add(n.range.clone(), t, Kind::Service);
            }
            if let Some((n, t)) = e.get("file").and_then(|n| Some((n, n.text()?))) {
                add(n.range.clone(), t, Kind::File);
            }
        }
        if let Some(e) = s.get("env_file") {
            for n in e.items().iter().chain(e.text().map(|_| e)) {
                // One that says it may be missing is no mistake.
                let optional = n.get("required").is_some_and(|r| r.value == Value::Bool(false));
                let n = n.get("path").filter(|_| !optional).unwrap_or(n);
                if let Some(t) = n.text() {
                    add(n.range.clone(), t, Kind::File);
                }
            }
        }
        if let Some(b) = s.get("build") {
            let context = b.get("context").or(Some(b)).and_then(|n| Some((n, n.text()?)));
            let folder = context.map_or(".", |c| c.1);
            // Git addresses are built elsewhere.
            if folder.contains("://") || folder.starts_with("git@") {
                continue;
            }
            if let Some((n, t)) = context {
                add(n.range.clone(), t, Kind::Context);
            }
            let docker = b.get("dockerfile").and_then(|n| Some((n, n.text()?)));
            if let Some((n, t)) = docker {
                add(n.range.clone(), t, Kind::Dockerfile { context: folder.into() });
            }
            if let Some((n, t)) = b.get("target").and_then(|n| Some((n, n.text()?))) {
                add(n.range.clone(), t, Kind::Stage { context: folder.into(), file: docker.map_or("Dockerfile", |d| d.1).into() });
            }
        }
    }
    for section in ["configs", "secrets"] {
        for p in file.get(section).map(Node::pairs).unwrap_or_default() {
            if let Some((n, t)) = p.value.get("file").and_then(|n| Some((n, n.text()?))) {
                add(n.range.clone(), t, Kind::File);
            }
        }
    }
    out.extend(variables(text));
    out
}

/// `${NAME}`, `${NAME:-default}`, `$NAME`; `$$` is a plain `$`. Not in comments.
pub fn variables(text: &str) -> Vec<Ref> {
    let mut out = Vec::new();
    let mut at = 0;
    for l in text.split_inclusive('\n') {
        let start = at;
        at += l.len();
        let code = l.find(" #").map_or(l, |i| &l[..i]);
        if l.trim_start().starts_with('#') {
            continue;
        }
        let mut i = 0;
        while let Some(d) = code[i..].find('$').map(|d| i + d) {
            let rest = &code[d + 1..];
            if rest.starts_with('$') {
                i = d + 2;
                continue;
            }
            let from = d + 1 + usize::from(rest.starts_with('{'));
            let len = code[from..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(code.len() - from);
            if len > 0 && !code[from..].starts_with(|c: char| c.is_ascii_digit()) {
                out.push(Ref { range: start + from..start + from + len, name: code[from..from + len].into(), kind: Kind::Variable });
            }
            i = from;
        }
    }
    out
}

/// Where a service, network, volume, config or secret is defined.
pub fn definition(file: &Node, kind: &Kind, name: &str) -> Option<Range<usize>> {
    file.get(kind.section()?)?.pair(name).map(|p| p.key_range.clone())
}

/// The definition at `byte`, for the way back to its uses.
pub fn defined_at(file: &Node, byte: usize) -> Option<(Kind, String)> {
    [Kind::Service, Kind::Network, Kind::Volume, Kind::Config, Kind::Secret].into_iter().find_map(|k| {
        let p = file.get(k.section()?)?.pairs().iter().find(|p| (p.key_range.start..=p.key_range.end).contains(&byte))?;
        Some((k, p.key.clone()))
    })
}

/// Names of nothing. A file that takes in others may have them there.
pub fn undefined(file: &Node, refs: &[Ref]) -> Vec<Ref> {
    if file.get("include").is_some() {
        return Vec::new();
    }
    let missing = |r: &&Ref| r.kind.section().is_some() && !(r.kind == Kind::Network && r.name == "default") && definition(file, &r.kind, &r.name).is_none();
    refs.iter().filter(missing).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{parse, Format};

    const T: &str = "services:\n  web:\n    build:\n      context: ./app\n      dockerfile: Dockerfile.dev\n      target: dev\n    image: \"x:${TAG:-1}\"\n    depends_on: [db, cache]\n    env_file: .env # $NO\n    volumes:\n      - data:/data\n      - ./src:/src\n      - /abs:/x\n      - \"C:/x:/y\"\n      - gone:/z\n      - type: volume\n        source: data\n        target: /q\n    networks:\n      back:\n        aliases: [w]\n    secrets: [key]\n  db:\n    extends: web\n    build: https://x/y.git\n    environment:\n      P: $$HOME $PASS\nvolumes:\n  data:\nnetworks:\n  back:\nsecrets:\n  key:\n    file: ./key.txt\n";

    #[test]
    fn names_and_places() {
        let n = parse(Format::Yaml, T).unwrap();
        let found: Vec<String> = refs(&n, T).into_iter().map(|r| {
            assert!(T[r.range.clone()].trim_matches('"').starts_with(&r.name), "{r:?}");
            format!("{:?} {}", r.kind, r.name)
        }).collect();
        assert_eq!(
            found,
            [
                "Service db", "Service cache", "Network back", "Secret key", "Volume data", "File ./src", "Volume gone", "Volume data", "File .env", "Context ./app",
                "Dockerfile { context: \"./app\" } Dockerfile.dev", "Stage { context: \"./app\", file: \"Dockerfile.dev\" } dev", "Service web", "File ./key.txt",
                "Variable TAG", "Variable PASS"
            ]
        );
        let gone: Vec<String> = undefined(&n, &refs(&n, T)).into_iter().map(|r| r.name).collect();
        assert_eq!(gone, ["cache", "gone"]);
        assert_eq!(T[definition(&n, &Kind::Service, "db").unwrap()].to_string(), "db");
        assert_eq!(defined_at(&n, T.find("  back:\nsecrets").unwrap() + 3), Some((Kind::Network, "back".into())));
    }

    #[test]
    fn half_typed() {
        assert_eq!(names("services:\r\n  a:\r\n    x: 1\r\n  \"й b\":\r\n    depends_on: [\r\nvolumes:\r\n  v:\r\n", "services"), ["a", "й b"]);
        assert_eq!(names("volumes:\n", "volumes"), Vec::<String>::new());
        let path = |p: &[&str]| p.iter().map(|k| if *k == "#" { Step::Index(0) } else { Step::Key(k.to_string()) }).collect::<Vec<_>>();
        assert_eq!(wanted(&path(&["services", "a", "depends_on", "#"])), Some(Kind::Service));
        assert_eq!(wanted(&path(&["services", "a", "networks"])), Some(Kind::Network));
        assert_eq!(wanted(&path(&["services", "a", "image"])), None);
    }
}
