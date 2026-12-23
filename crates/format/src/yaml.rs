//! YAML: nested blocks indented by the unit, one space after `:` and `-`, one space before a
//! trailing comment, no trailing spaces, at most two blank lines in a row. A list under a key
//! keeps its own indentation style (at the key, or deeper). What a reader of the file sees as
//! data is not touched: scalars, block text (`|`, `>`) and flow collections go through as
//! written, only moved with their parent. The result is read back and compared with the
//! original; anything this module does not understand is an error, not a guess.

#[derive(Debug, PartialEq, Clone)]
enum Item {
    Blank,
    Comment { col: usize, text: String },
    /// `---`, `...`, `%YAML`: at the first column, and what comes after starts over.
    Marker(String),
    Node(Node),
}

#[derive(Debug, PartialEq, Clone, Default)]
struct Node {
    /// Columns of the `-` marks on the line.
    dashes: Vec<usize>,
    /// Column of what comes after them (none: the line is only dashes).
    col: Option<usize>,
    /// With its colon.
    key: Option<String>,
    value: String,
    comment: Option<String>,
    more: More,
}

/// The lines after the first that belong to the same value.
#[derive(Debug, PartialEq, Clone, Default)]
enum More {
    #[default]
    None,
    /// Block text without its indentation; `indicator`: the number after `|` or `>`.
    Block { lines: Vec<String>, indicator: Option<usize>, ends_with_break: bool },
    /// A plain or quoted scalar over several lines.
    Scalar(Vec<String>),
    /// A flow collection: each line with the brackets open before it.
    Flow(Vec<(usize, String)>),
}

struct Lines<'a> {
    all: Vec<&'a str>,
    at: usize,
    ends_with_break: bool,
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

