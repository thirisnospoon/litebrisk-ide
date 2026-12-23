//! The parts of a text that a program fills in: `{name}`, `{{name}}`, `%s`, `%(name)s`,
//! `%{name}`, `${name}` and the arguments of ICU messages.

/// The placeholders of a text, sorted; one that is there twice is twice in the list.
pub fn placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    collect(text, 0, &mut out);
    out.sort();
    out
}

fn collect(text: &str, depth: usize, out: &mut Vec<String>) {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let rest = &text[i..];
        i += match b[i] {
            b'%' => percent(rest, out),
            b'{' => brace(rest, depth, out),
            // The next character begins after this one's bytes.
            _ => 1,
        };
        while !text.is_char_boundary(i) {
            i += 1;
        }
    }
}

/// A `printf` directive at the start of `s`; returns its length.
fn percent(s: &str, out: &mut Vec<String>) -> usize {
    let b = s.as_bytes();
    if b.get(1) == Some(&b'%') {
        return 2;
    }
    if b.get(1) == Some(&b'{') {
        let Some(end) = s.find('}').filter(|e| *e > 2 && is_name(&s[2..*e])) else { return 1 };
        out.push(s[..=end].to_string());
        return end + 1;
    }
    let mut i = 1;
    let mut named = false;
    if b.get(i) == Some(&b'(') {
        let Some(end) = s.find(')') else { return 1 };
        i = end + 1;
        named = true;
    } else {
        // `%1$s`
        let digits = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && b.get(i + digits) == Some(&b'$') {
            i += digits + 1;
            named = true;
        }
    }
    while b.get(i).is_some_and(|c| matches!(c, b'-' | b'+' | b'#' | b'0'..=b'9' | b'.' | b'*' | b'l' | b'h')) {
        i += 1;
    }
    match b.get(i) {
        // `100 % sure` and `5% discount` are no directives.
        Some(b's' | b'd' | b'i' | b'f' | b'r' | b'u' | b'x' | b'X' | b'e' | b'g' | b'c' | b'@') if named || !b.get(i + 1).is_some_and(u8::is_ascii_alphabetic) => {
            out.push(s[..=i].to_string());
            i + 1
        }
        _ => 1,
    }
}

fn is_name(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | '[' | ']' | '$' | '#'))
}

/// The end of the group that `s` opens with `{`.
fn close(s: &str) -> Option<usize> {
    let mut depth = 0;
    for (i, b) in s.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn brace(s: &str, depth: usize, out: &mut Vec<String>) -> usize {
    if s.starts_with("{{") {
        if let Some(end) = s.find("}}") {
            // `{{ user.name | upper }}`: the filter may differ, the name may not.
            let name = s[2..end].split(['|', ',']).next().unwrap_or("").trim_start_matches('-').trim();
            if is_name(name) {
                out.push(format!("{{{{{name}}}}}"));
                return end + 2;
            }
        }
        return 2;
    }
    let Some(end) = close(s) else { return 1 };
    let inside = &s[1..end];
    if inside.is_empty() {
        out.push("{}".into());
        return end + 1;
    }
    // ICU: `{n, plural, one {…} other {…}}`. The words inside are the language's own.
    if let Some((name, rest)) = inside.split_once(',') {
        if !is_name(name) {
            return 1;
        }
        let kind = rest.split(',').next().unwrap_or("").trim();
        out.push(format!("{{{}}}", name.trim()));
        if matches!(kind, "plural" | "select" | "selectordinal") && depth < 8 {
            let mut nested = Vec::new();
            let mut at = 0;
            while let Some(i) = rest[at..].find('{') {
                let start = at + i;
                let Some(e) = close(&rest[start..]) else { break };
                collect(&rest[start + 1..start + e], depth + 1, &mut nested);
                at = start + e + 1;
            }
            // Each branch has them again: how many branches there are is the language's matter.
            nested.sort();
            nested.dedup();
            out.extend(nested.into_iter().filter(|n| *n != format!("{{{}}}", name.trim())));
        }
        return end + 1;
    }
    // `{0:.2f}`, `{name!r}`.
    let name = inside.split([':', '!']).next().unwrap_or("");
    if is_name(name) {
        out.push(format!("{{{}}}", name.trim()));
        return end + 1;
    }
    1
}

/// The placeholders of `source` that `value` lacks, and the ones it has on top. In gettext
/// files a line break at the end counts too: `msgfmt` refuses a file where they differ.
pub fn mismatch(source: &str, value: &str, line_end: bool) -> Option<(Vec<String>, Vec<String>)> {
    if !line_end && !source.contains(['%', '{']) && !value.contains(['%', '{']) {
        return None;
    }
    let of = |s: &str| {
        let mut p = placeholders(s);
        if line_end && s.ends_with('\n') {
            p.push("\\n".into());
        }
        p
    };
    let (mut lacks, mut extra) = (of(source), Vec::new());
    for p in of(value) {
        match lacks.iter().position(|l| *l == p) {
            Some(i) => {
                lacks.remove(i);
            }
            None => extra.push(p),
        }
    }
    (!lacks.is_empty() || !extra.is_empty()).then_some((lacks, extra))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_kind() {
        for (text, want) in [
            ("Hi {name}, {0:.2f} {} {a.b!r}", vec!["{0}", "{a.b}", "{name}", "{}"]),
            ("{{ user.name | upper }} {{x}}", vec!["{{user.name}}", "{{x}}"]),
            ("%s of %(total)d, %1$s, %.2f, %%s", vec!["%(total)d", "%.2f", "%1$s", "%s"]),
            ("%{count} ${price}", vec!["%{count}", "{price}"]),
            ("100% sure, 5% off, 50%", vec![]),
            ("{n, plural, one {# item of {who}} other {# items of {who}}}", vec!["{n}", "{who}"]),
            ("{d, date, short}", vec!["{d}"]),
            ("a { b } c {not a name!} {", vec!["{b}"]),
            ("日本 {名前} 🎉%s", vec!["%s", "{名前}"]),
            ("", vec![]),
        ] {
            assert_eq!(placeholders(text), want, "{text}");
        }
    }

    #[test]
    fn compares() {
        assert_eq!(mismatch("a %s {b}", "{b} x %s", false), None);
        assert_eq!(mismatch("%s %s", "%s", false), Some((vec!["%s".into()], vec![])));
        assert_eq!(mismatch("a\n", "b", true), Some((vec!["\\n".into()], vec![])));
        assert_eq!(mismatch("a\n", "b", false), None);
        assert_eq!(mismatch("{n, plural, one {#} other {#}}", "{n, plural, one {#} few {#} many {#} other {#}}", false), None);
    }
}
