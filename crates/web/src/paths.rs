//! Requests to routes: which route a concrete URL path (`/items/42?q=1`) reaches, and the
//! request at the caret of a `.http` file or of test-client code
//! (`client.get("/items/42")`), for navigation from requests to their handlers.

use crate::{ts, Route};

/// A request: its method when known (`GET`), and the URL path without query or fragment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: Option<String>,
    pub path: String,
}

/// Methods of HTTP client calls that take the URL first: `client.get(url)`.
const CLIENT_METHODS: &[(&str, &str)] = &[
    ("get", "GET"),
    ("post", "POST"),
    ("put", "PUT"),
    ("patch", "PATCH"),
    ("delete", "DELETE"),
    ("head", "HEAD"),
    ("options", "OPTIONS"),
    ("websocket_connect", "WS"),
];

const HTTP_METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE", "CONNECT"];

/// The path of a URL as written in a request: `http://localhost:8000/a?b` → `/a`,
/// `{{host}}/a` → `/a`, `/a#x` → `/a`. None when it has no path to match.
pub fn url_path(url: &str) -> Option<String> {
    let mut u = url.trim();
    if let Some(i) = u.find("://") {
        u = &u[i + 3..];
        u = &u[u.find('/')?..];
    } else if u.starts_with("{{") {
        // `{{base}}/items`: the variable holds the origin.
        u = &u[u.find("}}")? + 2..];
    }
    let u = u.split(['?', '#']).next().unwrap_or("");
    u.starts_with('/').then(|| u.to_string())
}

/// The request at a byte offset of a `.http` / `.rest` file: on its request line
/// (`GET http://localhost:8000/items/1`, or a bare URL, which is a GET).
pub fn http_file_request(src: &str, offset: usize) -> Option<Request> {
    let offset = offset.min(src.len());
    let start = src[..offset].rfind('\n').map_or(0, |i| i + 1);
    let end = src[offset..].find('\n').map_or(src.len(), |i| offset + i);
    let line = src[start..end].trim();
    let mut words = line.split_whitespace();
    let first = words.next()?;
    let (method, url) = if HTTP_METHODS.contains(&first) {
        (first.to_string(), words.next()?)
    } else if first == "WEBSOCKET" {
        ("WS".to_string(), words.next()?)
    } else {
        ("GET".to_string(), first)
    };
    Some(Request { method: Some(method), path: url_path(url)? })
}

/// The request whose URL is the string at a byte offset of Python source:
/// `client.get("/items/1")`, `requests.post(f"{BASE}/items")` (the text after the
/// interpolation), `client.request("PUT", "/items/1")`, `httpx.get(url="/x")`.
pub fn python_request(src: &str, offset: usize) -> Option<Request> {
    python_request_in(&ts::parse(src)?, src, offset)
}

/// [`python_request`] in a tree parsed already.
pub(crate) fn python_request_in(tree: &tree_sitter::Tree, src: &str, offset: usize) -> Option<Request> {
    let mut n = tree.root_node().descendant_for_byte_range(offset, offset)?;
    for _ in 0..3 {
        if n.kind() == "string" {
            break;
        }
        n = n.parent()?;
    }
    if n.kind() != "string" {
        return None;
    }
    let url = string_text(n, src);
    let mut list = n.parent()?;
    if list.kind() == "keyword_argument" {
        let key = list.child_by_field_name("name").map(|k| ts::text(k, src)).unwrap_or("");
        if key != "url" {
            return None;
        }
        list = list.parent()?;
    }
    if list.kind() != "argument_list" {
        return None;
    }
    let call = list.parent().filter(|c| c.kind() == "call")?;
    let name = ts::call_name(call, src)?;
    let (args, _) = ts::args(call);
    let method = if let Some((_, m)) = CLIENT_METHODS.iter().find(|(n, _)| *n == name) {
        if args.first().is_some_and(|a| a.id() != n.id()) {
            return None;
        }
        m.to_string()
    } else if matches!(name, "request" | "stream") {
        // `client.request("GET", url)`.
        if args.get(1).is_some_and(|a| a.id() != n.id()) && args.first().is_some_and(|a| a.id() != n.id()) {
            return None;
        }
        args.first().and_then(|a| ts::string_value(*a, src)).map(|m| m.to_ascii_uppercase()).filter(|m| HTTP_METHODS.contains(&m.as_str()))?
    } else {
        return None;
    };
    Some(Request { method: Some(method), path: url_path(&url)? })
}

