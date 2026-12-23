//! The zip package of an office file: parts read up to a limit.

use crate::{Error, Picture};
use std::collections::HashMap;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// The most a part read whole may unpack to; its tree takes several times that.
pub const PART: u64 = 48 << 20;
/// Pictures of a document are kept up to this much together.
const PICTURES: usize = 64 << 20;
const PICTURE: u64 = 16 << 20;

/// How an encrypted Office document (and an old binary one) starts: a compound file, no zip.
const COMPOUND_FILE: [u8; 8] = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];

pub struct Package {
    zip: zip::ZipArchive<BufReader<std::fs::File>>,
}

impl Package {
    pub fn open(path: &Path) -> Result<Package, Error> {
        let mut f = std::fs::File::open(path)?;
        let mut head = [0; 8];
        let n = f.read(&mut head)?;
        if n == 8 && head == COMPOUND_FILE {
            return Err(Error::Password);
        }
        f.seek(SeekFrom::Start(0))?;
        let zip = zip::ZipArchive::new(BufReader::new(f)).map_err(|e| Error::Broken(e.to_string()))?;
        let mut p = Package { zip };
        // OpenDocument encrypts the parts and says so in its manifest.
        if p.has("META-INF/manifest.xml") && p.text("META-INF/manifest.xml")?.contains("encryption-data") {
            return Err(Error::Password);
        }
        Ok(p)
    }

    fn index(&self, name: &str) -> Option<usize> {
        let name = name.trim_start_matches('/');
        self.zip.index_for_name(name).or_else(|| (0..self.zip.len()).find(|&i| self.zip.name_for_index(i).is_some_and(|n| n.eq_ignore_ascii_case(name))))
    }

    pub fn has(&self, name: &str) -> bool {
        self.index(name).is_some()
    }

    /// A part as a stream; the reader sets its own limit.
    pub fn stream(&mut self, name: &str) -> Result<impl Read + '_, Error> {
        let i = self.index(name).ok_or_else(|| Error::Broken(format!("{name} is missing")))?;
        self.zip.by_index(i).map_err(|e| Error::Broken(e.to_string()))
    }

    fn bytes(&mut self, name: &str, limit: u64) -> Result<Vec<u8>, Error> {
        let mut out = Vec::new();
        self.stream(name)?.take(limit + 1).read_to_end(&mut out)?;
        if out.len() as u64 > limit {
            return Err(Error::TooLarge);
        }
        Ok(out)
    }

    /// An XML part as text.
    pub fn text(&mut self, name: &str) -> Result<String, Error> {
        let bytes = self.bytes(name, PART)?;
        let (text, _, _) = encoding_rs::UTF_8.decode(&bytes);
        Ok(text.into_owned())
    }

    /// A part that a document may lack; empty then.
    pub fn text_or_empty(&mut self, name: &str) -> Result<String, Error> {
        if self.has(name) {
            self.text(name)
        } else {
            Ok(String::new())
        }
    }
}

/// Parses a part. An empty one (missing in the package) is an element without children.
/// Documents with a DTD are refused, so no entity of the file's own is ever expanded.
pub fn tree(text: &str) -> Result<roxmltree::Document<'_>, Error> {
    if text.is_empty() {
        return Ok(roxmltree::Document::parse("<none/>").unwrap_or_else(|_| unreachable!("a constant")));
    }
    if too_deep(text) {
        return Err(Error::TooLarge);
    }
    let options = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: 4_000_000 };
    roxmltree::Document::parse_with_options(text, options).map_err(|e| match e {
        roxmltree::Error::NodesLimitReached => Error::TooLarge,
        e => Error::Broken(e.to_string()),
    })
}

