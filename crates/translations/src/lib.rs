//! Translation files next to each other: the files of one set of texts in several languages
//! ([`find`]), their keys as the rows of one table ([`rows`]), and one value changed or added
//! ([`set`]) as an edit of the text around which everything else stays: order, comments,
//! quotes, indents.

mod find;
mod json;
mod placeholders;
mod po;
mod properties;
mod yaml;

pub use find::{find, Member, Set};
pub use placeholders::{mismatch, placeholders};

use std::collections::HashMap;
use std::ops::Range;

/// A file larger than this is no translation table.
pub const MAX_FILE: u64 = 16 << 20;
/// Maps inside maps deeper than this are not read.
const MAX_DEPTH: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// gettext.
    Po,
    Json,
    /// Flutter's JSON: keys with `@` are notes about the others.
    Arb,
    /// The object that a JavaScript or TypeScript module exports.
    Script,
    Yaml,
    Properties,
}

/// Where a text is in its file: the names of the maps around it and its own. In gettext files
/// the context, the source text and the number of the plural form.
pub type Key = Vec<String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: Key,
    pub value: String,
    /// The value in the file, its quotes included.
    pub range: Range<usize>,
    /// gettext: guessed by a tool from a similar text, to be checked by a person.
    pub fuzzy: bool,
}

/// What could not be read, and the line it is at (from 0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub line: usize,
    pub message: String,
}

/// Replacements in a text, from its start to its end.
pub type Edits = Vec<(Range<usize>, String)>;

fn line_of(text: &str, at: usize) -> usize {
    text.as_bytes()[..at.min(text.len())].iter().filter(|b| **b == b'\n').count()
}

/// The texts of a file in their order.
pub fn parse(format: Format, language: &str, text: &str) -> Result<Vec<Entry>, Error> {
    match format {
        Format::Po => po::parse(text),
        Format::Json | Format::Arb | Format::Script => json::Tree::parse(format, text).map(|t| t.entries),
        Format::Yaml => yaml::Tree::parse(language, text).map(|t| t.entries),
        Format::Properties => Ok(properties::parse(text)),
    }
}

/// Gives a text a new value; one that is not there is added next to the text it follows in
/// `order` (the keys of another language's file). `None` when the file has no place for it: a
/// list, or a text where a group is needed.
pub fn set(format: Format, language: &str, text: &str, key: &Key, value: &str, order: &[Key]) -> Result<Option<Edits>, Error> {
    let edits = match format {
        Format::Po => po::set(text, key, value)?,
        Format::Json | Format::Arb | Format::Script => json::set(format, text, key, value, order)?,
        Format::Yaml => yaml::set(language, text, key, value, order)?,
        Format::Properties => Some(properties::set(text, key, value, order)),
    };
    // What is added has the line ends of the file.
    Ok(edits.map(|mut e| {
        if text.contains("\r\n") {
            e.iter_mut().for_each(|(_, s)| *s = s.replace('\n', "\r\n"));
        }
        e
    }))
}

/// The text with the edits done.
pub fn apply(text: &str, edits: &Edits) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    let mut at = 0;
    for (r, s) in edits {
        out.push_str(&text[at..r.start]);
        out.push_str(s);
        at = r.end;
    }
    out + &text[at..]
}

/// The key as the table shows it.
pub fn label(format: Format, key: &Key) -> String {
    match (format, key.as_slice()) {
        (Format::Po, [context, id, form]) => {
            let mut out = id.clone();
            if !context.is_empty() {
                out.push_str(&format!(" ({context})"));
            }
            if !form.is_empty() {
                out.push_str(&format!(" [{form}]"));
            }
            out
        }
        _ => key.join("."),
    }
}

/// The text a gettext entry translates.
pub fn source(key: &Key) -> &str {
    key.get(1).map_or("", String::as_str)
}

