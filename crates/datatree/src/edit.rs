//! Changes of one value, as replacements of bytes: everything around it stays as written.

use crate::{convert, xml, Format, Kind, Node, Tree, PAGE};
use std::ops::Range;

/// The bytes to replace and what comes there.
pub type Edit = (Range<usize>, String);

/// Space looked through around a value for its comma and its line.
const AROUND: usize = 4096;

/// What the user typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typed<'a> {
    /// A text: quotes and escapes are added as the format needs.
    Text(&'a str),
    /// A number, `true`, `null`, or a whole piece of the format.
    Literal(&'a str),
}

/// Whether what was typed can stand there without quotes.
pub fn is_literal(tree: &Tree, typed: &str) -> bool {
    literal(tree.format, typed).is_ok()
}

fn literal(format: Format, typed: &str) -> Result<String, String> {
    let t = typed.trim();
    if t.is_empty() {
        return Err("The value is empty".into());
    }
    match format {
        Format::Xml => return Err("XML has only text".into()),
        Format::Toml => {
            configs::tree::parse(configs::tree::Format::Toml, &format!("x = {t}\n")).filter(|n| n.pairs().len() == 1).ok_or("Not a value of TOML")?;
        }
        Format::Yaml => {
            let n = configs::tree::parse(configs::tree::Format::Yaml, t).ok_or("Not a value of YAML")?;
            // Text without quotes is text.
            if t.contains('\n') || t.contains(" #") || matches!(n.value, configs::tree::Value::Text(_) if !t.starts_with(['"', '\''])) {
                return Err("Not a number, true, false or null".into());
            }
        }
        Format::Json | Format::JsonLines => {
            format::json::format(t, format::json::Style::Minify)?;
            // Several values, or a word that JSON does not have.
            let value: Result<serde_json::Value, _> = serde_json::from_str(t);
            if value.is_err() {
                return Err("Not a value of JSON".into());
            }
            if format == Format::JsonLines && t.contains('\n') {
                return format::json::format(t, format::json::Style::Minify).map(|s| s.trim().to_string());
            }
        }
    }
    Ok(t.to_string())
}

/// A text as a value of the format.
pub fn quote(format: Format, text: &str) -> String {
    match format {
        Format::Yaml => convert::yaml_text(text),
        Format::Toml => convert::toml_text(text),
        _ => serde_json::to_string(text).unwrap_or_default(),
    }
}

/// Another value for a node without children.
pub fn set(tree: &Tree, n: &Node, typed: Typed) -> Result<Vec<Edit>, String> {
    if tree.format == Format::Xml {
        let (Typed::Text(t) | Typed::Literal(t)) = typed;
        return set_xml(tree, n, t);
    }
    if n.kind.is_container() {
        return Err("Only single values are edited here".into());
    }
    let mut new = match typed {
        Typed::Text(t) => quote(tree.format, t),
        Typed::Literal(t) => literal(tree.format, t)?,
    };
    if n.kind == Kind::Missing {
        let colon = n.key.as_ref().is_some_and(|k| !tree.src.bytes(k.end..n.start).contains(&b':'));
        new = format!("{}{new}", if colon { ": " } else { " " });
    }
    Ok(vec![(n.start..n.end, new)])
}

fn set_xml(tree: &Tree, n: &Node, text: &str) -> Result<Vec<Edit>, String> {
    let raw = |r: Range<usize>| tree.src.text(r);
    let between = |r: Range<usize>| -> Result<Vec<Edit>, String> {
        let old = raw(r.clone());
        Ok(vec![(r, if old.starts_with("<![CDATA[") && !text.contains("]]>") { format!("<![CDATA[{text}]]>") } else { xml::escape(text, None) })])
    };
    match n.kind {
        Kind::Attribute => {
            let quote = if raw(n.start..n.end.min(n.start + 1)) == "'" { '\'' } else { '"' };
            let equals = if n.start == n.end { "=" } else { "" };
            Ok(vec![(n.start..n.end, format!("{equals}{quote}{}{quote}", xml::escape(text, Some(quote))))])
        }
        Kind::Text | Kind::CData => between(n.start..n.end),
        Kind::Element => {
            if let Some(t) = &n.text {
                return between(t.clone());
            }
            if tree.page(n, 0).iter().any(|c| c.kind != Kind::Attribute) || n.count > PAGE {
                return Err("Only the text of an element without others in it is edited here".into());
            }
            let all = raw(n.start..n.end);
            let name = tree.key(n).unwrap_or_default();
            if all.ends_with("/>") {
                return Ok(vec![(n.end - 2..n.end, format!(">{}</{name}>", xml::escape(text, None)))]);
            }
            let close = all.rfind("</").ok_or("The element is not closed")?;
            Ok(vec![(n.start + close..n.start + close, xml::escape(text, None))])
        }
        Kind::Comment if !text.contains("--") => Ok(vec![(n.start..n.end, format!("<!-- {text} -->"))]),
        _ => Err("This is edited in the text".into()),
    }
}

/// Another key of a member, or another name of an attribute or an element.
pub fn rename(tree: &Tree, n: &Node, name: &str) -> Result<Vec<Edit>, String> {
    let key = n.key.clone().ok_or("This has no key")?;
    let old = tree.src.text(key.clone());
    let plain = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    let new = match tree.format {
        Format::Xml => {
            let start = |c: char| c.is_alphabetic() || matches!(c, '_' | ':');
            if !name.starts_with(start) || !name.chars().all(|c| start(c) || c.is_numeric() || matches!(c, '-' | '.')) {
                return Err("This is not a name of XML".into());
            }
            name.to_string()
        }
        Format::Yaml => convert::yaml_text(name),
        Format::Toml if plain(name) => name.to_string(),
        // `{key: 1}` of JSON5 stays without quotes.
        Format::Json if plain(name) && !old.starts_with(['"', '\'']) && !name.starts_with(|c: char| c.is_ascii_digit() || c == '-') => name.to_string(),
        f => quote(f, name),
    };
    let mut edits = vec![(key, new.clone())];
    if n.kind == Kind::Element {
        let tail = n.end.saturating_sub(old.len() + 64).max(n.start);
        let raw = tree.src.text(tail..n.end);
        if let Some(i) = raw.rfind("</").filter(|i| raw[i + 2..].starts_with(&old)) {
            edits.push((tail + i + 2..tail + i + 2 + old.len(), new));
        }
    }
    Ok(edits)
}

/// Whether nothing but spaces is between the start of its line and `at`: that start.
fn line_start(tree: &Tree, at: usize) -> Option<usize> {
    let from = at.saturating_sub(AROUND);
    let before = tree.src.bytes(from..at);
    let n = before.iter().rev().take_while(|c| matches!(c, b' ' | b'\t')).count();
    let start = at - n;
    (start == 0 || before.len() > n && before[before.len() - n - 1] == b'\n').then_some(start)
}

/// The place after the line's end, when nothing but spaces is up to it.
fn line_end(tree: &Tree, at: usize) -> Option<usize> {
    let after = tree.src.bytes(at..at + AROUND);
    let n = after.iter().take_while(|c| matches!(c, b' ' | b'\t' | b'\r')).count();
    match after.get(n) {
        Some(b'\n') => Some(at + n + 1),
        None if after.len() < AROUND => Some(at + n),
        _ => None,
    }
}

/// The lines a range fills alone, or itself with the spaces after it.
fn whole_lines(tree: &Tree, r: Range<usize>) -> Range<usize> {
    if let (Some(from), Some(to)) = (line_start(tree, r.start), line_end(tree, r.end)) {
        return from..to;
    }
    let after = tree.src.bytes(r.end..r.end + AROUND);
    r.start..r.end + after.iter().take_while(|c| matches!(c, b' ' | b'\t')).count()
}

/// Where a comma stands between `from` and `to`, comments looked over.
fn comma(tree: &Tree, from: usize, to: usize) -> Option<usize> {
    let b = tree.src.bytes(from..to.min(from + AROUND));
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b',' => return Some(from + i),
            b'/' if b.get(i + 1) == Some(&b'/') => i += b[i..].iter().position(|c| *c == b'\n').unwrap_or(b.len()),
            b'/' if b.get(i + 1) == Some(&b'*') => i += b[i..].windows(2).position(|w| w == b"*/").unwrap_or(b.len()) + 2,
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            _ => return None,
        }
    }
    None
}

