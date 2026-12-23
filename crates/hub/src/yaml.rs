//! The part of YAML that workflow files are written in: block and flow maps and lists, plain
//! and quoted scalars, block scalars and comments. Anchors, tags and several documents are
//! not read. Broken input gives what could be read, never an error: the file may be half typed.

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Yaml {
    #[default]
    Null,
    Text(String),
    List(Vec<Yaml>),
    Map(Vec<Entry>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    /// 0-based.
    pub line: usize,
    pub value: Yaml,
}

/// Deeper than any workflow; a file made to overflow the stack stops here.
const MAX_DEPTH: usize = 40;

impl Yaml {
    pub fn parse(text: &str) -> Yaml {
        let lines: Vec<Line> = text.lines().enumerate().map(|(n, l)| Line::new(n, l)).collect();
        let mut p = Parser { lines, at: 0 };
        p.block(0, 0)
    }

    pub fn get(&self, key: &str) -> Option<&Yaml> {
        self.entry(key).map(|e| &e.value)
    }

    pub fn entry(&self, key: &str) -> Option<&Entry> {
        self.entries().iter().find(|e| e.key == key)
    }

    pub fn entries(&self) -> &[Entry] {
        match self {
            Yaml::Map(m) => m,
            _ => &[],
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Yaml::Text(t) => Some(t),
            _ => None,
        }
    }

    /// The texts of a list; a single text is a list of one, as workflows allow.
    pub fn texts(&self) -> Vec<String> {
        match self {
            Yaml::Text(t) => vec![t.clone()],
            Yaml::List(l) => l.iter().filter_map(Yaml::text).map(str::to_string).collect(),
            _ => Vec::new(),
        }
    }
}

struct Line {
    number: usize,
    indent: usize,
    /// Without the indent and comment; empty for a blank line.
    text: String,
    raw: String,
}

impl Line {
    fn new(number: usize, raw: &str) -> Line {
        let raw = raw.trim_end().trim_start_matches('\u{feff}');
        let body = raw.trim_start_matches([' ', '\t']);
        Line { number, indent: raw.len() - body.len(), text: without_comment(body).to_string(), raw: raw.to_string() }
    }
}

fn without_comment(s: &str) -> &str {
    let mut quote = None;
    let mut before = ' ';
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (Some(q), _) if q == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') if matches!(before, ' ' | '[' | '{' | ',' | ':') => quote = Some(c),
            (None, '#') if before == ' ' => return s[..i].trim_end(),
            _ => {}
        }
        before = c;
    }
    s.trim_end()
}

struct Parser {
    lines: Vec<Line>,
    at: usize,
}

impl Parser {
    fn skip_blank(&mut self) {
        while self.lines.get(self.at).is_some_and(|l| l.text.is_empty() || l.text == "---") {
            self.at += 1;
        }
    }

    /// The map, list or scalar whose lines are indented by `min` or more.
    fn block(&mut self, min: usize, depth: usize) -> Yaml {
        self.skip_blank();
        let Some(first) = self.lines.get(self.at).filter(|l| l.indent >= min && depth < MAX_DEPTH) else { return Yaml::Null };
        let indent = first.indent;
        if is_item(&first.text) {
            return self.list(indent, depth);
        }
        if split_key(&first.text).is_none() {
            let mut text = first.text.clone();
            self.at += 1;
            self.join_flow(&mut text);
            return scalar(&text);
        }
        self.map(indent, depth)
    }

    fn map(&mut self, indent: usize, depth: usize) -> Yaml {
        let mut out = Vec::new();
        loop {
            self.skip_blank();
            let Some(l) = self.lines.get(self.at).filter(|l| l.indent >= indent) else { break };
            let (line, own) = (l.number, l.indent == indent);
            let Some((key, rest)) = split_key(&l.text).filter(|_| own) else {
                // A line that fits nowhere: skipped, so the rest of the file is still read.
                self.at += 1;
                continue;
            };
            let value = self.value(rest, indent, depth);
            out.push(Entry { key, line, value });
        }
        Yaml::Map(out)
    }

    /// What follows `key:` on its line (`rest`) or below it. The current line is the key's.
    fn value(&mut self, rest: String, indent: usize, depth: usize) -> Yaml {
        self.at += 1;
        if rest.is_empty() {
            self.skip_blank();
            // A list may stand at its key's own indent.
            let min = if self.lines.get(self.at).is_some_and(|l| l.indent == indent && is_item(&l.text)) { indent } else { indent + 1 };
            return self.block(min, depth + 1);
        }
        if rest.starts_with(['|', '>']) {
            return Yaml::Text(self.block_scalar(indent, rest.starts_with('>')));
        }
        let mut text = rest;
        self.join_flow(&mut text);
        scalar(&text)
    }

    fn list(&mut self, indent: usize, depth: usize) -> Yaml {
        let mut out = Vec::new();
        loop {
            self.skip_blank();
            let Some(l) = self.lines.get_mut(self.at).filter(|l| l.indent == indent && is_item(&l.text)) else { break };
            let rest = l.text[1..].trim_start().to_string();
            if rest.is_empty() {
                self.at += 1;
                out.push(self.block(indent + 1, depth + 1));
            } else if depth < MAX_DEPTH && (split_key(&rest).is_some() || is_item(&rest)) {
                // `- key: value`: the item is a map that starts after the dash.
                l.indent += l.text.len() - rest.len();
                l.text = rest;
                let inner = l.indent;
                out.push(self.block(inner, depth + 1));
            } else {
                out.push(self.value(rest, indent, depth));
            }
        }
        Yaml::List(out)
    }

    /// `[a, b` goes on until its bracket closes.
    fn join_flow(&mut self, text: &mut String) {
        while text.starts_with(['[', '{']) && !closed(text) {
            let Some(l) = self.lines.get(self.at) else { break };
            text.push(' ');
            text.push_str(&l.text);
            self.at += 1;
        }
    }

    fn block_scalar(&mut self, indent: usize, folded: bool) -> String {
        let mut lines: Vec<&str> = Vec::new();
        let mut own = None;
        while let Some(l) = self.lines.get(self.at) {
            if !l.raw.is_empty() {
                if l.indent <= indent {
                    break;
                }
                own.get_or_insert(l.indent);
            }
            lines.push(l.raw.get(own.unwrap_or(0).min(l.indent)..).unwrap_or(""));
            self.at += 1;
        }
        lines.join(if folded { " " } else { "\n" }).trim_end().to_string()
    }
}

fn is_item(s: &str) -> bool {
    s == "-" || s.starts_with("- ")
}

fn closed(s: &str) -> bool {
    let mut depth = 0i32;
    let mut quote = None;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), _) if q == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => depth -= 1,
            _ => {}
        }
    }
    depth <= 0
}

