//! A regular expression's pattern as Python writes it: the text of a string literal, and a
//! literal for a changed pattern that keeps the prefix and the quotes where they can stay.

use crate::editor::convert::python_unescape;
use i18n::tr;
use syntax::regex_call::Part;

fn is_raw(prefix: &str) -> bool {
    prefix.contains(['r', 'R'])
}

/// The pattern the literal's parts make together.
pub fn pattern(parts: &[Part], text: &str) -> Result<String, String> {
    let part = |p: &Part| {
        let inner = text.get(p.inner.clone()).unwrap_or_default();
        if is_raw(&p.prefix) { Ok(inner.to_string()) } else { python_unescape(inner) }
    };
    parts.iter().map(part).collect()
}

/// `pattern` as a literal in the style of `like`: raw when it has backslashes.
pub fn literal(pattern: &str, like: &Part) -> Result<String, String> {
    let bytes = like.prefix.contains(['b', 'B']);
    let mut p = String::with_capacity(pattern.len());
    for c in pattern.chars() {
        match c as u32 {
            // `re` reads the escape too, so it is right in a raw literal as well.
            n @ 0x80..=0xff if bytes => p.push_str(&format!("\\x{n:02x}")),
            0x100.. if bytes => return Err(tr("A bytes pattern can hold only ASCII characters").into()),
            _ => p.push(c),
        }
    }
    let q = like.quote.chars().next().unwrap_or('"');
    let other = if q == '"' { '\'' } else { '"' };
    let quotes = if like.quote.len() == 3 { [like.quote.clone(), triple(other), triple(q)] } else { [q.to_string(), other.to_string(), triple(q)] };
    let printable = !p.contains(|c: char| c.is_control() && !matches!(c, '\n' | '\t'));
    if (is_raw(&like.prefix) || p.contains('\\')) && printable {
        if let Some(q) = quotes.iter().find(|q| fits_raw(&p, q)) {
            let prefix = match () {
                _ if is_raw(&like.prefix) => like.prefix.clone(),
                _ if bytes => format!("r{}", like.prefix),
                _ => "r".into(),
            };
            return Ok(format!("{prefix}{q}{p}{q}"));
        }
    }
    let prefix: String = like.prefix.chars().filter(|c| !matches!(c, 'r' | 'R')).collect();
    let quote = &quotes[0];
    let mut out = format!("{prefix}{quote}");
    for c in p.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' if quote.len() == 3 => out.push('\n'),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c == q => out.extend(['\\', c]),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    Ok(out + quote)
}

fn triple(q: char) -> String {
    q.to_string().repeat(3)
}

/// Whether `p` can stand between `quote`s in a raw literal, where a backslash keeps the quote
/// after it but stays in the text.
fn fits_raw(p: &str, quote: &str) -> bool {
    let q = quote.chars().next().unwrap_or('"');
    if quote.len() == 1 && p.contains('\n') {
        return false;
    }
    let mut chars = p.char_indices();
    let mut last_open = false;
    while let Some((i, c)) = chars.next() {
        last_open = c == q;
        if c == '\\' {
            // A lone one at the end would take the closing quote.
            if chars.next().is_none() {
                return false;
            }
        } else if p[i..].starts_with(quote) {
            return false;
        }
    }
    !last_open
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(prefix: &str, quote: &str) -> Part {
        Part { prefix: prefix.into(), quote: quote.into(), inner: 0..0 }
    }

    /// The literal read back.
    fn read(lit: &str) -> String {
        let start = lit.find(['"', '\'']).unwrap();
        let q = lit[start..].chars().next().unwrap();
        let n = if lit[start..].starts_with(&triple(q)) && lit.len() - start >= 6 { 3 } else { 1 };
        let p = Part { prefix: lit[..start].into(), quote: triple(q)[..n].into(), inner: start + n..lit.len() - n };
        pattern(&[p], lit).unwrap()
    }

    #[test]
    fn quoting() {
        let w = |p: &str, prefix: &str, quote: &str| literal(p, &part(prefix, quote)).unwrap();
        assert_eq!(w(r"\d+", "r", "\""), r#"r"\d+""#);
        assert_eq!(w(r"\d+", "", "'"), r"r'\d+'");
        assert_eq!(w("abc", "", "'"), "'abc'");
        assert_eq!(w(r#"\w"x"#, "r", "\""), r#"r'\w"x'"#);
        assert_eq!(w(r#"\w"'x"#, "r", "\""), r#"r"""\w"'x""""#);
        assert_eq!(w(r"a\\", "r", "'"), r"r'a\\'");
        assert_eq!(w(r"a\", "r", "'"), r"'a\\'");
        assert_eq!(w("a\nb", "r", "'"), "r'''a\nb'''");
        assert_eq!(w("a\nb", "", "'"), r"'a\nb'");
        assert_eq!(w("é\\d", "b", "'"), r"rb'\xe9\d'");
        assert_eq!(w("a'b", "u", "'"), r"u'a\'b'");
        assert!(literal("ї", &part("b", "'")).is_err());
    }

    #[test]
    fn round_trips() {
        for p in ["", "\\", "\\\\", "\"", "'", "\"'", "\\\"", "a\\'b\"", "\"\"\"'''", "x\"", "\n", "a\tb", "\r\\d", "\u{0}", "🐍\\s", "\\\n", "'\\"] {
            for prefix in ["", "r", "R", "u"] {
                for quote in ["\"", "'", "\"\"\"", "'''"] {
                    let lit = literal(p, &part(prefix, quote)).unwrap();
                    assert_eq!(read(&lit), p, "{prefix}{quote} → {lit}");
                    let code = format!("x = {lit}\n");
                    assert!(!syntax::parse_full(syntax::Lang::Python, &code, None).unwrap().root_node().has_error(), "{code}");
                }
            }
        }
    }
}
