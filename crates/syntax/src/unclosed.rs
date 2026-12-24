//! Python with a bracket nobody closed yet, for a checker that then understands nothing below
//! it: a bracket is closed where a line begins that is indented no deeper than the bracket's.

/// `text` with those brackets closed, at the end of the code of a line, so that all lines and
/// the columns before stay. None when there is no such bracket.
pub fn with_brackets_closed(text: &str) -> Option<String> {
    let mut open: Vec<(char, usize)> = Vec::new();
    // Where the code of the last line that has some ends, and what goes there.
    let (mut end, mut added) = (0, Vec::<(usize, String)>::new());
    let mut long: Option<&str> = None;
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let code = line.trim_start_matches([' ', '\t']);
        let indent = line.len() - code.len();
        if long.is_none() && !code.trim_end().is_empty() && !code.starts_with(['#', ')', ']', '}']) {
            let mut closers = String::new();
            while open.last().is_some_and(|b| indent <= b.1) {
                closers.extend(open.pop().map(|b| b.0));
            }
            if !closers.is_empty() {
                added.push((end, closers));
            }
        }
        let mut i = 0;
        while let Some(c) = line[i..].chars().next() {
            if let Some(quotes) = long {
                if line[i..].starts_with(quotes) {
                    long = None;
                    i += quotes.len();
                    end = start + i;
                } else {
                    i += c.len_utf8() + if c == '\\' { line[i + 1..].chars().next().map_or(0, char::len_utf8) } else { 0 };
                }
                continue;
            }
            match c {
                '#' => break,
                '(' => open.push((')', indent)),
                '[' => open.push((']', indent)),
                '{' => open.push(('}', indent)),
                ')' | ']' | '}' => {
                    if open.last().is_some_and(|b| b.0 == c) {
                        open.pop();
                    }
                }
                '"' | '\'' => {
                    let quotes = if c == '"' { "\"\"\"" } else { "'''" };
                    if line[i..].starts_with(quotes) {
                        long = Some(quotes);
                        i += quotes.len();
                        continue;
                    }
                    // To its other quote, or the end of the line when that is not typed yet.
                    let mut skip = false;
                    let rest = line[i + 1..].trim_end_matches(['\r', '\n']);
                    let close = rest.char_indices().find(|&(_, k)| {
                        let found = k == c && !skip;
                        skip = k == '\\' && !skip;
                        found
                    });
                    i += 1 + close.map_or(rest.len(), |(at, _)| at + 1);
                    end = start + i;
                    continue;
                }
                _ => {}
            }
            i += c.len_utf8();
            if !c.is_whitespace() {
                end = start + i;
            }
        }
        start += line.len();
    }
    if added.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len() + added.len() * 2);
    let mut from = 0;
    for (at, closers) in added {
        out.push_str(&text[from..at]);
        out.push_str(&closers);
        from = at;
    }
    out.push_str(&text[from..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::with_brackets_closed as closed;

    #[test]
    fn brackets_nobody_closed() {
        for (text, want) in [
            ("items = [1, 2\nname = 'a'\nname.up", "items = [1, 2]\nname = 'a'\nname.up"),
            ("f({\"a\": [1,  # the (first)\n\n# more\nx.", "f({\"a\": [1,]})  # the (first)\n\n# more\nx."),
            ("def f():\n    g(\n        a,\n    b = 1\r\n    h(b.\r\nx = 1", "def f():\n    g(\n        a,)\n    b = 1\r\n    h(b.)\r\nx = 1"),
            ("я = ('ї(', '''\nx (\n'''\nx.", "я = ('ї(', '''\nx (\n''')\nx."),
            ("f('a\\'(', \"open\nx.", "f('a\\'(', \"open)\nx."),
        ] {
            assert_eq!(closed(text).as_deref(), Some(want), "{text:?}");
        }
    }

    #[test]
    fn nothing_to_close() {
        for text in ["", "x = [\n    1,\n]\ny = 1", "x = (1,\n     2)\ny", "x = '('\ny", "f(", "\"\"\"(\nx", ")\n]x\n}", "'\\", "'''\\", "'''\\я"] {
            assert_eq!(closed(text), None, "{text:?}");
        }
    }
}