/// `key: rest`; the key without its quotes.
fn split_key(s: &str) -> Option<(String, String)> {
    if s.starts_with(['[', '{', '|', '>', '#']) {
        return None;
    }
    if let Some(q) = s.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let end = s[1..].find(q)? + 1;
        let rest = s[end + 1..].trim_start().strip_prefix(':')?;
        return (rest.is_empty() || rest.starts_with(' ')).then(|| (s[1..end].to_string(), rest.trim().to_string()));
    }
    let at = s.char_indices().find(|(i, c)| *c == ':' && matches!(s.as_bytes().get(i + 1), None | Some(b' ')))?.0;
    Some((s[..at].trim_end().to_string(), s[at + 1..].trim().to_string()))
}

fn scalar(s: &str) -> Yaml {
    if s.starts_with(['[', '{']) {
        let mut chars = s.chars().peekable();
        return flow(&mut chars, 0);
    }
    match unquote(s) {
        Some(t) => Yaml::Text(t),
        None if matches!(s, "" | "~" | "null") => Yaml::Null,
        None => Yaml::Text(s.to_string()),
    }
}

/// The text of a quoted scalar; None when it is not one.
fn unquote(s: &str) -> Option<String> {
    let q = s.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = s[1..].strip_suffix(q)?;
    if q == '\'' {
        return Some(inner.replace("''", "'"));
    }
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(c) => out.push(c),
                None => {}
            },
            c => out.push(c),
        }
    }
    Some(out)
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

fn flow(chars: &mut Chars, depth: usize) -> Yaml {
    while chars.next_if(|c| c.is_whitespace()).is_some() {}
    match chars.peek() {
        Some('[') if depth < MAX_DEPTH => {
            chars.next();
            let mut out = Vec::new();
            while flow_more(chars, ']') {
                out.push(flow(chars, depth + 1));
            }
            Yaml::List(out)
        }
        Some('{') if depth < MAX_DEPTH => {
            chars.next();
            let mut out = Vec::new();
            while flow_more(chars, '}') {
                let text = flow_text(chars, true);
                let named = chars.next_if_eq(&':').is_some();
                // As below: a bracket that closes nothing has to be passed.
                if text.is_empty() && !named {
                    chars.next();
                    continue;
                }
                let key = match scalar(text.trim()) {
                    Yaml::Text(t) => t,
                    _ => String::new(),
                };
                let value = if named { flow(chars, depth + 1) } else { Yaml::Null };
                out.push(Entry { key, line: 0, value });
            }
            Yaml::Map(out)
        }
        _ => {
            let text = flow_text(chars, false);
            // A bracket that closes nothing would be looked at for ever.
            if text.is_empty() {
                chars.next();
            }
            scalar_word(text.trim())
        }
    }
}

