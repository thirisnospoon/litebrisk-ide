//! Requests to a GitLab server's REST API. The token goes in a header to its own host over
//! HTTPS, redirects are not followed, and no message holds it.

use http_client::client::{send, Cancel, Prepared, Response};
use i18n::{tr, trf};
use serde_json::Value;
use std::time::Duration;

/// Pages of 100 that are read of one list.
const MAX_PAGES: usize = 20;

/// An access token. It is not shown by `{:?}`.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn new(secret: String) -> Self {
        Self(secret)
    }

    /// A token as the user pastes it: one word that can go into a header.
    pub fn parse(text: &str) -> Result<Self, String> {
        let t = text.trim();
        if t.is_empty() || t.len() > 512 || !t.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(tr("The clipboard has no access token: copy it on GitLab's page first").into());
        }
        Ok(Self(t.to_string()))
    }

    pub(super) fn secret(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(•••)")
    }
}

/// A failed request; `status` is 0 when no answer came.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub status: u16,
    pub text: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<Error> for String {
    fn from(e: Error) -> String {
        e.text
    }
}

impl From<Error> for crate::WriteError {
    fn from(e: Error) -> Self {
        e.text.into()
    }
}

/// The root of the server's site. Always HTTPS, but for a test's server on this machine.
pub fn site(host: &str) -> String {
    let local = cfg!(any(test, feature = "local-server")) && host.starts_with("127.0.0.1:");
    format!("{}://{host}", if local { "http" } else { "https" })
}

/// Percent-encodes one part of a path, slashes too.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct Client {
    host: String,
    token: Token,
}

impl Client {
    pub fn new(host: &str, token: Token) -> Self {
        Self { host: host.to_string(), token }
    }

    fn response(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Response, Error> {
        let mut headers = vec![
            ("PRIVATE-TOKEN".to_string(), self.token.secret().to_string()),
            ("Accept".into(), "application/json".into()),
            ("User-Agent".into(), "Litebrisk-IDE".into()),
        ];
        if body.is_some() {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        let request = Prepared {
            method: method.into(),
            url: format!("{}/api/v4/{path}", site(&self.host)),
            headers,
            body: body.map(|b| b.to_string().into_bytes()).unwrap_or_default(),
            // The token is for this host only.
            follow_redirects: false,
            timeout: Duration::from_secs(60),
            connect_timeout: Duration::from_secs(15),
        };
        let r = send(&request, &Cancel::default())
            .map_err(|e| Error { status: 0, text: self.clean(trf("Cannot reach {host}: {error}", &[("host", &self.host), ("error", &e)])) })?;
        match r.status {
            200..=299 if r.truncated => Err(Error { status: 0, text: tr("GitLab's answer is too large").into() }),
            200..=299 => Ok(r),
            _ => Err(self.failure(&r)),
        }
    }

    fn failure(&self, r: &Response) -> Error {
        let said = serde_json::from_slice::<Value>(&r.body).ok().map(|v| reason(&v)).unwrap_or_default();
        let args = [("host", self.host.as_str()), ("reason", said.as_str())];
        let text = match r.status {
            300..=399 => trf("{host} sends the request elsewhere: the remote's address is not the server's own", &args),
            401 if said.is_empty() || said.contains("Unauthorized") || said.contains("invalid_token") => {
                trf("{host} does not accept the access token (it may have expired): sign in again", &args)
            }
            403 if said.contains("scope") => tr("The access token may not do this: it needs the \"api\" scope").into(),
            403 | 401 => trf("GitLab does not let you do this. {reason}", &args),
            404 => tr("Not found on GitLab: the project or the merge request does not exist, or your token cannot see it").into(),
            429 => tr("GitLab asks to slow down: try again in a minute").into(),
            n if said.is_empty() => trf("GitLab answered with the error {n}", &[("n", &n.to_string())]),
            _ => said.clone(),
        };
        Error { status: r.status, text: self.clean(text.trim().to_string()) }
    }

    /// A server that repeats what it got must not put the token on the screen.
    fn clean(&self, text: String) -> String {
        text.replace(self.token.secret(), "•••")
    }

    fn json(&self, r: &Response) -> Result<Value, Error> {
        if r.body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&r.body)
            .map_err(|_| Error { status: 0, text: trf("{host} does not answer as a GitLab server", &[("host", &self.host)]) })
    }

    pub fn get(&self, path: &str) -> Result<Value, Error> {
        self.send("GET", path, None)
    }

    pub fn send(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, Error> {
        self.json(&self.response(method, path, body)?)
    }

    /// All pages of a list.
    pub fn get_all(&self, path: &str) -> Result<Vec<Value>, Error> {
        let mut out = Vec::new();
        let mut page = "1".to_string();
        let sep = if path.contains('?') { '&' } else { '?' };
        for _ in 0..MAX_PAGES {
            let r = self.response("GET", &format!("{path}{sep}per_page=100&page={page}"), None)?;
            let Value::Array(items) = self.json(&r)? else { return Ok(out) };
            out.extend(items);
            match r.header("x-next-page").map(str::trim).filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
                Some(next) => page = next.to_string(),
                None => break,
            }
        }
        Ok(out)
    }
}

/// What GitLab says about a failure: `message` or `error`, a text, a list, or texts by field.
fn reason(v: &Value) -> String {
    fn flat(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.push(s.clone()),
            Value::Array(a) => a.iter().for_each(|v| flat(v, out)),
            Value::Object(o) => {
                for (field, v) in o {
                    let mut texts = Vec::new();
                    flat(v, &mut texts);
                    out.extend(texts.into_iter().map(|t| if field == "base" { t } else { format!("{field}: {t}") }));
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for key in ["message", "error_description", "error"] {
        if let Some(m) = v.get(key) {
            flat(m, &mut out);
            break;
        }
    }
    out.join(" · ")
}