/// How a value stands to the others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// None: the file does not have the key.
    pub value: Option<String>,
    /// Not there, or there and empty while the source is not.
    pub missing: bool,
    pub fuzzy: bool,
    /// The source text is another one than in the last commit, the translation is not.
    pub outdated: bool,
    /// Another value than in the last commit.
    pub changed: bool,
    /// Placeholders of the source that the translation lacks, and ones it has on top.
    pub placeholders: Option<(Vec<String>, Vec<String>)>,
}

impl Cell {
    /// Asks for the user's attention.
    pub fn problem(&self) -> bool {
        self.missing || self.fuzzy || self.outdated || self.placeholders.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub key: Key,
    pub label: String,
    /// One for each column.
    pub cells: Vec<Cell>,
}

/// One language's texts now and in the last commit.
#[derive(Clone, Debug, Default)]
pub struct Column {
    pub entries: Vec<Entry>,
    pub committed: Option<Vec<Entry>>,
}

/// `items_one`, `items_few`: languages have different sets of these.
fn plural_base(name: &str) -> Option<&str> {
    ["_zero", "_one", "_two", "_few", "_many", "_other"].iter().find_map(|s| name.strip_suffix(s))
}

/// All keys of all columns, in the order of the reference column, with those only others have
/// after the ones they follow there. In gettext files the reference is the text itself.
pub fn rows(format: Format, columns: &[Column], reference: usize) -> Vec<Row> {
    // A list with links: a key goes in after another one without moving the rest.
    let mut at: HashMap<&Key, usize> = HashMap::new();
    let mut list: Vec<(&Key, usize)> = Vec::new();
    let mut first = usize::MAX;
    let order = std::iter::once(reference).chain((0..columns.len()).filter(|c| *c != reference));
    for c in order {
        let mut last: Option<usize> = None;
        for e in columns.get(c).into_iter().flat_map(|c| &c.entries) {
            let i = *at.entry(&e.key).or_insert_with(|| {
                let i = list.len();
                let next = match last {
                    Some(l) => std::mem::replace(&mut list[l].1, i),
                    None => std::mem::replace(&mut first, i),
                };
                list.push((&e.key, next));
                i
            });
            last = Some(i);
        }
    }
    let index = |e: &'_ [Entry]| -> HashMap<Key, usize> { e.iter().enumerate().map(|(i, e)| (e.key.clone(), i)).collect() };
    let now: Vec<_> = columns.iter().map(|c| index(&c.entries)).collect();
    let before: Vec<_> = columns.iter().map(|c| c.committed.as_deref().map(index)).collect();
    let value = |c: usize, k: &Key| now[c].get(k).map(|&i| &columns[c].entries[i]);
    let committed = |c: usize, k: &Key| {
        let entries = columns[c].committed.as_ref()?;
        before[c].as_ref()?.get(k).map(|&i| entries[i].value.as_str())
    };
    // Which plural forms a language has of a text.
    let plurals: Vec<std::collections::HashSet<(&[String], &str)>> = columns
        .iter()
        .map(|c| c.entries.iter().filter_map(|e| e.key.split_last().and_then(|(n, p)| Some((p, plural_base(n)?)))).collect())
        .collect();
    let mut out = Vec::with_capacity(list.len());
    let mut i = first;
    while let Some(&(key, next)) = list.get(i) {
        i = next;
        let po = format == Format::Po;
        let text = if po { Some(source(key)) } else { value(reference, key).map(|e| e.value.as_str()) };
        let source_changed = !po && committed(reference, key).is_some_and(|b| text.is_some_and(|t| t != b));
        let cells = (0..columns.len())
            .map(|c| {
                let entry = value(c, key);
                let v = entry.map(|e| e.value.as_str());
                let other_forms = || key.split_last().and_then(|(n, p)| Some(plurals[c].contains(&(p, plural_base(n)?)))).unwrap_or(false);
                let was = committed(c, key);
                let translated = v.filter(|v| !v.is_empty());
                Cell {
                    value: v.map(str::to_string),
                    missing: match v {
                        None => !other_forms(),
                        Some(v) => v.is_empty() && text.is_some_and(|t| !t.is_empty()),
                    },
                    fuzzy: entry.is_some_and(|e| e.fuzzy),
                    outdated: c != reference && source_changed && translated.is_some() && was == v,
                    changed: columns[c].committed.is_some() && was != v,
                    placeholders: match (text, translated) {
                        (Some(t), Some(v)) if po || c != reference => mismatch(t, v, po),
                        _ => None,
                    },
                }
            })
            .collect();
        out.push(Row { key: key.clone(), label: label(format, key), cells });
    }
    out
}

/// The key that `key` follows among its neighbours in `order`, of those `there` has.
fn follows<'a>(key: &Key, order: &'a [Key], there: impl Fn(&str) -> bool) -> Option<&'a str> {
    let depth = key.len() - 1;
    let same = |k: &&Key| k.len() > depth && k[..depth] == key[..depth];
    let at = order.iter().position(|k| k == key)?;
    order[..at].iter().rev().filter(same).map(|k| k[depth].as_str()).find(|n| *n != key[depth] && there(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(now: &[(&str, &str)], before: Option<&[(&str, &str)]>) -> Column {
        let entries = |l: &[(&str, &str)]| {
            l.iter().map(|(k, v)| Entry { key: k.split('.').map(str::to_string).collect(), value: v.to_string(), range: 0..0, fuzzy: false }).collect()
        };
        Column { entries: entries(now), committed: before.map(entries) }
    }

    #[test]
    fn a_row_for_every_key() {
        let en = column(&[("a", "A"), ("b.c", "Hi {name}"), ("d", "D")], Some(&[("a", "Old"), ("b.c", "Hi {name}"), ("d", "D")]));
        let de = column(&[("x", "X"), ("a", "Ä"), ("extra", "E"), ("d", "")], Some(&[("a", "Ä"), ("d", "")]));
        let fr = column(&[("a", "Neuf"), ("b.c", "Salut {nom}")], Some(&[("a", "Vieux"), ("b.c", "Salut {nom}")]));
        let r = rows(Format::Json, &[de, en, fr], 1);
        assert_eq!(r.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["x", "a", "extra", "b.c", "d"]);
        let a = &r[1];
        assert!(a.cells[0].outdated && !a.cells[0].changed, "its source changed after it");
        assert!(a.cells[1].changed && !a.cells[1].outdated);
        assert!(!a.cells[2].outdated && a.cells[2].changed, "translated again");
        assert_eq!(r[3].cells[2].placeholders, Some((vec!["{name}".into()], vec!["{nom}".into()])));
        assert!(r[3].cells[0].missing && r[4].cells[0].missing, "not there, and empty");
        assert!(r[0].cells[1].missing);
        assert!(rows(Format::Json, &[], 0).is_empty());
    }

    #[test]
    fn plural_forms_of_a_language_are_not_missing() {
        let en = column(&[("n_one", "1"), ("n_other", "2"), ("m_one", "1")], None);
        let ru = column(&[("n_one", "1"), ("n_few", "2"), ("n_many", "5")], None);
        let r = rows(Format::Json, &[en, ru], 0);
        let missing: Vec<&str> = r.iter().filter(|r| r.cells.iter().any(|c| c.missing)).map(|r| r.label.as_str()).collect();
        assert_eq!(missing, ["m_one"]);
    }

    #[test]
    fn line_ends_of_the_file_are_kept() {
        let text = "{\r\n  \"a\": \"1\"\r\n}\r\n";
        let e = set(Format::Json, "en", text, &vec!["b".into()], "2", &[]).unwrap().unwrap();
        assert_eq!(apply(text, &e), "{\r\n  \"a\": \"1\",\r\n  \"b\": \"2\"\r\n}\r\n");
        let text = "a=1\r\n";
        let e = set(Format::Properties, "en", text, &vec!["b".into()], "2", &[]).unwrap().unwrap();
        assert_eq!(apply(text, &e), "a=1\r\nb=2\r\n");
    }
}
