//! A request for a route of the Endpoints window, appended to `requests.http`.

use crate::openapi::{one_line, url_value, Request};
use serde_json::Value;

/// Path parameters become variables: Django and Flask `<int:pk>` / `<pk>`, FastAPI and
/// Starlette `{item_id}` / `{path:path}`. Returns the path and the variables' names.
pub fn path_params(path: &str) -> (String, Vec<String>) {
    let mut out = String::with_capacity(path.len());
    let mut names = Vec::new();
    let mut rest = path;
    while let Some(i) = rest.find(['<', '{']) {
        out.push_str(&rest[..i]);
        let close = if rest.as_bytes()[i] == b'<' { '>' } else { '}' };
        let Some(j) = rest[i..].find(close) else {
            out.push_str(&rest[i..]);
            rest = "";
            break;
        };
        let inner = &rest[i + 1..i + j];
        // `<int:pk>` names the converter first; `{path:path}` names the parameter first.
        let name = if close == '>' { inner.rsplit(':').next() } else { inner.split(':').next() }.unwrap_or(inner).trim();
        if name.is_empty() {
            out.push_str(&rest[i..i + j + 1]);
        } else {
            out.push_str(&format!("{{{{{name}}}}}"));
            if !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    (out, names)
}

/// Example values for a request, by the names its handler gives them.
#[derive(Clone, Debug, Default)]
pub struct Values {
    pub path: Vec<(String, String)>,
    pub query: Vec<(String, String)>,
    /// Names of query parameters that may be left out.
    pub optional: Vec<String>,
    pub headers: Vec<(String, String)>,
    /// Fields of a form, with whether each is a file.
    pub form: Vec<(String, String, bool)>,
    pub json: Option<Value>,
}

/// The text of a request for `method path` against `base` (`http://127.0.0.1:8000`), to be
/// appended to a file: a `###` line, a variable per parameter with its example or 1, the
/// request line, the headers, and for methods with a body the form or the JSON.
pub fn request_text(method: &str, base: &str, path: &str, values: &Values) -> String {
    let method = if method.is_empty() || method.eq_ignore_ascii_case("ANY") || method.eq_ignore_ascii_case("WS") { "GET" } else { method };
    let method = method.to_ascii_uppercase();
    let (path, names) = path_params(path);
    let path = if path.starts_with('/') { path } else { format!("/{path}") };
    let mut r = Request::default();
    for n in &names {
        let value = values.path.iter().find(|(k, v)| k == n && !v.is_empty()).map_or("1", |(_, v)| v);
        r.var("path", n, &url_value(value));
    }
    for (place, all) in [("query", &values.query), ("header", &values.headers)] {
        for (k, v) in all {
            let var = r.var(place, k, &if place == "query" { url_value(v) } else { one_line(v) });
            let to = if place == "query" { &mut r.query } else { &mut r.headers };
            to.push((one_line(k), format!("{{{{{var}}}}}")));
        }
    }
    r.optional = values.optional.iter().map(|n| one_line(n)).collect();
    if values.form.iter().any(|(.., file)| *file) {
        r.multipart(values.form.iter().map(|(k, v, file)| (k.clone(), Value::from(v.as_str()), *file)));
    } else if !values.form.is_empty() {
        r.urlencoded(values.form.iter().map(|(k, v, _)| (k.clone(), Value::from(v.as_str()))));
    } else if values.json.is_some() || matches!(method.as_str(), "POST" | "PUT" | "PATCH") {
        let text = values.json.as_ref().and_then(|v| serde_json::to_string_pretty(v).ok());
        r.body = Some(("application/json".into(), text.unwrap_or_else(|| "{}".into())));
    }
    r.write(&format!("{method} {path}"), &method, &format!("{}{path}", base.trim_end_matches('/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_of_each_framework() {
        assert_eq!(path_params("/polls/<int:pk>/results/"), ("/polls/{{pk}}/results/".to_string(), vec!["pk".to_string()]));
        assert_eq!(path_params("/items/{item_id}"), ("/items/{{item_id}}".to_string(), vec!["item_id".to_string()]));
        assert_eq!(path_params("/files/{file_path:path}"), ("/files/{{file_path}}".to_string(), vec!["file_path".to_string()]));
        assert_eq!(path_params("/u/<name>/<name>"), ("/u/{{name}}/{{name}}".to_string(), vec!["name".to_string()]));
        assert_eq!(path_params("/broken/<x"), ("/broken/<x".to_string(), vec![]));
    }

    #[test]
    fn request_texts() {
        assert_eq!(request_text("GET", "http://127.0.0.1:8000/", "/items/{id}", &Values::default()), "### GET /items/{{id}}\n@id = 1\nGET http://127.0.0.1:8000/items/{{id}}\n");
        assert_eq!(request_text("post", "http://h", "items", &Values::default()), "### POST /items\nPOST http://h/items\nContent-Type: application/json\n\n{}\n");
        assert!(request_text("", "http://h", "/", &Values::default()).starts_with("### GET /\n"));
        let f = crate::parse(&request_text("GET", "http://h", "/a/{b}", &Values::default()));
        assert_eq!(f.requests.len(), 1);
        assert_eq!(f.vars[0].name, "b");
    }

    #[test]
    fn requests_with_examples() {
        let of = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let v = Values { path: of(&[("id", "a/b"), ("other", "x")]), query: of(&[("q", "a b"), ("id", "3")]), optional: vec!["page".into()], headers: of(&[("X-Key", "k\n1")]), json: Some(serde_json::json!({ "name": "Їжак" })), ..Values::default() };
        assert_eq!(
            request_text("PUT", "http://h", "/i/{id}", &v),
            "### PUT /i/{{id}}\n# Optional parameters: page\n@id = a%2Fb\n@q = a%20b\n@query_id = 3\n@X-Key = k 1\nPUT http://h/i/{{id}}?q={{q}}&id={{query_id}}\nX-Key: {{X-Key}}\nContent-Type: application/json\n\n{\n  \"name\": \"Їжак\"\n}\n"
        );
        let form = |file| Values { form: vec![("a".into(), "1 2".into(), false), ("f".into(), String::new(), file)], ..Values::default() };
        assert!(request_text("POST", "http://h", "/", &form(false)).ends_with("x-www-form-urlencoded\n\na=1%202&f=\n"));
        let text = request_text("POST", "http://h", "/", &form(true));
        assert!(text.contains("multipart/form-data") && text.contains("< ./file.bin"), "{text}");
    }
}