/// The end of the quoted scalar that starts at `s[0]`, one past the closing quote.
fn quoted_end(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let q = b[0];
    let mut i = 1;
    while i < b.len() {
        match b[i] {
            b'\\' if q == b'"' => i += 2,
            c if c == q => {
                // `''` is a quote inside a single-quoted scalar.
                if q == b'\'' && b.get(i + 1) == Some(&q) {
                    i += 2;
                } else {
                    return Some(i + 1);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// Brackets still open after `s` (`open` before it), and where the collection ends if it does.
/// A comment ends the line.
fn flow_scan(s: &str, mut open: usize, quote: &mut Option<u8>) -> (usize, Option<usize>) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if let Some(q) = *quote {
            match b[i] {
                b'\\' if q == b'"' => i += 1,
                c if c == q => {
                    if q == b'\'' && b.get(i + 1) == Some(&q) {
                        i += 1;
                    } else {
                        *quote = None;
                    }
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        match b[i] {
            // An apostrophe inside a plain word (`it's`) opens nothing.
            c @ (b'"' | b'\'') if i == 0 || matches!(b[i - 1], b' ' | b'[' | b'{' | b',' | b':') => *quote = Some(c),
            b'#' if i == 0 || b[i - 1] == b' ' => return (open, None),
            b'[' | b'{' => open += 1,
            b']' | b'}' => {
                open -= 1;
                if open == 0 {
                    return (0, Some(i + 1));
                }
            }
            _ => {}
        }
        i += 1;
    }
    (open, None)
}

/// `text # comment` into its parts.
fn split_comment(s: &str) -> (&str, Option<&str>) {
    if s.starts_with('#') {
        return ("", Some(s));
    }
    match s.find(" #").or_else(|| s.find("\t#")) {
        Some(i) => (s[..i].trim_end(), Some(&s[i + 1..])),
        None => (s.trim_end(), None),
    }
}

/// The byte after the colon that ends a key, when `s` starts with one.
fn key_end(s: &str) -> Result<Option<usize>, &'static str> {
    let colon = |i: usize| s[i..].starts_with(':') && s[i + 1..].chars().next().is_none_or(|c| c == ' ' || c == '\t');
    if s.starts_with(['"', '\'']) {
        let Some(end) = quoted_end(s) else { return Ok(None) };
        let gap = s[end..].len() - s[end..].trim_start().len();
        return Ok(colon(end + gap).then_some(end + gap + 1));
    }
    if s.starts_with(['[', '{']) {
        let (_, end) = flow_scan(s, 0, &mut None);
        if end.is_some_and(|e| s[e..].trim_start().starts_with(':')) {
            return Err("a collection used as a key");
        }
        return Ok(None);
    }
    let (plain, _) = split_comment(s);
    Ok((0..plain.len()).filter(|&i| plain.as_bytes()[i] == b':').find(|&i| colon(i)).map(|i| i + 1))
}

/// A value without its anchor and tag (`&name !tag`).
fn without_properties(mut s: &str) -> &str {
    while s.starts_with(['&', '!']) {
        s = s.split_once([' ', '\t']).map_or("", |(_, rest)| rest.trim_start());
    }
    s
}

/// The number in a block text header (`|2-`), if `s` is one.
fn block_header(s: &str) -> Option<Option<usize>> {
    let rest = s.strip_prefix(['|', '>'])?;
    rest.chars().all(|c| matches!(c, '+' | '-' | '1'..='9')).then(|| rest.chars().find_map(|c| c.to_digit(10)).map(|d| d as usize))
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        let mut all: Vec<&str> = text.split('\n').collect();
        let ends_with_break = all.last() == Some(&"");
        if ends_with_break {
            all.pop();
        }
        Lines { all, at: 0, ends_with_break }
    }

    fn read(mut self) -> Result<Vec<Item>, String> {
        let mut items = Vec::new();
        while self.at < self.all.len() {
            let number = self.at + 1;
            items.push(self.item().map_err(|e| format!("line {number}: {e}"))?);
        }
        Ok(items)
    }

    fn item(&mut self) -> Result<Item, &'static str> {
        let line = self.all[self.at];
        self.at += 1;
        let body = line.trim_start_matches(' ');
        if body.trim().is_empty() {
            return Ok(Item::Blank);
        }
        let mut col = line.len() - body.len();
        if body.starts_with('\t') {
            return Err("a tab in the indentation");
        }
        if body.starts_with('#') {
            return Ok(Item::Comment { col, text: body.trim_end().into() });
        }
        if body.starts_with("{{") || body.starts_with("{%") {
            return Err("a template, not plain YAML");
        }
        if col == 0 {
            if let Some(rest) = body.strip_prefix("---").or_else(|| body.strip_prefix("...")).filter(|r| r.is_empty() || r.starts_with([' ', '\t'])) {
                if !split_comment(rest.trim_start()).0.is_empty() {
                    return Err("a value on the line of a document marker");
                }
                return Ok(Item::Marker(body.trim_end().into()));
            }
            if body.starts_with('%') {
                return Ok(Item::Marker(body.trim_end().into()));
            }
        }
        let mut node = Node::default();
        let mut rest = body;
        while rest.starts_with("- ") || rest.starts_with("-\t") || rest == "-" {
            node.dashes.push(col);
            let after = rest[1..].trim_start_matches(' ');
            if after.starts_with('\t') {
                return Err("a tab in the indentation");
            }
            col += rest.len() - after.len();
            rest = after;
        }
        if rest.starts_with("? ") || rest == "?" {
            return Err("a complex key ('?')");
        }
        if rest.is_empty() {
            return Ok(Item::Node(node));
        }
        if rest.starts_with('#') {
            node.comment = Some(rest.trim_end().into());
            return Ok(Item::Node(node));
        }
        node.col = Some(col);
        // What the value must be indented deeper than.
        let mut owner = node.dashes.last().copied();
        if let Some(end) = key_end(rest)? {
            node.key = Some(format!("{}:", rest[..end - 1].trim_end()));
            rest = rest[end..].trim_start();
            owner = Some(col);
        }
        self.value(rest, owner, &mut node)?;
        Ok(Item::Node(node))
    }

    /// Whether the line `l` continues a value of something at column `owner`.
    fn deeper(l: &str, owner: Option<usize>) -> bool {
        owner.is_none_or(|o| indent_of(l) > o)
    }

    fn value(&mut self, rest: &str, owner: Option<usize>, node: &mut Node) -> Result<(), &'static str> {
        let bare = without_properties(rest);
        let skipped = rest.len() - bare.len();
        if bare.starts_with(['"', '\'']) {
            if let Some(end) = quoted_end(bare) {
                let (extra, comment) = split_comment(bare[end..].trim_start());
                if !extra.is_empty() {
                    return Err("text after a quoted value");
                }
                node.value = rest[..skipped + end].into();
                node.comment = comment.map(|c| c.trim_end().into());
                return Ok(());
            }
            // The quote closes on a later line. The first line keeps its end as it is: a
            // backslash there may be guarding a space.
            node.value = rest.into();
            let mut whole = bare.to_string();
            let mut lines = Vec::new();
            loop {
                let l = *self.all.get(self.at).ok_or("an unclosed quote")?;
                self.at += 1;
                whole.push('\n');
                whole.push_str(l);
                lines.push(l.trim_start().to_string());
                if let Some(end) = quoted_end(&whole) {
                    if !split_comment(whole[end..].trim_start()).0.is_empty() {
                        return Err("text after a quoted value");
                    }
                    if let Some(last) = lines.last_mut() {
                        last.truncate(last.trim_end().len());
                    }
                    break;
                }
            }
            node.more = More::Scalar(lines);
            return Ok(());
        }
        if bare.starts_with(['[', '{']) {
            let mut quote = None;
            let (mut open, end) = flow_scan(bare, 0, &mut quote);
            if let Some(end) = end {
                let (extra, comment) = split_comment(bare[end..].trim_start());
                if !extra.is_empty() {
                    return Err("text after a collection");
                }
                node.value = rest[..skipped + end].into();
                node.comment = comment.map(|c| c.trim_end().into());
                return Ok(());
            }
            node.value = rest.trim_end().into();
            let mut lines = Vec::new();
            loop {
                if quote.is_some() {
                    return Err("a quote over several lines in a collection");
                }
                let l = self.all.get(self.at).ok_or("an unclosed bracket")?.trim();
                self.at += 1;
                let before = open;
                let (now, end) = flow_scan(l, open, &mut quote);
                open = now;
                lines.push((before, l.to_string()));
                if let Some(end) = end {
                    if !split_comment(l[end..].trim_start()).0.is_empty() {
                        return Err("text after a collection");
                    }
                    break;
                }
            }
            node.more = More::Flow(lines);
            return Ok(());
        }
        let (text, comment) = split_comment(rest);
        node.value = text.into();
        node.comment = comment.map(|c| c.trim_end().into());
        let bare = without_properties(text);
        if let Some(indicator) = block_header(bare) {
            node.more = self.block(owner, indicator);
        } else if !bare.is_empty() && !bare.starts_with('*') && comment.is_none() {
            if bare.starts_with(['@', '`', '%', '|', '>']) {
                return Err("a value that begins with a reserved character");
            }
            let mut lines: Vec<String> = Vec::new();
            loop {
                // Blank lines count only when the scalar goes on after them.
                let blank = self.all[self.at..].iter().take_while(|l| l.trim().is_empty()).count();
                let Some(l) = self.all.get(self.at + blank) else { break };
                let marker = l.starts_with("---") || l.starts_with("...");
                if marker || !Self::deeper(l, owner) || l.trim_start().starts_with('#') {
                    break;
                }
                let (t, c) = split_comment(l.trim_start());
                if key_end(t)?.is_some() {
                    // A key cannot be inside a plain scalar.
                    return Err("a key where a value goes on");
                }
                if c.is_some() {
                    return Err("a comment inside a value of several lines");
                }
                lines.extend(std::iter::repeat_n(String::new(), blank));
                lines.push(t.into());
                self.at += blank + 1;
            }
            if !lines.is_empty() {
                node.more = More::Scalar(lines);
            }
        }
        Ok(())
    }

    fn block(&mut self, owner: Option<usize>, indicator: Option<usize>) -> More {
        let start = self.at;
        while self.all.get(self.at).is_some_and(|l| l.trim_matches(' ').is_empty() || Self::deeper(l, owner)) {
            self.at += 1;
        }
        let body = &self.all[start..self.at];
        let base = match indicator {
            Some(n) => owner.unwrap_or(0) + n,
            None => body.iter().find(|l| !l.trim_matches(' ').is_empty()).map_or(0, |l| indent_of(l)),
        };
        // Spaces past the indentation belong to the text, on blank lines too.
        let lines = body.iter().map(|l| l[base.min(indent_of(l))..].to_string()).collect();
        More::Block { lines, indicator, ends_with_break: self.at < self.all.len() || self.ends_with_break }
    }
}

/// Where the lines go: source columns of the open blocks, and their columns in the output.
struct Levels {
    open: Vec<(usize, usize)>,
    unit: usize,
}

impl Levels {
    fn enter(&mut self, col: usize) -> Result<usize, &'static str> {
        let mut left = false;
        while self.open.last().is_some_and(|t| t.0 > col) {
            self.open.pop();
            left = true;
        }
        match self.open.last() {
            Some(&(c, out)) if c == col => Ok(out),
            Some(_) if left => Err("the indentation matches no block above"),
            None if left => Err("the indentation matches no block above"),
            top => {
                let out = top.map_or(0, |t| t.1 + self.unit);
                self.open.push((col, out));
                Ok(out)
            }
        }
    }
}

fn print(items: &[Item], unit: usize) -> Result<String, String> {
    let mut o = String::new();
    let mut levels = Levels { open: Vec::new(), unit };
    let mut waiting: Vec<&Item> = Vec::new();
    let pad = |o: &mut String, n: usize| o.extend(std::iter::repeat_n(' ', n));
    let flush = |o: &mut String, waiting: &mut Vec<&Item>, open: &[(usize, usize)], next: Option<(usize, usize)>| {
        let mut blank = 0;
        for item in waiting.drain(..) {
            match item {
                Item::Comment { col, text } => {
                    // A comment goes with the line under it, or with the block it lines up with.
                    let to = match next {
                        Some((c, out)) if c == *col => out,
                        _ => open.iter().find(|l| l.0 == *col).map_or(next.map_or(0, |n| n.1), |l| l.1),
                    };
                    pad(o, to);
                    o.push_str(text);
                    o.push('\n');
                    blank = 0;
                }
                _ => {
                    blank += 1;
                    if blank <= 2 && !o.is_empty() {
                        o.push('\n');
                    }
                }
            }
        }
    };
    let mut exact_end = None;
    for (i, item) in items.iter().enumerate() {
        match item {
            Item::Blank | Item::Comment { .. } => waiting.push(item),
            Item::Marker(text) => {
                flush(&mut o, &mut waiting, &levels.open, Some((0, 0)));
                levels.open.clear();
                o.push_str(text);
                o.push('\n');
            }
            Item::Node(n) => {
                let first = n.dashes.first().copied().or(n.col).unwrap_or(0);
                let before = levels.open.clone();
                let mut out = levels.enter(first)?;
                flush(&mut o, &mut waiting, &before, Some((first, out)));
                pad(&mut o, out);
                let mut owner = out;
                for (k, _) in n.dashes.iter().enumerate() {
                    o.push('-');
                    owner = out;
                    if let Some(&col) = n.dashes.get(k + 1).or(n.col.as_ref()) {
                        o.push(' ');
                        out += 2;
                        levels.open.push((col, out));
                    }
                }
                if let Some(key) = &n.key {
                    owner = out;
                    o.push_str(key);
                    if !n.value.is_empty() {
                        o.push(' ');
                    }
                }
                let top = n.key.is_none() && n.dashes.is_empty();
                o.push_str(&n.value);
                if let Some(c) = &n.comment {
                    o.push(' ');
                    o.push_str(c);
                }
                o.push('\n');
                match &n.more {
                    More::None => {}
                    More::Scalar(lines) => {
                        for l in lines {
                            if !l.is_empty() {
                                pad(&mut o, if top { out } else { owner + unit });
                                o.push_str(l);
                            }
                            o.push('\n');
                        }
                    }
                    More::Flow(lines) => {
                        for (open, l) in lines {
                            if !l.is_empty() {
                                let closing = l.bytes().take_while(|b| matches!(b, b']' | b'}')).count();
                                pad(&mut o, owner + unit * open.saturating_sub(closing));
                                o.push_str(l);
                            }
                            o.push('\n');
                        }
                    }
                    More::Block { lines, indicator, ends_with_break } => {
                        let to = indicator.map_or(owner + unit, |n| if top { n } else { owner + n });
                        for l in lines {
                            if !l.is_empty() {
                                pad(&mut o, to);
                                o.push_str(l);
                            }
                            o.push('\n');
                        }
                        if i + 1 == items.len() {
                            exact_end = Some(*ends_with_break);
                        }
                    }
                }
            }
        }
    }
    flush(&mut o, &mut waiting, &levels.open, None);
    match exact_end {
        // Block text at the end: its last line break, and blank lines after it, are data.
        Some(true) => {}
        Some(false) => {
            o.pop();
        }
        None => {
            o.truncate(o.trim_end_matches(['\n', ' ']).len());
            o.push('\n');
        }
    }
    Ok(o)
}

/// The data and the nesting without the columns: equal for two texts that mean the same.
fn meaning(items: &[Item]) -> Vec<(Vec<usize>, Item)> {
    let mut open: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    for item in items {
        match item {
            Item::Blank => {}
            Item::Comment { text, .. } => out.push((Vec::new(), Item::Comment { col: 0, text: text.clone() })),
            Item::Marker(_) => {
                open.clear();
                out.push((Vec::new(), item.clone()));
            }
            Item::Node(n) => {
                let mut depths = Vec::new();
                for col in n.dashes.iter().copied().chain(n.col) {
                    while open.last().is_some_and(|&c| c > col) {
                        open.pop();
                    }
                    if open.last() != Some(&col) {
                        open.push(col);
                    }
                    depths.push(open.len());
                }
                let mut n = n.clone();
                n.dashes = vec![0; n.dashes.len()];
                n.col = n.col.map(|_| 0);
                out.push((depths, Item::Node(n)));
            }
        }
    }
    out
}

pub fn format(text: &str, indent: &str) -> Result<String, String> {
    let bom = text.strip_prefix('\u{feff}');
    let body = bom.unwrap_or(text);
    let unit = if indent.is_empty() || indent.contains('\t') { 2 } else { indent.len() };
    let items = Lines::new(body).read()?;
    let out = print(&items, unit)?;
    let back = Lines::new(&out).read()?;
    if meaning(&items) != meaning(&back) {
        return Err("this YAML cannot be formatted safely".into());
    }
    Ok(if bom.is_some() { format!("\u{feff}{out}") } else { out })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Rng;

    fn f(t: &str) -> String {
        let once = format(t, "  ").unwrap_or_else(|e| panic!("{e}\n{t}"));
        assert_eq!(format(&once, "  ").unwrap(), once, "twice differs:\n{t}");
        once
    }

    #[test]
    fn indentation_and_spaces() {
        let t = "services:\n    web:\n        image:   nginx   # the server\n        ports:\n        -   \"80:80\"\n        -   443\n    db:\n          image: pg\n\n\n\n\nlast:   1\n\n\n";
        let want = "services:\n  web:\n    image: nginx # the server\n    ports:\n    - \"80:80\"\n    - 443\n  db:\n    image: pg\n\n\nlast: 1\n";
        assert_eq!(f(t), want);
    }

    #[test]
    fn lists_of_maps() {
        let t = "steps:\n    -   name: a\n        run: x\n    -   - 1\n        - 2\n    -\n        k: v\n";
        assert_eq!(f(t), "steps:\n  - name: a\n    run: x\n  - - 1\n    - 2\n  -\n    k: v\n");
    }

    #[test]
    fn block_text_is_data() {
        let t = "a:\n    run: |\n          first\n             deeper  \n\n          last\n    next: >-\n      one\nb: |2\n    two extra\nc: |+\n  keep\n\n\n";
        let got = f(t);
        assert_eq!(got, "a:\n  run: |\n    first\n       deeper  \n\n    last\n  next: >-\n    one\nb: |2\n    two extra\nc: |+\n  keep\n\n\n");
        // Without a final line break the text has none: one is not added.
        assert_eq!(f("a: |\n   x"), "a: |\n  x");
    }

    #[test]
    fn scalars_over_lines() {
        let t = "a: one\n      two\n\n      three\nb: \"x\n        y # not a comment \\\n    z\"   # note\nc: {p: 1,\n  q: [1,\n   2]\n   }\n";
        assert_eq!(f(t), "a: one\n  two\n\n  three\nb: \"x\n  y # not a comment \\\n  z\"   # note\nc: {p: 1,\n  q: [1,\n    2]\n}\n");
    }

    #[test]
    fn comments_follow_their_lines() {
        let t = "# head\na:\n    # about b\n    b: 1\n    # end of a\n# about c\nc: 2 #not split#here\n";
        assert_eq!(f(t), "# head\na:\n  # about b\n  b: 1\n  # end of a\n# about c\nc: 2 #not split#here\n");
        assert_eq!(f("url: http://x/#frag:y\nk: a#b\n"), "url: http://x/#frag:y\nk: a#b\n");
    }

    #[test]
    fn documents_anchors_tags_and_scripts() {
        let t = "%YAML 1.2\n---\nbase: &b\n     ключ:  значення 漢字\nuse:\n     <<: *b\n     t: !!str 5\n--- # two\n- x\n...\n";
        assert_eq!(f(t), "%YAML 1.2\n---\nbase: &b\n  ключ: значення 漢字\nuse:\n  <<: *b\n  t: !!str 5\n--- # two\n- x\n...\n");
    }

    #[test]
    fn what_it_does_not_know_is_an_error() {
        for (t, why) in [
            ("a:\n\tb: 1\n", "line 2: a tab"),
            ("a:\n    b: 1\n  c: 2\n", "matches no block"),
            ("{{- if .Values.x }}\na: 1\n", "template"),
            ("? a\n: b\n", "complex key"),
            ("a: \"x\n", "unclosed quote"),
            ("a: [1,\n", "unclosed bracket"),
        ] {
            let e = format(t, "  ").unwrap_err();
            assert!(e.contains(why), "{t:?}: {e}");
        }
        assert_eq!(format("", "  ").unwrap(), "\n");
    }

    /// A random document, printed with random indentation.
    fn random(rng: &mut Rng, depth: usize, col: usize, out: &mut String) {
        let list = rng.below(3) == 0;
        for _ in 0..1 + rng.below(3) {
            if rng.below(5) == 0 {
                out.push_str(["\n", "\n\n\n", "# note: [x\n"][rng.below(3)]);
            }
            out.push_str(&" ".repeat(col));
            if list {
                out.push_str("- ");
            } else {
                out.push_str(["key", "\"a: b\"", "ключ"][rng.below(3)]);
                out.push(':');
            }
            if depth < 4 && rng.below(2) == 0 {
                out.push('\n');
                let to = col + 1 + rng.below(5);
                random(rng, depth + 1, to, out);
            } else {
                out.push_str(&" ".repeat(1 + rng.below(3)));
                out.push_str(["1", "it's", "\"# no\"  # yes", "[a, 'b, c']", "'it''s'", "a:b"][rng.below(6)]);
                if rng.below(4) == 0 {
                    out.truncate(out.rfind('\n').map_or(0, |n| n + 1));
                    out.push_str(&format!("{0}{1} |\n{0}   text\n{0}     more: 1\n\n{0}   # text", " ".repeat(col), if list { "-" } else { "k:" }));
                }
                out.push('\n');
            }
        }
    }

    #[test]
    fn formatting_twice_is_formatting_once() {
        let mut rng = Rng::new(11);
        for _ in 0..3000 {
            let mut t = String::new();
            random(&mut rng, 0, 0, &mut t);
            let once = f(&t);
            let ink = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
            assert_eq!(ink(&once), ink(&t));
        }
    }
}
