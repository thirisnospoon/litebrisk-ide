//! Where the caret is in a JSON, YAML or TOML file. The file is half typed when somebody asks
//! for completion, so this reads the text itself: brackets in JSON, indentation in YAML,
//! table headers in TOML.

use crate::tree::{Format, Step};

#[derive(Clone, Debug, PartialEq)]
pub struct Caret {
    /// The path to the map a key is typed in, or to the value being typed.
    pub path: Vec<Step>,
    pub place: Place,
    /// The byte where the typed word begins, inside a quote if there is one.
    pub start: usize,
    /// The word is in quotes.
    pub quoted: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// A key; `present` are the others of its map, `finished` when the value follows already.
    Key { present: Vec<String>, finished: bool },
    Value,
}

pub fn caret(format: Format, text: &str, byte: usize) -> Option<Caret> {
    match format {
        Format::Json => json(text, byte),
        Format::Yaml => yaml(text, byte),
        Format::Toml => toml(text, byte),
    }
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    s.strip_prefix(['"', '\'']).map_or(s, |i| i.strip_suffix(['"', '\'']).unwrap_or(i)).to_string()
}

// --- JSON ---------------------------------------------------------------------------------

enum Frame {
    Map { keys: Vec<String>, key: Option<String> },
    Seq(usize),
}

fn json(text: &str, byte: usize) -> Option<Caret> {
    let b = text.as_bytes();
    let mut stack: Vec<Frame> = Vec::new();
    let mut found: Option<(Caret, usize)> = None;
    let mut i = 0;
    let word_end = |mut i: usize| {
        while i < b.len() && !matches!(b[i], b',' | b':' | b'{' | b'}' | b'[' | b']' | b'"') && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        i
    };
    while i < b.len() {
        // A token that holds the caret, or the first one after it.
        let (from, to, string) = match b[i] {
            c if c.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = text[i..].find('\n').map_or(b.len(), |n| i + n);
                if (i + 1..=end).contains(&byte) {
                    return None;
                }
                i = end;
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = text[i..].find("*/").map_or(b.len(), |n| i + n + 2);
                if (i + 1..end).contains(&byte) {
                    return None;
                }
                i = end;
                continue;
            }
            b'"' => {
                let mut e = i + 1;
                while e < b.len() && b[e] != b'"' && b[e] != b'\n' {
                    e += if b[e] == b'\\' { 2 } else { 1 };
                }
                (i, (e + usize::from(b.get(e) == Some(&b'"'))).min(b.len()), true)
            }
            b'{' | b'}' | b'[' | b']' | b':' | b',' => (i, i + 1, false),
            _ => (i, word_end(i).max(i + 1), false),
        };
        let punct = !string && matches!(b[from], b'{' | b'}' | b'[' | b']' | b':' | b',');
        if found.is_none() && (byte <= from || !punct && byte <= to && !(string && byte == to && b[to - 1] == b'"' && to - from > 1)) {
            let start = if byte <= from { byte } else { from + usize::from(string) };
            let quoted = string && byte > from;
            found = Some((json_caret(&stack, start, quoted)?, stack.len()));
        }
        if let Some((c, depth)) = &found {
            if stack.len() < *depth {
                break;
            }
            let _ = c;
        }
        match b[from] {
            b'{' if !string => stack.push(Frame::Map { keys: Vec::new(), key: None }),
            b'[' if !string => stack.push(Frame::Seq(0)),
            b'}' | b']' if !string => {
                stack.pop();
                if found.as_ref().is_some_and(|(_, depth)| stack.len() < *depth) {
                    break;
                }
            }
            b',' if !string => match stack.last_mut() {
                Some(Frame::Map { key, .. }) => *key = None,
                Some(Frame::Seq(n)) => *n += 1,
                None => {}
            },
            b':' if !string => {}
            _ => {
                let next = text[to.min(text.len())..].trim_start().starts_with(':');
                if let Some(Frame::Map { keys, key }) = stack.last_mut() {
                    if key.is_none() && (next || string) {
                        let name = unquote(text.get(from..to).unwrap_or_default());
                        let here = (from..=to).contains(&byte);
                        if !here {
                            keys.push(name.clone());
                        }
                        // Keys of the caret's map that come after it.
                        if let Some((Caret { place: Place::Key { present, finished }, .. }, depth)) = &mut found {
                            if *depth == stack.len() {
                                if here {
                                    *finished = next;
                                } else {
                                    present.push(name.clone());
                                }
                            }
                        }
                        if let Some(Frame::Map { key, .. }) = stack.last_mut() {
                            *key = Some(name);
                        }
                    }
                }
            }
        }
        i = to;
    }
    match found {
        Some((c, _)) => Some(c),
        None => json_caret(&stack, byte, false),
    }
}