/// The text of a string literal; for an f-string, the literal part after the last
/// interpolation when that part starts a path (`f"{base}/items"` → `/items`).
fn string_text(n: tree_sitter::Node, src: &str) -> String {
    if let Some(v) = ts::string_value(n, src) {
        return v;
    }
    let mut c = n.walk();
    let mut out = String::new();
    for ch in n.children(&mut c) {
        match ch.kind() {
            "string_content" | "escape_sequence" => out.push_str(ts::text(ch, src)),
            // A value is unknown: keep it as one segment that matches any.
            "interpolation" if !out.is_empty() => out.push_str("{}"),
            "interpolation" => {}
            _ => {}
        }
    }
    out
}

/// Whether a route's path (FastAPI `{id}` / `{p:path}`, Flask and Django `<int:pk>` /
/// `<path:p>`) matches a concrete path. `{{var}}` and `{}` in the concrete path match any
/// one segment. A missing or extra trailing slash still matches (redirects do the rest).
pub fn route_matches(route: &str, path: &str) -> bool {
    let r: Vec<&str> = route.trim_end_matches('/').split('/').collect();
    let p: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    segments_match(&r, &p)
}

fn segments_match(r: &[&str], p: &[&str]) -> bool {
    let Some((seg, rest)) = r.split_first() else { return p.is_empty() };
    let param = match seg.as_bytes().first() {
        Some(b'{') => Some(seg.trim_start_matches('{').trim_end_matches('}')),
        Some(b'<') => Some(seg.trim_start_matches('<').trim_end_matches('>')),
        _ => None,
    };
    let greedy = param.is_some_and(|i| i.ends_with(":path") || i.starts_with("path:"));
    if greedy {
        // One or more segments, then the rest of the route.
        return (1..=p.len()).any(|n| segments_match(rest, &p[n..]));
    }
    let Some((s, p_rest)) = p.split_first() else { return false };
    let ok = match param {
        Some(inner) => !s.is_empty() && (!inner.starts_with("int:") || is_placeholder(s) || s.chars().all(|c| c.is_ascii_digit())),
        // A parameter inside a segment (`file-{name}.txt`) takes any segment.
        None if seg.contains('{') || seg.contains('<') => !s.is_empty(),
        None => s == seg || is_placeholder(s),
    };
    ok && segments_match(rest, p_rest)
}

fn is_placeholder(s: &str) -> bool {
    (s.starts_with("{{") && s.ends_with("}}")) || s == "{}"
}

/// The routes a request reaches: by method when the request has one (a route without
/// methods, as in Django, takes any), and by path.
pub fn routes_for<'a>(routes: &'a [Route], req: &Request) -> Vec<&'a Route> {
    routes
        .iter()
        .filter(|r| r.path.starts_with('/') || r.path.is_empty())
        .filter(|r| {
            req.method.as_deref().is_none_or(|m| {
                r.methods.is_empty() || r.methods.iter().any(|x| x.eq_ignore_ascii_case(m)) || (m == "HEAD" && r.methods.iter().any(|x| x == "GET"))
            })
        })
        .filter(|r| route_matches(&r.path, &req.path))
        .collect()
}

/// Routes whose path or name contains every word of a query, for Search Everywhere: `/items`
/// finds `/api/items/{item_id}`, `items get` its GET route. Paths are compared without case.
pub fn search<'a>(routes: &'a [Route], query: &str) -> Vec<&'a Route> {
    let words: Vec<String> = query.split_whitespace().map(str::to_ascii_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    // A concrete path (`/items/42`) matches its route too.
    let concrete = words.iter().find(|w| w.starts_with('/'));
    let mut hits: Vec<&Route> = routes
        .iter()
        .filter(|r| {
            let path = r.path.to_ascii_lowercase();
            let name = r.name.as_deref().unwrap_or(&r.handler).to_ascii_lowercase();
            words.iter().all(|w| {
                path.contains(w.as_str())
                    || name.contains(w.as_str())
                    || r.methods.iter().any(|m| m.eq_ignore_ascii_case(w))
                    || (Some(w) == concrete && route_matches(&r.path, w))
            })
        })
        .collect();
    hits.sort_by_key(|r| (r.path.len(), r.path.clone()));
    hits
}