fn scalar_word(s: &str) -> Yaml {
    if s.starts_with(['[', '{']) {
        Yaml::Text(s.to_string())
    } else {
        scalar(s)
    }
}

/// Skips separators; whether another item comes before `close`, which it eats.
fn flow_more(chars: &mut Chars, close: char) -> bool {
    while chars.next_if(|c| c.is_whitespace() || *c == ',').is_some() {}
    chars.peek().is_some() && chars.next_if_eq(&close).is_none()
}

fn flow_text(chars: &mut Chars, key: bool) -> String {
    let mut out = String::new();
    let mut quote = None;
    while let Some(&c) = chars.peek() {
        match quote {
            Some(q) if q == c => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'') && out.trim().is_empty() => quote = Some(c),
            None if matches!(c, ',' | ']' | '}') || (key && c == ':') => break,
            None => {}
        }
        out.push(c);
        chars.next();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_and_lists() {
        let y = Yaml::parse(
            "name: CI # the name\r\non:\r\n  push:\r\n    branches: [main, 'rel/*']\r\njobs:\r\n  a:\r\n    needs:\r\n    - x\r\n    - \"y: z\"\r\n    steps:\r\n      - uses: actions/checkout@v4\r\n        with:\r\n          depth: 0\r\n      - run: |\r\n          echo \"a: b\"\r\n\r\n            deep\r\n      - plain\r\n  b: {needs: a, 'if': \"x, y\"}\r\n",
        );
        assert_eq!(y.get("name").and_then(Yaml::text), Some("CI"));
        assert_eq!(y.get("on").unwrap().get("push").unwrap().get("branches").unwrap().texts(), ["main", "rel/*"]);
        let a = y.get("jobs").unwrap().get("a").unwrap();
        assert_eq!(a.get("needs").unwrap().texts(), ["x", "y: z"]);
        let Some(Yaml::List(steps)) = a.get("steps") else { panic!("{a:?}") };
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].get("with").unwrap().get("depth").and_then(Yaml::text), Some("0"));
        assert_eq!(steps[1].get("run").and_then(Yaml::text), Some("echo \"a: b\"\n\n  deep"));
        assert_eq!(steps[2].text(), Some("plain"));
        let b = y.get("jobs").unwrap().entry("b").unwrap();
        assert_eq!((b.line, b.value.get("needs").and_then(Yaml::text), b.value.get("if").and_then(Yaml::text)), (18, Some("a"), Some("x, y")));
    }

    #[test]
    fn flow_over_lines_and_colons() {
        let y = Yaml::parse("m:\n  os: [\n    ubuntu,  # one\n    'win dows',\n  ]\nurl: http://x/y\nempty:\nnext: \"a\\nb # c\"\n");
        assert_eq!(y.get("m").unwrap().get("os").unwrap().texts(), ["ubuntu", "win dows"]);
        assert_eq!(y.get("url").and_then(Yaml::text), Some("http://x/y"));
        assert_eq!(y.get("empty"), Some(&Yaml::Null));
        assert_eq!(y.get("next").and_then(Yaml::text), Some("a\nb # c"));
    }

    #[test]
    fn broken_input_ends() {
        for s in ["", "---", "\u{feff}a: 1", "a: [1, {b: ", "- - - x", "}{][", "a: ]\nb: 1", "\t\tx\n y: 'q", "a:\n    b: 1\n  c: 2\n d", "[}", "{]: }", "ключ: 'значение'", "- |", "a: {x: ]}", "{]", "{a: 1]", "[{]}]"] {
            Yaml::parse(s);
        }
        assert_eq!(Yaml::parse("a:\n    b: 1\n  c: 2\nd: 3").get("d").and_then(Yaml::text), Some("3"));
        Yaml::parse(&"[".repeat(100_000));
        Yaml::parse(&"- ".repeat(50_000));
        let deep: String = (0..3000).map(|i| format!("{}a:\n", " ".repeat(i))).collect();
        Yaml::parse(&deep);
    }
}