fn json_caret(stack: &[Frame], start: usize, quoted: bool) -> Option<Caret> {
    let (last, above) = stack.split_last()?;
    let step = |f: &Frame| match f {
        Frame::Map { key, .. } => key.clone().map(Step::Key),
        Frame::Seq(n) => Some(Step::Index(*n)),
    };
    let mut path: Vec<Step> = above.iter().filter_map(step).collect();
    let place = match last {
        Frame::Map { keys, key: None } => Place::Key { present: keys.clone(), finished: false },
        _ => {
            path.extend(step(last));
            Place::Value
        }
    };
    Some(Caret { path, place, start, quoted })
}

// --- YAML ---------------------------------------------------------------------------------

enum Part {
    /// `- ` at this column.
    Dash(usize),
    /// A key at this column, and the text after its colon.
    Key(usize, String, String),
}

/// The dashes and the key of a line. Tabs count as one column, as YAML forbids them anyway.
fn yaml_parts(line: &str) -> (Vec<Part>, usize) {
    let mut at = line.len() - line.trim_start().len();
    let mut out = Vec::new();
    while let Some(rest) = line[at..].strip_prefix('-').filter(|r| r.is_empty() || r.starts_with(' ')) {
        out.push(Part::Dash(at));
        at += 1 + rest.len() - rest.trim_start().len();
    }
    if let Some(c) = yaml_colon(&line[at..]) {
        out.push(Part::Key(at, unquote(&line[at..at + c]), without_comment(&line[at + c + 1..]).trim().to_string()));
    }
    (out, at)
}

/// The colon after a key: followed by a space or the end, outside quotes.
fn yaml_colon(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut quote = None;
    for (i, &c) in b.iter().enumerate() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') if i == 0 => quote = Some(c),
            (None, b'#') if i == 0 || b[i - 1] == b' ' => return None,
            (None, b'{' | b'[') if i == 0 => return None,
            (None, b':') if b.get(i + 1).is_none_or(|n| n.is_ascii_whitespace()) => return Some(i),
            _ => {}
        }
    }
    None
}

fn without_comment(s: &str) -> &str {
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '#') if i == 0 || s[..i].ends_with([' ', '\t']) => return &s[..i],
            _ => {}
        }
    }
    s
}

