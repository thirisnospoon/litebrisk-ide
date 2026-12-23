//! gettext `.po`: entries with a context, plural forms and the `fuzzy` mark.

use crate::{line_of, Edits, Entry, Error, Key};
use std::ops::Range;

#[derive(Default)]
struct Message {
    /// Lines of `#,` flags and of the previous source text (`#|`), with their line ends.
    flags: Vec<Range<usize>>,
    previous: Vec<Range<usize>>,
    context: String,
    id: String,
    /// The plural form's number, the text, and where it is with its quotes.
    forms: Vec<(String, String, Range<usize>)>,
    fuzzy: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    None,
    Context,
    Id,
    Plural,
    Text,
}

fn decode(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

/// A string as gettext writes it: of several lines, one under another after an empty one.
fn quoted(s: &str) -> String {
    if s.trim_end_matches('\n').contains('\n') {
        let lines: Vec<String> = s.split_inclusive('\n').map(|l| format!("\"{}\"", encode(l))).collect();
        return format!("\"\"\n{}", lines.join("\n"));
    }
    format!("\"{}\"", encode(s))
}

fn messages(text: &str) -> Result<Vec<Message>, Error> {
    let mut out = Vec::new();
    let mut m = Message::default();
    let mut field = Field::None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let t = line.trim_start_matches('\u{feff}').trim();
        let error = |message: &str| Error { line: line_of(text, start), message: message.to_string() };
        if t.is_empty() {
            continue;
        }
        // A comment or a new text after a translation begins the next message.
        let begins = t.starts_with('#') || t.starts_with("msgctxt") || t.starts_with("msgid") && !t.starts_with("msgid_plural");
        if begins && field == Field::Text {
            out.push(std::mem::take(&mut m));
            field = Field::None;
        }
        if t.starts_with('#') {
            if let Some(flags) = t.strip_prefix("#,") {
                m.fuzzy |= flags.split(',').any(|f| f.trim() == "fuzzy");
                m.flags.push(start..at);
            } else if t.starts_with("#|") {
                m.previous.push(start..at);
            }
            continue;
        }
        let quote = t.find('"').ok_or_else(|| error("a text in quotes is expected"))?;
        let (word, string) = t.split_at(quote);
        if string.len() < 2 || !string.ends_with('"') {
            return Err(error("a text has no closing quote"));
        }
        let value = decode(&string[1..string.len() - 1]);
        let from = start + line.find('"').unwrap_or(0);
        let range = from..from + string.len();
        let word = word.trim();
        match word {
            "" => match field {
                Field::Context => m.context.push_str(&value),
                Field::Id => m.id.push_str(&value),
                Field::Plural => {}
                Field::Text => {
                    if let Some((_, text, r)) = m.forms.last_mut() {
                        text.push_str(&value);
                        r.end = range.end;
                    }
                }
                Field::None => return Err(error("a text belongs to nothing")),
            },
            "msgctxt" => (m.context, field) = (value, Field::Context),
            "msgid" => (m.id, field) = (value, Field::Id),
            "msgid_plural" => field = Field::Plural,
            w => {
                let form = match w.strip_prefix("msgstr") {
                    Some("") => "",
                    Some(n) => n.trim().strip_prefix('[').and_then(|n| n.strip_suffix(']')).ok_or_else(|| error("an unknown word"))?,
                    None => return Err(error("an unknown word")),
                };
                m.forms.push((form.trim().to_string(), value, range));
                field = Field::Text;
            }
        }
    }
    if field == Field::Text {
        out.push(m);
    }
    Ok(out)
}

pub fn parse(text: &str) -> Result<Vec<Entry>, Error> {
    let mut out = Vec::new();
    for m in messages(text)? {
        // The message without a text is the file's header.
        if m.id.is_empty() {
            continue;
        }
        for (form, value, range) in m.forms {
            out.push(Entry { key: vec![m.context.clone(), m.id.clone(), form], value, range, fuzzy: m.fuzzy });
        }
    }
    Ok(out)
}

