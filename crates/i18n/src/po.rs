//! Reading `.po` files. Shared with `build.rs`.

/// The `msgid` → `msgstr` pairs of a `.po` file (contexts and plurals are not used).
pub fn parse(po: &str) -> Vec<(String, String)> {
    #[derive(PartialEq)]
    enum In {
        None,
        Id,
        Str,
    }
    let mut out = Vec::new();
    let (mut id, mut st, mut state) = (String::new(), String::new(), In::None);
    let mut flush = |id: &mut String, st: &mut String| {
        if !id.is_empty() {
            out.push((std::mem::take(id), std::mem::take(st)));
        } else {
            st.clear();
        }
    };
    for line in po.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("msgid ") {
            flush(&mut id, &mut st);
            id = unquote(rest);
            state = In::Id;
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            st = unquote(rest);
            state = In::Str;
        } else if line.starts_with('"') {
            match state {
                In::Id => id.push_str(&unquote(line)),
                In::Str => st.push_str(&unquote(line)),
                In::None => {}
            }
        }
    }
    flush(&mut id, &mut st);
    out
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(s);
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}