fn yaml(text: &str, byte: usize) -> Option<Caret> {
    let ls = text[..byte].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[ls..byte];
    if without_comment(before).len() < before.len() {
        return None;
    }
    let line_end = text[ls..].find('\n').map_or(text.len(), |i| ls + i);
    let rest = text[byte..line_end].trim_end_matches('\r');
    let (parts, content) = yaml_parts(before);
    // The path from the caret up, and the column its container is left of.
    let mut up: Vec<Step> = Vec::new();
    let (place, start, quoted, mut col, mut dash_ok);
    let key_here = parts.iter().rev().find_map(|p| if let Part::Key(c, k, v) = p { Some((*c, k.clone(), v.clone())) } else { None });
    let word = |from: usize| {
        let s = &before[from..];
        let lead = s.len() - s.trim_start().len();
        let q = s.trim_start().starts_with(['"', '\'']);
        (ls + from + lead + usize::from(q), q)
    };
    match key_here {
        Some((c, k, value)) => {
            if value.starts_with(['|', '>']) || value.starts_with('{') {
                return None;
            }
            up.push(Step::Key(k));
            let from = c + yaml_colon(&before[c..])? + 1;
            // An item of `[a, b`.
            let flow = value.starts_with('[');
            if flow && value.ends_with(']') {
                return None;
            }
            let from = if flow { before.rfind([',', '['])? + 1 } else { from };
            if flow {
                up.insert(0, Step::Index(0));
            }
            (start, quoted) = word(from);
            place = Place::Value;
            (col, dash_ok) = (c, false);
        }
        None => {
            (start, quoted) = word(content);
            place = Place::Key { present: Vec::new(), finished: yaml_colon(rest).is_some() };
            (col, dash_ok) = (content, true);
        }
    }
    // Dashes before it on the same line.
    for p in parts.iter().rev() {
        if let Part::Dash(c) = p {
            up.push(Step::Index(0));
            (col, dash_ok) = (*c, false);
        }
    }
    let key_col = if matches!(place, Place::Key { .. }) { Some(content) } else { None };
    let on_dash = parts.iter().any(|p| matches!(p, Part::Dash(_)));
    let mut present = Vec::new();
    let mut same_map = !on_dash;
    let mut parent_scalar = false;
    for line in text[..ls].lines().rev() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t == "---" {
            break;
        }
        let (parts, _) = yaml_parts(line);
        for p in parts.iter().rev() {
            match p {
                Part::Key(c, k, v) => {
                    if same_map && Some(*c) == key_col {
                        present.push(k.clone());
                    }
                    // A list may stand at its key's own column.
                    let list = matches!(up.last(), Some(Step::Index(_)));
                    if *c < col || list && *c == col {
                        if v.starts_with(['|', '>']) {
                            return None;
                        }
                        parent_scalar |= !v.is_empty() && !v.starts_with(['&', '!']);
                        up.push(Step::Key(k.clone()));
                        same_map = false;
                        (col, dash_ok) = (*c, true);
                    }
                }
                Part::Dash(c) => {
                    if dash_ok && *c < col || *c < col {
                        up.push(Step::Index(0));
                        same_map = false;
                        (col, dash_ok) = (*c, false);
                    }
                }
            }
        }
        if col == 0 && key_col != Some(0) && !matches!(up.last(), Some(Step::Index(_))) {
            break;
        }
    }
    if parent_scalar {
        return None;
    }
    // The keys of the same map below.
    if let Some(kc) = key_col {
        for line in text[line_end..].lines().skip(1) {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let (parts, at) = yaml_parts(line);
            let first = line.len() - line.trim_start().len();
            if first < kc || t == "---" {
                break;
            }
            if let (Some(Part::Key(c, k, _)), true) = (parts.last(), at == kc && parts.len() == 1) {
                debug_assert_eq!(*c, kc);
                present.push(k.clone());
            }
        }
    }
    up.reverse();
    let place = match place {
        Place::Key { finished, .. } => Place::Key { present, finished },
        v => v,
    };
    Some(Caret { path: up, place, start, quoted })
}

// --- TOML ---------------------------------------------------------------------------------

/// The parts of `a."b.c".d`.
fn toml_keys(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote) = (Vec::new(), String::new(), None);
    for c in s.chars() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '.') => out.push(std::mem::take(&mut cur).trim().to_string()),
            _ => cur.push(c),
        }
    }
    out.push(cur.trim().to_string());
    out
}

fn steps(keys: Vec<String>) -> impl Iterator<Item = Step> {
    keys.into_iter().map(Step::Key)
}

/// The path of a header line `[a.b]` or `[[a.b]]`.
fn toml_header(line: &str) -> Option<Vec<Step>> {
    let t = without_comment(line).trim();
    let list = t.starts_with("[[");
    let inner = if list { t.strip_prefix("[[")?.strip_suffix("]]")? } else { t.strip_prefix('[')?.strip_suffix(']')? };
    let mut out: Vec<Step> = steps(toml_keys(inner)).collect();
    if list {
        out.push(Step::Index(0));
    }
    Some(out)
}

