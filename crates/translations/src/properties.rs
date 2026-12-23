//! Java's `.properties`.

use crate::{follows, Edits, Entry, Key};

/// A line's key and value with the lines it goes on to: `(start, key end, value start, end)`.
fn lines(text: &str) -> Vec<(usize, usize, usize, usize)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut at = if text.starts_with('\u{feff}') { 3 } else { 0 };
    while at < b.len() {
        while at < b.len() && matches!(b[at], b' ' | b'\t' | b'\x0c' | b'\n' | b'\r') {
            at += 1;
        }
        if at >= b.len() {
            break;
        }
        let comment = matches!(b[at], b'#' | b'!');
        let start = at;
        let (mut key_end, mut escaped) = (None, false);
        while at < b.len() {
            match b[at] {
                b'\n' if comment || !escaped => break,
                b'\r' if escaped && b.get(at + 1) == Some(&b'\n') => {
                    at += 1;
                    continue;
                }
                b'=' | b':' | b' ' | b'\t' if !escaped && key_end.is_none() => key_end = Some(at),
                _ => {}
            }
            escaped = b[at] == b'\\' && !escaped;
            at += 1;
        }
        let end = start + text[start..at].trim_end_matches('\r').len();
        if comment {
            continue;
        }
        let key_end = key_end.unwrap_or(end).min(end);
        let rest = &text[key_end..end];
        let t = rest.trim_start_matches([' ', '\t']);
        let t = t.strip_prefix(['=', ':']).unwrap_or(t).trim_start_matches([' ', '\t']);
        out.push((start, key_end, end - t.len(), end));
    }
    out
}

fn decode(raw: &str) -> String {
    let mut out = String::new();
    let mut units: Vec<u16> = Vec::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        let unit = (c == '\\' && chars.peek() == Some(&'u')).then(|| {
            chars.next();
            u16::from_str_radix(&chars.by_ref().take(4).collect::<String>(), 16).unwrap_or(0xfffd)
        });
        if let Some(u) = unit {
            units.push(u);
            continue;
        }
        out.push_str(&String::from_utf16_lossy(&std::mem::take(&mut units)));
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') if chars.peek() != Some(&'\n') => out.push('\r'),
            // The value goes on in the next line, after its indent.
            Some('\n' | '\r') => while chars.next_if(|c| matches!(c, ' ' | '\t' | '\n')).is_some() {},
            Some(c) => out.push(c),
            None => {}
        }
    }
    out + &String::from_utf16_lossy(&units)
}

fn encode(s: &str, key: bool, ascii: bool) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            ' ' if key || i == 0 => out.push_str("\\ "),
            '=' | ':' if key => {
                out.push('\\');
                out.push(c);
            }
            '#' | '!' if key && i == 0 => {
                out.push('\\');
                out.push(c);
            }
            c if ascii && !c.is_ascii() => {
                for u in c.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out
}

pub fn parse(text: &str) -> Vec<Entry> {
    lines(text)
        .into_iter()
        .map(|(start, key_end, value, end)| Entry {
            key: vec![decode(&text[start..key_end])],
            value: decode(&text[value..end]),
            range: value..end,
            fuzzy: false,
        })
        .collect()
}

pub fn set(text: &str, key: &Key, value: &str, order: &[Key]) -> Edits {
    // Before Java 9 these files are Latin-1: everything else is `\uXXXX`.
    let ascii = text.is_ascii() && text.contains("\\u");
    let entries = parse(text);
    let value = encode(value, false, ascii);
    // Of a key that is there twice, the last one counts.
    if let Some(e) = entries.iter().rev().find(|e| e.key == *key) {
        let bare = !text[..e.range.start].ends_with([' ', '\t', '=', ':']);
        return vec![(e.range.clone(), if bare { format!("={value}") } else { value })];
    }
    let sample = lines(text).into_iter().find(|(_, k, v, _)| v > k).map_or("=", |(_, k, v, _)| &text[k..v]);
    let line = format!("{}{sample}{value}", encode(&key.concat(), true, ascii));
    let before = follows(key, order, |n| entries.iter().any(|e| e.key[0] == n));
    let at = before.and_then(|b| entries.iter().rev().find(|e| e.key[0] == b)).map(|e| e.range.end);
    match at {
        Some(at) => vec![(at..at, format!("\n{line}"))],
        None => {
            let gap = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
            vec![(text.len()..text.len(), format!("{gap}{line}\n"))]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply;

    fn list(s: &str) -> Vec<String> {
        parse(s).into_iter().map(|e| format!("{}|{}", e.key[0], e.value)).collect()
    }

    #[test]
    fn reads() {
        assert_eq!(
            list("# c=1 \\\na = 1\n! x\n b\\ c:two \\\n   lines\r\nd\ne=\\u0416\\ud83c\\udf89 = x\nf  g\nh=C:\\\\x\n"),
            ["a|1", "b c|two lines", "d|", "e|Ж🎉 = x", "f|g", "h|C:\\x"]
        );
        assert_eq!(list("a=1\\\r\n  2\r\nb=\r\n"), ["a|12", "b|"]);
        assert!(list("").is_empty());
        assert_eq!(list("a=\\"), ["a|"]);
    }

    #[test]
    fn writes() {
        let set1 = |s: &str, k: &str, v: &str, order: &[&str]| {
            let order: Vec<Key> = order.iter().map(|k| vec![k.to_string()]).collect();
            let out = apply(s, &set(s, &vec![k.to_string()], v, &order));
            assert!(list(&out).contains(&format!("{k}|{v}")), "{out}");
            out
        };
        assert_eq!(set1("# x\na : 1\nb=2\n", "a", " z\n", &[]), "# x\na : \\ z\\n\nb=2\n");
        assert_eq!(set1("a : 1\nc : 3", "b b", "2", &["a", "b b", "c"]), "a : 1\nb\\ b : 2\nc : 3");
        assert_eq!(set1("a=\\u0416", "b", "Ж", &[]), "a=\\u0416\nb=\\u0416\n");
        assert_eq!(set1("a=Ж\n", "b", "Ж", &[]), "a=Ж\nb=Ж\n");
        assert_eq!(set1("", "a", "1", &[]), "a=1\n");
        assert_eq!(set1("a", "a", "1", &[]), "a=1");
    }
}