const IN_TEXT: &str = "In this format it is done in the text";

/// Takes a child out of its container.
pub fn remove(tree: &Tree, parent: &Node, n: &Node) -> Result<Vec<Edit>, String> {
    let r = n.extent();
    let cut = |r: Range<usize>| (r, String::new());
    match tree.format {
        Format::Json | Format::JsonLines if parent.kind != Kind::Root => {
            if let Some(c) = comma(tree, r.end, parent.end) {
                return Ok(vec![cut(whole_lines(tree, r.start..c + 1))]);
            }
            // The last one: the comma before it goes too.
            let before = n.index.checked_sub(1).and_then(|i| tree.page(parent, i / PAGE).into_iter().nth(i % PAGE));
            let c = before.and_then(|b| comma(tree, b.end, r.start));
            let own = whole_lines(tree, r.clone());
            Ok(match c {
                Some(c) if own == r && tree.src.bytes(c + 1..r.start).iter().all(u8::is_ascii_whitespace) => vec![cut(c..r.end)],
                Some(c) => vec![cut(c..c + 1), cut(own)],
                None => vec![cut(own)],
            })
        }
        Format::Json | Format::JsonLines => Ok(vec![cut(whole_lines(tree, r))]),
        Format::Xml if n.kind == Kind::Attribute => {
            let before = tree.src.bytes(r.start.saturating_sub(AROUND)..r.start);
            Ok(vec![cut(r.start - before.iter().rev().take_while(|c| c.is_ascii_whitespace()).count()..r.end)])
        }
        Format::Xml => Ok(vec![cut(whole_lines(tree, r))]),
        _ => Err(IN_TEXT.into()),
    }
}

/// Puts a copy of a child after it.
pub fn duplicate(tree: &Tree, n: &Node) -> Result<Vec<Edit>, String> {
    let r = n.extent();
    let mut copy = tree.src.text(r.clone());
    let between = match line_start(tree, r.start) {
        Some(from) => format!("\n{}", tree.src.text(from..r.start)),
        None => String::new(),
    };
    match tree.format {
        Format::Json | Format::JsonLines => {
            if let Some(k) = &n.key {
                let key = tree.key(n).unwrap_or_default();
                copy = format!("{}{}", quote(tree.format, &format!("{key} copy")), tree.src.text(k.end..n.end));
            }
            let lines = tree.format == Format::JsonLines && n.key.is_none() && line_start(tree, r.start) == Some(r.start);
            let sep = match (&between[..], lines) {
                (_, true) => "\n".to_string(),
                ("", _) => ", ".to_string(),
                (b, _) => format!(",{b}"),
            };
            Ok(vec![(r.end..r.end, format!("{sep}{copy}"))])
        }
        Format::Xml if n.kind != Kind::Attribute => Ok(vec![(r.end..r.end, format!("{between}{copy}"))]),
        Format::Xml => Err("An element has an attribute only once".into()),
        _ => Err(IN_TEXT.into()),
    }
}