/// A translation written by a person is not a guess any more: the `fuzzy` mark and the source
/// text it was made from go.
pub fn set(text: &str, key: &Key, value: &str) -> Result<Option<Edits>, Error> {
    let [context, id, form] = key.as_slice() else { return Ok(None) };
    for m in messages(text)? {
        if m.context != *context || m.id != *id {
            continue;
        }
        let Some((_, _, range)) = m.forms.iter().find(|(f, ..)| f == form) else {
            return Ok(None); // The number of forms is the language's own.
        };
        let mut edits: Edits = Vec::new();
        if m.fuzzy {
            for r in &m.flags {
                let line = &text[r.clone()];
                let flags: Vec<&str> = line.trim().trim_start_matches("#,").split(',').map(str::trim).filter(|f| !f.is_empty() && *f != "fuzzy").collect();
                let end = &line[line.trim_end().len()..];
                edits.push((r.clone(), if flags.is_empty() { String::new() } else { format!("#, {}{}", flags.join(", "), end.trim_matches('\r')) }));
            }
            edits.extend(m.previous.iter().map(|r| (r.clone(), String::new())));
        }
        edits.push((range.clone(), quoted(value)));
        edits.sort_by_key(|(r, _)| r.start);
        return Ok(Some(edits));
    }
    if !form.is_empty() {
        return Ok(None);
    }
    let gap = match text {
        "" => "",
        t if t.ends_with("\n\n") || t.ends_with("\r\n\r\n") => "",
        t if t.ends_with('\n') => "\n",
        _ => "\n\n",
    };
    let context = if context.is_empty() { String::new() } else { format!("msgctxt {}\n", quoted(context)) };
    Ok(Some(vec![(text.len()..text.len(), format!("{gap}{context}msgid {}\nmsgstr {}\n", quoted(id), quoted(value)))]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply;

    const PO: &str = "# Header\nmsgid \"\"\nmsgstr \"\"\n\"Language: uk\\n\"\n\n#: a.py:1\n#, fuzzy, python-format\n#| msgid \"Old %s\"\nmsgid \"Hello %s\"\nmsgstr \"Привіт\"\n\
                      \n#, fuzzy\nmsgctxt \"menu\"\nmsgid \"\"\n\"Long \"\n\"text\"\nmsgstr \"\"\n\nmsgid \"day\"\nmsgid_plural \"days\"\nmsgstr[0] \"день\"\nmsgstr[1] \"дні\"\n\n#~ msgid \"gone\"\n#~ msgstr \"x\"\n";

    fn key(c: &str, id: &str, f: &str) -> Key {
        vec![c.into(), id.into(), f.into()]
    }

    #[test]
    fn reads() {
        let e = parse(PO).unwrap();
        let show: Vec<String> = e.iter().map(|e| format!("{}|{}|{}", e.key.join("/"), e.value, e.fuzzy)).collect();
        assert_eq!(show, ["/Hello %s/|Привіт|true", "menu/Long text/||true", "/day/0|день|false", "/day/1|дні|false"]);
        assert!(parse("").unwrap().is_empty());
        assert_eq!(parse("msgid \"a\"\nmsgstr \"b\n").unwrap_err().line, 1);
        assert!(parse("\"x\"\n").is_err() && parse("hello \"x\"").is_err() && parse("msgstr[ \"x\"").is_err() && parse("plain").is_err());
    }

    #[test]
    fn writes() {
        let set = |k: Key, v: &str| apply(PO, &set(PO, &k, v).unwrap().unwrap());
        assert_eq!(
            set(key("", "Hello %s", ""), "Вітаю, \"%s\""),
            PO.replace("#, fuzzy, python-format\n#| msgid \"Old %s\"\n", "#, python-format\n").replace("\"Привіт\"", "\"Вітаю, \\\"%s\\\"\"")
        );
        let long = set(key("menu", "Long text", ""), "a\nb\n");
        assert_eq!(long, PO.replace("#, fuzzy\nmsgctxt", "msgctxt").replace("\"text\"\nmsgstr \"\"", "\"text\"\nmsgstr \"\"\n\"a\\n\"\n\"b\\n\""));
        assert_eq!(set(key("", "day", "1"), "дня"), PO.replace("дні", "дня"));
        assert!(set(key("c", "new", ""), "x").ends_with("#~ msgstr \"x\"\n\nmsgctxt \"c\"\nmsgid \"new\"\nmsgstr \"x\"\n"));
        assert_eq!(super::set(PO, &key("", "day", "2"), "x").unwrap(), None);
    }
}
