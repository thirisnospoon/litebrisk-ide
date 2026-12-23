//! JSON Schemas a file names itself: `$schema` in JSON, `# yaml-language-server: $schema=` in
//! YAML, `#:schema` in TOML. One in the project is read from the disk. One on the web is loaded
//! only from a site the user agreed to; that site then sees the request for its file and
//! nothing else. Loaded ones are kept in the settings folder.

use configs::schema::Schema;
use configs::tree::Format;
use http_client::client::{self, Cancel, Prepared, Url};
use i18n::{tr, trf};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

const MAX_SIZE: usize = 4 << 20;
const MAX_REDIRECTS: usize = 5;
/// A kept schema is used this long before it is loaded again.
const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);

/// What a file says about its schema: the address or path as written.
pub fn named(format: Format, text: &str) -> Option<String> {
    let comment = |mark: &str| text.lines().take(20).find_map(|l| Some(l.trim().strip_prefix('#')?.trim_start().strip_prefix(mark)?.trim().to_string()));
    let found = match format {
        Format::Yaml => comment("yaml-language-server:").and_then(|c| Some(c.strip_prefix("$schema=")?.trim().to_string())),
        Format::Toml => comment(":schema"),
        Format::Json => {
            // Near the top, where everybody writes it.
            let head = &text[..text.char_indices().map(|(i, _)| i).take_while(|i| *i < 4096).last().unwrap_or(0)];
            let rest = head.split_once("\"$schema\"")?.1.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
            rest.split_once('"').map(|(v, _)| v.to_string())
        }
    };
    found.filter(|s| !s.is_empty() && !s.contains(char::is_whitespace))
}

pub fn is_remote(name: &str) -> bool {
    name.contains("://")
}

/// The schema of schemas: it describes no file of the project.
pub fn is_meta(name: &str) -> bool {
    name.contains("://json-schema.org/")
}

/// The site of an address, as the question to the user names it. Only https, except on this
/// computer.
pub fn host(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    let local = matches!(u.host.as_str(), "127.0.0.1" | "localhost" | "::1");
    if !(u.tls || local) {
        return None;
    }
    let host = u.host.to_ascii_lowercase();
    Some(if u.port == if u.tls { 443 } else { 80 } { host } else { format!("{host}:{}", u.port) })
}

/// `name` seen from `base`, when it is a plain relative path: a file from somewhere else must
/// not make this computer look at a network share.
pub fn relative(base: &Path, name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    let plain = !name.is_empty() && !name.contains(':') && !name.starts_with(['/', '\\']);
    (plain && p.components().all(|c| !matches!(c, Component::Prefix(_) | Component::RootDir))).then(|| base.join(p))
}

fn cache_file(url: &str) -> PathBuf {
    let h = url.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    platform::dirs::config_dir().join("schemas").join(format!("{h:016x}.json"))
}

fn read(text: &str) -> Result<Schema, String> {
    let json = serde_json::from_str(text).map_err(|e| trf("Not a schema: {error}", &[("error", &e.to_string())]))?;
    Schema::new(json).ok_or_else(|| tr("Not a schema").to_string())
}

/// A schema of the project. Blocks.
pub fn from_disk(path: &Path) -> Result<Schema, String> {
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > MAX_SIZE as u64 {
        return Err(tr("The schema is too big").into());
    }
    read(std::fs::read_to_string(path).map_err(|e| e.to_string())?.trim_start_matches('\u{feff}'))
}

/// The schema at `url`: the kept one, else from its site. `allowed` says which sites may be
/// asked, also after a redirect. Blocks.
pub fn load(url: &str, allowed: &dyn Fn(&str) -> bool) -> Result<Schema, String> {
    let file = cache_file(url);
    let kept = std::fs::read_to_string(&file).ok().and_then(|t| read(&t).ok());
    let old = std::fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|a| a > KEEP);
    match (kept, old) {
        (Some(s), false) => Ok(s),
        (kept, _) => match fetch(url, allowed).and_then(|t| Ok((read(&t)?, t))) {
            Ok((s, text)) => {
                let written = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| platform::fs::write_atomic(&file, text.as_bytes()));
                if let Err(e) = written {
                    eprintln!("schemas: cannot write {}: {e}", file.display());
                }
                Ok(s)
            }
            Err(e) => kept.ok_or(e),
        },
    }
}

