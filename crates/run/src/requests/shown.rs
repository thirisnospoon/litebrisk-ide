//! A request as it is shown: without the secrets in its headers, address, body and refused
//! values.

use super::{Key, Problem, Seen};
use http_client::client::is_credential;
use http_client::history::{masked_headers, masked_url, MASK};
use serde_json::Value;

pub enum Body {
    None,
    Text(String),
    /// What it is cannot be told, so neither whether it has secrets: its type and size.
    Hidden(String, usize),
}

/// The name of a field whose value is not shown.
fn is_secret(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let exact = ["pin", "otp", "ssn", "iban"].contains(&n.as_str());
    let within = ["passphrase", "cvv", "cvc", "card_number", "cardnumber"].iter().any(|w| n.contains(w));
    // Of the words that make a header a secret, two are common in ordinary data.
    let usual = !n.contains("authori") && !is_credential(&n.replace("author", "").replace("keyword", ""));
    exact || within || (is_credential(&n) && !usual)
}

pub fn headers(s: &Seen) -> Vec<(String, String)> {
    masked_headers(&s.headers)
}

pub fn path(s: &Seen) -> String {
    masked_url(&s.path)
}

fn mask(v: &mut Value) {
    match v {
        Value::Object(o) => {
            for (k, v) in o {
                if is_secret(k) && !v.is_null() {
                    *v = MASK.into();
                } else {
                    mask(v);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(mask),
        _ => {}
    }
}

pub fn body(s: &Seen) -> Body {
    if s.body.is_empty() {
        return Body::None;
    }
    let kind = s.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map_or("", |(_, v)| v);
    let kind = kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    let text = if kind == "application/x-www-form-urlencoded" {
        std::str::from_utf8(&s.body).ok().filter(|_| s.whole).map(form)
    } else {
        serde_json::from_slice::<Value>(&s.body).ok().and_then(|mut v| {
            mask(&mut v);
            serde_json::to_string_pretty(&v).ok()
        })
    };
    text.map_or(Body::Hidden(kind, s.body.len()), Body::Text)
}

fn form(text: &str) -> String {
    let line = |pair: &str| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (k, v) = (decoded(k), decoded(v));
        if is_secret(&k) && !v.is_empty() {
            format!("{k} = {MASK}")
        } else {
            format!("{k} = {v}")
        }
    };
    text.split('&').filter(|p| !p.is_empty()).map(line).collect::<Vec<_>>().join("\n")
}

fn decoded(s: &str) -> String {
    let b = s.as_bytes();
    let digit = |i: usize| b.get(i).and_then(|c| char::from(*c).to_digit(16)).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], digit(i + 1), digit(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push(high << 4 | low);
                i += 2;
            }
            (b'+', ..) => out.push(b' '),
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn of_secret(p: &Problem) -> bool {
    p.field.iter().any(|k| matches!(k, Key::Name(n) if is_secret(n))) || (matches!(p.part.as_str(), "header" | "cookie"))
}

/// The value that was refused.
pub fn got(p: &Problem) -> Option<String> {
    let got = p.got.as_deref()?;
    // A whole object: one of its fields may be a secret.
    let secret = of_secret(p) || (got.starts_with(['{', '[', '(']) && is_credential(got));
    Some(if secret { MASK.into() } else { got.into() })
}

/// The framework's own message, which may repeat the value.
pub fn message(p: &Problem) -> String {
    let Some(got) = p.got.as_deref().filter(|_| of_secret(p)) else { return p.message.clone() };
    let bare = got.trim_matches(['\'', '"']);
    if bare.is_empty() {
        p.message.clone()
    } else {
        p.message.replace(bare, MASK)
    }
}
