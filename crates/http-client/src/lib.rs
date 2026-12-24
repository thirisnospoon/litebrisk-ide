//! HTTP Client for `.http` and `.rest` files: the requests in the file
//! ([`parse`]), `{{variables}}` from the file and its environment files ([`vars`]), sending
//! one ([`client`]), drawing its response ([`body`]) and keeping the last responses
//! ([`history`]). Highlighting of the file is in [`highlight`], curl commands in [`curl`].
//!
//! Next to it: WebSocket sessions ([`ws`]), requests made from an OpenAPI schema ([`openapi`],
//! with [`yaml`]), a mock server ([`mock`]), a receiver of webhooks ([`webhook`]), pages that
//! reload themselves in the browser ([`live_page`]) and a small load check ([`load`]).

pub mod body;
pub mod client;
pub mod curl;
pub mod encode;
pub mod generate;
pub mod highlight;
pub mod history;
pub mod live_page;
pub mod load;
mod local;
pub mod mock;
pub mod openapi;
pub mod parse;
pub mod vars;
pub mod webhook;
pub mod ws;
pub mod yaml;

pub use client::{send, Cancel, Prepared, Response};
pub use parse::{parse, FileVar, HttpFile, Request};
pub use vars::Envs;

use std::path::{Path, PathBuf};

/// `.http` and `.rest` files.
pub fn is_http_path(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("http") || e.eq_ignore_ascii_case("rest"))
}

/// The file at `path` when it is inside `root` (links followed) and not over `max` bytes: its
/// real path and contents. For the files an untrusted file of the project names.
fn read_inside(path: &Path, root: &Path, max: u64) -> Result<(PathBuf, Vec<u8>), String> {
    let name = path.display();
    let real = path.canonicalize().map_err(|e| format!("Cannot read {name}: {e}"))?;
    let root = root.canonicalize().map_err(|e| format!("Cannot read {}: {e}", root.display()))?;
    if !real.starts_with(&root) {
        return Err(format!("{name} is outside the project and is not read"));
    }
    if std::fs::metadata(&real).is_ok_and(|m| m.len() > max) {
        return Err(format!("{name} is over {}", body::size(max as usize)));
    }
    let bytes = std::fs::read(&real).map_err(|e| format!("Cannot read {name}: {e}"))?;
    Ok((real, bytes))
}

/// The bytes of a body: its text with the variables of `scope`, its files read relative to
/// `dir`. The lines of a `multipart` body end with CRLF, and its files end before the next
/// boundary.
fn body_bytes(parts: &[parse::BodyPart], scope: &vars::Scope, dir: &Path, multipart: bool) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        match part {
            parse::BodyPart::Text(t) if multipart => {
                if i > 0 && !t.starts_with('\n') {
                    body.extend_from_slice(b"\r\n");
                }
                body.extend_from_slice(scope.substitute(t)?.replace('\n', "\r\n").as_bytes());
            }
            parse::BodyPart::Text(t) => body.extend_from_slice(scope.substitute(t)?.as_bytes()),
            parse::BodyPart::File(p) => {
                let p = scope.substitute(p)?;
                let path = dir.join(&p);
                body.extend(std::fs::read(&path).map_err(|e| format!("Cannot read {p} for the body: {e}"))?);
            }
        }
    }
    Ok(body)
}

/// `Authorization: Basic user password` as it is sent: the two are encoded. What is encoded
/// already is one word and stays.
fn basic_auth(name: &str, value: String) -> String {
    let words: Vec<&str> = value.split_whitespace().collect();
    match words.as_slice() {
        [basic, user, password] if name.eq_ignore_ascii_case("authorization") && basic.eq_ignore_ascii_case("basic") => {
            format!("Basic {}", encode::base64(format!("{user}:{password}").as_bytes()))
        }
        _ => value,
    }
}

/// Request `ix` of `file` ready to send: variables substituted (file variables above it, then
/// environment `env`), `< file` parts read relative to `dir`, the tags' timeouts applied.
pub fn prepare(file: &HttpFile, ix: usize, envs: &Envs, env: Option<&str>, dir: &Path) -> Result<Prepared, String> {
    let r = file.requests.get(ix).ok_or("No such request")?;
    let scope = vars::Scope { file: &file.vars, before_line: r.line, envs, env };
    let url = scope.substitute(&r.url)?;
    let mut headers = Vec::with_capacity(r.headers.len());
    for (k, v) in &r.headers {
        let k = scope.substitute(k)?;
        let v = basic_auth(&k, scope.substitute(v)?);
        headers.push((k, v));
    }
    let multipart = client::header(&headers, "content-type").is_some_and(|t| t.trim_start().to_ascii_lowercase().starts_with("multipart/"));
    Ok(Prepared {
        method: r.method.clone(),
        url,
        headers,
        body: body_bytes(&r.body, &scope, dir, multipart)?,
        follow_redirects: !r.no_redirect,
        timeout: r.timeout.unwrap_or(client::DEFAULT_TIMEOUT),
        connect_timeout: r.connect_timeout.unwrap_or(client::DEFAULT_CONNECT_TIMEOUT),
    })
}

/// The messages WebSocket request `ix` sends once it is connected.
pub fn prepare_messages(file: &HttpFile, ix: usize, envs: &Envs, env: Option<&str>, dir: &Path) -> Result<Vec<ws::Outgoing>, String> {
    let r = file.requests.get(ix).ok_or("No such request")?;
    let scope = vars::Scope { file: &file.vars, before_line: r.line, envs, env };
    r.messages.iter().map(|m| Ok(ws::Outgoing { wait: m.wait, data: ws::Data::new(body_bytes(&m.body, &scope, dir, false)?) })).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_auth_is_encoded_once() {
        assert_eq!(basic_auth("authorization", "Basic user pass".into()), "Basic dXNlcjpwYXNz");
        assert_eq!(basic_auth("Authorization", "Basic dXNlcjpwYXNz".into()), "Basic dXNlcjpwYXNz");
        assert_eq!(basic_auth("X-Other", "Basic a b".into()), "Basic a b");
    }

    #[test]
    fn prepares_with_variables_and_files() {
        let dir = std::env::temp_dir().join(format!("litebrisk-http-prep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("data.json"), "{\"from\": \"file\"}").unwrap();
        std::fs::write(dir.join(vars::ENV_FILE), r#"{"dev": {"host": "127.0.0.1:9"}}"#).unwrap();
        let f = parse("@id = 7\n### one\n# @timeout 3\nPOST http://{{host}}/items/{{id}}\nX-Id: {{id}}\n\nhead\n< ./data.json\n");
        let envs = Envs::load(&dir);
        let p = prepare(&f, 0, &envs, Some("dev"), &dir).unwrap();
        assert_eq!(p.url, "http://127.0.0.1:9/items/7");
        assert_eq!(p.headers, [("X-Id".to_string(), "7".to_string())]);
        assert_eq!(String::from_utf8(p.body).unwrap(), "head\n{\"from\": \"file\"}");
        assert_eq!(p.timeout, std::time::Duration::from_secs(3));
        assert!(prepare(&f, 0, &envs, None, &dir).unwrap_err().contains("{{host}}"));
        assert!(is_http_path(Path::new("a/requests.HTTP")) && is_http_path(Path::new("x.rest")) && !is_http_path(Path::new("http")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