fn fetch(url: &str, allowed: &dyn Fn(&str) -> bool) -> Result<String, String> {
    let mut url = url.to_string();
    for _ in 0..MAX_REDIRECTS {
        let site = host(&url).ok_or_else(|| tr("Schemas are loaded over https only").to_string())?;
        if !allowed(&site) {
            return Err(trf("It moved to {host}, which was not agreed to", &[("host", &site)]));
        }
        let r = client::send(&request(&url, None), &Cancel::default())?;
        match (r.status, r.header("location")) {
            (301 | 302 | 303 | 307 | 308, Some(to)) => url = Url::parse(&url)?.join(to),
            (200, _) if r.body.len() > MAX_SIZE => return Err(tr("The schema is too big").into()),
            (200, _) => return String::from_utf8(r.body).map(|t| t.trim_start_matches('\u{feff}').to_string()).map_err(|e| e.to_string()),
            (status, _) => return Err(format!("{site}: {status} {}", r.reason)),
        }
    }
    Err(tr("Too many redirects").into())
}

/// A request of the IDE itself: a GET, or a POST of JSON.
pub fn request(url: &str, json: Option<String>) -> Prepared {
    let mut headers = vec![("Accept".to_string(), "application/json, */*".to_string()), ("User-Agent".into(), "litebrisk".into())];
    if json.is_some() {
        headers.push(("Content-Type".into(), "application/json".into()));
    }
    Prepared {
        method: if json.is_some() { "POST" } else { "GET" }.into(),
        url: url.into(),
        headers,
        body: json.unwrap_or_default().into_bytes(),
        follow_redirects: false,
        timeout: Duration::from_secs(30),
        connect_timeout: client::DEFAULT_CONNECT_TIMEOUT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_files() {
        assert_eq!(named(Format::Json, "{\r\n  \"$schema\" : \"https://x.org/a.json\",\"b\":1}").as_deref(), Some("https://x.org/a.json"));
        assert_eq!(named(Format::Json, "{\"a\": \"$schema\"}"), None);
        assert_eq!(named(Format::Json, ""), None);
        assert_eq!(named(Format::Yaml, "# й\n# yaml-language-server: $schema=./s.json\na: 1").as_deref(), Some("./s.json"));
        assert_eq!(named(Format::Toml, "#:schema https://x.org/t.json\n").as_deref(), Some("https://x.org/t.json"));
    }

    #[test]
    fn sites() {
        assert_eq!(host("https://X.org/a").as_deref(), Some("x.org"));
        assert_eq!(host("https://x.org:8443/a").as_deref(), Some("x.org:8443"));
        assert_eq!(host("http://x.org/a"), None);
        assert_eq!(host("http://127.0.0.1:99/a").as_deref(), Some("127.0.0.1:99"));
        assert_eq!(host("file:///etc/passwd"), None);
        assert_eq!(host("https://user@evil.org/"), Some("evil.org".into()));
    }

    #[test]
    fn only_plain_paths() {
        let b = Path::new("base");
        assert_eq!(relative(b, "./a/б.json"), Some(b.join("./a/б.json")));
        for bad in ["", "/a", "\\\\host\\share", "//host/share", "C:\\x", "c:x", "https://x"] {
            assert_eq!(relative(b, bad), None, "{bad}");
        }
    }

    /// Answers requests on 127.0.0.1 with `answer(path)`; gives its port.
    fn serve(answer: impl Fn(&str) -> String + Send + 'static) -> u16 {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { break };
                let mut buf = [0; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let _ = s.write_all(answer(head.split(' ').nth(1).unwrap_or_default()).as_bytes());
            }
        });
        port
    }

    #[test]
    fn loading_asks_only_agreed_sites() {
        let ok = |b: &str| format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{b}", b.len());
        let other = serve(move |_| ok("{\"title\": \"other\"}"));
        let port = serve(move |p| match p {
            "/a.json" => ok("{\"title\": \"A\"}"),
            "/moved.json" => "HTTP/1.1 302 Found\r\nLocation: /a.json\r\nContent-Length: 0\r\n\r\n".into(),
            "/away.json" => format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{other}/x\r\nContent-Length: 0\r\n\r\n"),
            "/page.json" => ok("<html>"),
            _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".into(),
        });
        let mine = format!("127.0.0.1:{port}");
        let get = |p: &str| fetch(&format!("http://{mine}{p}"), &|h| h == mine);
        assert_eq!(get("/a.json").unwrap(), "{\"title\": \"A\"}");
        assert!(get("/moved.json").is_ok());
        assert!(get("/away.json").unwrap_err().contains(&other.to_string()));
        assert!(get("/none").unwrap_err().contains("404"));
        assert!(read(&get("/page.json").unwrap()).is_err());
        assert!(fetch(&format!("http://{mine}/a.json"), &|_| false).is_err());
    }
}