/// Elements nested deeper than any real document has them: the parser recurses into them.
fn too_deep(text: &str) -> bool {
    let b = text.as_bytes();
    let mut depth = 0i64;
    let mut at = 0;
    while let Some(i) = b[at..].iter().position(|&c| c == b'<') {
        let start = at + i;
        let Some(end) = b[start..].iter().position(|&c| c == b'>').map(|e| start + e) else { break };
        match b[start + 1] {
            b'/' => depth -= 1,
            b'!' | b'?' => {}
            _ if b[end - 1] == b'/' => {}
            _ => depth += 1,
        }
        if depth > 256 {
            return true;
        }
        at = end + 1;
    }
    false
}

pub type Node<'a, 'i> = roxmltree::Node<'a, 'i>;

/// The child element of this local name, whatever its namespace: transitional and strict
/// documents have different ones.
pub fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

pub fn attr<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == name).map(|a| a.value())
}

/// The `val` of a child element.
pub fn val<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    child(n, name).and_then(|c| attr(c, "val"))
}

/// An on/off property: there, and not switched off.
pub fn on(n: Node<'_, '_>, name: &str) -> bool {
    child(n, name).is_some_and(|c| !matches!(attr(c, "val"), Some("0" | "false" | "off" | "none" | "noStrike")))
}

/// A part's relations: id → (the part or address, outside the package).
pub type Relations = HashMap<String, (String, bool)>;

/// The relations of the part `name` (`word/document.xml`).
pub fn relations(p: &mut Package, name: &str) -> Result<Relations, Error> {
    let (dir, file) = name.rsplit_once('/').unwrap_or(("", name));
    let part = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
    let text = p.text_or_empty(&part)?;
    let doc = tree(&text)?;
    let mut out = Relations::new();
    for r in doc.root_element().children().filter(|c| c.is_element()) {
        let (Some(id), Some(target)) = (attr(r, "Id"), attr(r, "Target")) else { continue };
        let outside = attr(r, "TargetMode") == Some("External");
        out.insert(id.to_string(), (if outside { target.to_string() } else { resolve(dir, target) }, outside));
    }
    Ok(out)
}

/// `../media/a.png` seen from `word`.
fn resolve(dir: &str, target: &str) -> String {
    if let Some(t) = target.strip_prefix('/') {
        return t.to_string();
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for t in target.split('/') {
        match t {
            ".." => {
                parts.pop();
            }
            "" | "." => {}
            t => parts.push(t),
        }
    }
    parts.join("/")
}

/// The main part of an Office Open XML package.
pub fn main_part(p: &mut Package, default: &str) -> Result<String, Error> {
    let text = p.text_or_empty("_rels/.rels")?;
    let doc = tree(&text)?;
    let main = doc.root_element().children().find(|r| r.is_element() && attr(*r, "Type").is_some_and(|t| t.ends_with("/officeDocument")));
    Ok(main.and_then(|r| attr(r, "Target")).map_or_else(|| default.to_string(), |t| resolve("", t)))
}

/// The pictures of a document, each once.
#[derive(Default)]
pub struct Pictures {
    pub list: Vec<Picture>,
    total: usize,
}

impl Pictures {
    /// The key of the picture in part `name`; None when it cannot be shown (a vector format, a
    /// missing or a huge one).
    pub fn add(&mut self, p: &mut Package, name: &str) -> Option<String> {
        if self.list.iter().any(|x| x.key == name) {
            return Some(name.to_string());
        }
        let bytes = p.bytes(name, PICTURE).ok()?;
        self.add_bytes(name, bytes)
    }

    pub fn add_bytes(&mut self, key: &str, bytes: Vec<u8>) -> Option<String> {
        let known: [&[u8]; 7] = [b"\x89PNG", b"\xff\xd8", b"GIF8", b"BM", b"RIFF", b"II*\0", b"MM\0*"];
        if !known.iter().any(|k| bytes.starts_with(k)) || self.total + bytes.len() > PICTURES {
            return None;
        }
        self.total += bytes.len();
        self.list.push(Picture { key: key.to_string(), bytes });
        Some(key.to_string())
    }
}