/// The value of a `key = ` that begins at `from`, up to `to`: how deep in `[` it is, and
/// whether a string is open (where it began).
fn toml_open(text: &str, from: usize, to: usize) -> (usize, Option<usize>, usize) {
    let b = text.as_bytes();
    let (mut depth, mut i, mut last) = (0usize, from, from);
    while i < to {
        match b[i] {
            b'#' => i = text[i..].find('\n').map_or(to, |n| i + n),
            q @ (b'"' | b'\'') => {
                let mut e = i + 1;
                while e < to && b[e] != q && b[e] != b'\n' {
                    e += if b[e] == b'\\' && q == b'"' { 2 } else { 1 };
                }
                if e >= to {
                    return (depth, Some(i), last);
                }
                i = e;
            }
            b'[' => {
                depth += 1;
                last = i + 1;
            }
            b']' => depth = depth.saturating_sub(1),
            b',' => last = i + 1,
            _ => {}
        }
        i += 1;
    }
    (depth, None, last)
}

fn toml(text: &str, byte: usize) -> Option<Caret> {
    let ls = text[..byte].rfind('\n').map_or(0, |i| i + 1);
    let before = &text[ls..byte];
    if without_comment(before).len() < before.len() {
        return None;
    }
    let line_end = text[ls..].find('\n').map_or(text.len(), |i| ls + i);
    // The table the line is in, and the last `key =` above it.
    let (mut table, mut key, mut present, mut at) = (Vec::new(), None, Vec::new(), 0);
    for line in text[..ls].split_inclusive('\n') {
        let from = at;
        at += line.len();
        // Inside an array over several lines nothing is a key.
        if key.as_ref().is_some_and(|(_, v)| toml_open(text, *v, from).0 > 0) {
            continue;
        }
        if let Some(h) = toml_header(line) {
            (table, key) = (h, None);
            present.clear();
        } else if let Some((k, _)) = without_comment(line).split_once('=').filter(|(k, _)| !k.trim().is_empty()) {
            present.push(unquote(k));
            key = Some((toml_keys(k), from + k.len() + 1));
        }
    }
    let value = |mut path: Vec<Step>, keys: Vec<String>, from: usize| {
        let (depth, string, last) = toml_open(text, from, byte);
        path.extend(steps(keys));
        path.extend((0..depth).map(|_| Step::Index(0)));
        let lead = text[last..byte].len() - text[last..byte].trim_start().len();
        // Inline tables stay as they are.
        let inline = text[from..byte].contains('{');
        (!inline).then(|| Caret { path, place: Place::Value, start: string.map_or(last + lead, |s| s + 1), quoted: string.is_some() })
    };
    if let Some((k, v)) = key {
        if toml_open(text, v, ls).0 > 0 {
            return value(table, k, v);
        }
    }
    let t = before.trim_start();
    if t.starts_with('[') {
        let from = before.rfind(['[', '.'])? + 1;
        let above = before[..from].trim_start().trim_start_matches('[');
        let path = above.strip_suffix('.').map(toml_keys).unwrap_or_default();
        let finished = text[byte..line_end].contains(']');
        return Some(Caret { path: steps(path).collect(), place: Place::Key { present: Vec::new(), finished }, start: ls + from, quoted: false });
    }
    if let Some((k, _)) = before.split_once('=') {
        return value(table, toml_keys(k), ls + k.len() + 1);
    }
    for line in text[line_end..].lines().skip(1).take_while(|l| !l.starts_with('[')) {
        present.extend(without_comment(line).split_once('=').map(|(k, _)| unquote(k)));
    }
    let mut keys = toml_keys(before);
    let last = keys.pop()?;
    let mut path = table;
    path.extend(steps(keys));
    let quoted = t.starts_with('"');
    let finished = text[byte..line_end].contains('=');
    Some(Caret { path, place: Place::Key { present, finished }, start: byte - last.len().min(before.len()), quoted })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` is the caret: the path, `key(others)` or `value`, and the typed word.
    fn at(format: Format, marked: &str) -> String {
        let byte = marked.find('¦').unwrap();
        let text = marked.replace('¦', "");
        let Some(c) = caret(format, &text, byte) else { return "-".into() };
        let path: Vec<String> = c.path.iter().map(|s| match s {
            Step::Key(k) => k.clone(),
            Step::Index(i) => i.to_string(),
        }).collect();
        let place = match c.place {
            Place::Key { present, finished } => format!("key({}){}", present.join(" "), if finished { ":" } else { "" }),
            Place::Value => "value".into(),
        };
        format!("{} {place} {}{}", path.join("/"), if c.quoted { "\"" } else { "" }, &text[c.start..byte])
    }

    #[test]
    fn json_places() {
        let j = |t| at(Format::Json, t);
        assert_eq!(j("{¦}"), " key() ");
        assert_eq!(j("{\"a\": 1, \"b¦\": 2, \"c\": {\"d\": 1}}"), " key(a c): \"b");
        assert_eq!(j("{\"a\": 1, \"b¦"), " key(a) \"b");
        assert_eq!(j("{\"a\": {\"x\": [1, {\"y\": \"q¦\"}]}}"), "a/x/1/y value \"q");
        assert_eq!(j("{\"a\": tr¦\n}"), "a value tr");
        assert_eq!(j("{\"a\": ¦}"), "a value ");
        assert_eq!(j("{\"a\": [\"x\", ¦"), "a/1 value ");
        assert_eq!(j("{\"a\": 1, // ¦\n}"), "-");
        assert_eq!(j("{\"a}\\\"\": {¦"), "a}\\\" key() ");
        assert_eq!(j("¦"), "-");
    }

    #[test]
    fn yaml_places() {
        let y = |t| at(Format::Yaml, t);
        assert_eq!(y("¦"), " key() ");
        assert_eq!(y("a: 1\nb¦\nc: 2\n"), " key(a c) b");
        assert_eq!(y("services:\n  web:\n    image: x\n    bu¦\n    ports: []\n  db:\n    x: 1\n"), "services/web key(image ports) bu");
        assert_eq!(y("a:\n  b:\n  - c: 1\n    d: ¦\n"), "a/b/0/d value ");
        assert_eq!(y("a:\n  b:\n  - c: 1\n    d¦\n"), "a/b/0 key(c) d");
        assert_eq!(y("a:\n- ¦"), "a/0 key() ");
        assert_eq!(y("a:\n  - x: \"y¦"), "a/0/x value \"y");
        assert_eq!(y("on: [push, pu¦]"), "on/0 value pu");
        assert_eq!(y("run: |\n  echo ¦\n"), "-");
        assert_eq!(y("a: 1 # ¦"), "-");
        assert_eq!(y("a:\r\n  b¦: 1\r\n"), "a key(): b");
        assert_eq!(y("a:\n  # note\n\n  b: 1\nc:\n  ¦"), "c key() ");
        assert_eq!(y("a: 1\n---\n¦"), " key() ");
        assert_eq!(y("\"q r\":\n  й: ¦"), "q r/й value ");
    }

    #[test]
    fn toml_places() {
        let t = |t| at(Format::Toml, t);
        assert_eq!(t("a = 1\n¦"), " key(a) ");
        assert_eq!(t("[project]\nname = \"x\"\nde¦\nversion = 1\n[tool]\nz = 1\n"), "project key(name version) de");
        assert_eq!(t("[tool.ruff]\nselect = [\n  \"E\", # x]\n  \"F¦\"\n]\n"), "tool.ruff/select/0 value \"F".replace("tool.ruff", "tool/ruff"));
        assert_eq!(t("[tool.ru¦]"), "tool key(): ru");
        assert_eq!(t("[¦"), " key() ");
        assert_eq!(t("[[tool.x]]\nk = tr¦"), "tool/x/0/k value tr");
        assert_eq!(t("[a.\"b.c\"]\nd.e¦"), "a/b.c/d key() e");
        assert_eq!(t("a = \"#x¦\""), "a value \"#x");
        assert_eq!(t("a = 1 # ¦"), "-");
    }

    #[test]
    fn never_panics() {
        for t in ["{\"a\\", "- - - x: [", "a = [[\"", "\"", "'", "[a.", "🙂: й\n  - 'x", "/*", "{]}:,", "a:\n\t- b"] {
            for f in [Format::Json, Format::Yaml, Format::Toml] {
                for b in (0..=t.len()).filter(|&b| t.is_char_boundary(b)) {
                    let _ = caret(f, t, b);
                }
            }
        }
    }
}
