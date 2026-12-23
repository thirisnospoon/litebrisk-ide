//! `.env` and ini-like files. `.env`: `KEY=value` without spaces around `=`. Ini: `key = value`,
//! a blank line before a section. Both: no trailing spaces, single blank lines. Values,
//! quotes and comments stay as written; a value over several lines (quoted in `.env`,
//! indented in ini) is not touched.

fn is_env_key(s: &str) -> bool {
    let s = s.strip_prefix("export ").map_or(s, str::trim_start);
    !s.is_empty() && !s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn finish(mut out: Vec<String>) -> String {
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.push(String::new());
    out.join("\n")
}

fn blank(out: &mut Vec<String>) {
    if out.last().is_some_and(|l| !l.is_empty()) {
        out.push(String::new());
    }
}

/// Whether the quote `q` that opens `s` is still open at its end.
fn open_quote(s: &str, q: char) -> bool {
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' && q == '"' {
            chars.next();
        } else if c == q {
            return false;
        }
    }
    true
}

pub fn env(text: &str) -> Result<String, String> {
    let mut out: Vec<String> = Vec::new();
    let mut lines = text.split('\n').enumerate();
    while let Some((i, l)) = lines.next() {
        let t = l.trim();
        if t.is_empty() {
            blank(&mut out);
            continue;
        }
        if t.starts_with('#') {
            out.push(t.into());
            continue;
        }
        let Some((key, value)) = t.split_once('=') else {
            // `export NAME` and a bare name (docker: taken from the shell) are allowed.
            if is_env_key(t) {
                out.push(t.into());
                continue;
            }
            return Err(format!("line {}: expected KEY=value", i + 1));
        };
        let key = key.trim_end();
        if !is_env_key(key) {
            return Err(format!("line {}: '{key}' is not a variable name", i + 1));
        }
        let value = value.trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'));
        let Some(q) = quote.filter(|q| open_quote(&value[1..], *q)) else {
            out.push(format!("{key}={value}"));
            continue;
        };
        // The value goes on until its quote closes; its lines are data, trailing spaces too.
        let raw = l[l.len() - l.trim_start().len()..].split_once('=').map_or("", |x| x.1).trim_start();
        out.push(format!("{key}={raw}"));
        loop {
            let Some((_, l)) = lines.next() else { return Err(format!("line {}: unclosed quote", i + 1)) };
            if open_quote(l, q) {
                out.push(l.into());
            } else {
                out.push(l.trim_end().into());
                break;
            }
        }
    }
    Ok(finish(out))
}

pub fn ini(text: &str) -> Result<String, String> {
    let mut out: Vec<String> = Vec::new();
    for (i, l) in text.split('\n').enumerate() {
        let t = l.trim_end();
        if t.is_empty() {
            blank(&mut out);
        } else if t.starts_with([' ', '\t', '#', ';']) {
            // An indented line goes on with the value above (or is a key in git's style).
            out.push(t.into());
        } else if t.starts_with('[') {
            if !t.contains(']') {
                return Err(format!("line {}: ']' is missing", i + 1));
            }
            // The section's own comments stay right above it.
            let comments = out.iter().rev().take_while(|l| l.starts_with(['#', ';'])).count();
            let at = out.len() - comments;
            if at > 0 && !out[at - 1].is_empty() {
                out.insert(at, String::new());
            }
            out.push(t.into());
        } else {
            match (t.find('='), t.find(':')) {
                (Some(e), c) if c.is_none_or(|c| c > e) && e > 0 => {
                    let (k, v) = (t[..e].trim_end(), t[e + 1..].trim_start());
                    // `+=` and the like belong to the key's side.
                    if k.ends_with(['+', '!', '?', '<', '>']) || v.starts_with('=') {
                        out.push(t.into());
                    } else if v.is_empty() {
                        out.push(format!("{k} ="));
                    } else {
                        out.push(format!("{k} = {v}"));
                    }
                }
                _ => out.push(t.into()),
            }
        }
    }
    Ok(finish(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn twice(f: fn(&str) -> Result<String, String>, t: &str) -> String {
        let once = f(t).unwrap();
        assert_eq!(f(&once).unwrap(), once, "{t:?}");
        once
    }

    #[test]
    fn env_files() {
        let t = "\n# db  \nDB_URL = postgres://u:p=1@h/x   \n\n\n\nexport  KEY=\"a  b\" # c\nEMPTY=\nPEM=\"--- \n  x  \n\n\n--- \"\n  Ім_я='ї'\nBARE\n";
        let want = "# db\nDB_URL=postgres://u:p=1@h/x\n\nexport  KEY=\"a  b\" # c\nEMPTY=\nPEM=\"--- \n  x  \n\n\n--- \"\nІм_я='ї'\nBARE\n";
        assert_eq!(twice(env, t), want);
        assert!(env("a b c").unwrap_err().contains("line 1"));
        assert!(env("A=1\nB=\"x\n").unwrap_err().contains("line 2: unclosed"));
    }

    #[test]
    fn ini_files() {
        let t = "[a]\nk=v\nlist=\n    one\n    two  \nurl : http://x?a=b\n; about b\n[b]\nx  =  1 ; c\n\n\ny=\n[c\u{457}]\n";
        let want = "[a]\nk = v\nlist =\n    one\n    two\nurl : http://x?a=b\n\n; about b\n[b]\nx = 1 ; c\n\ny =\n\n[c\u{457}]\n";
        assert_eq!(twice(ini, t), want);
        assert!(ini("[x\n").is_err());
        assert_eq!(twice(ini, "a==b\nc+=d\n=x\n"), "a==b\nc+=d\n=x\n");
    }
}
