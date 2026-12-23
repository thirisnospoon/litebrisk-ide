//! Data source storage: `.litebrisk-ide/dataSources.json` in the project (shareable, no passwords).
//! On first open, data sources from PyCharm's `.idea/dataSources.xml` are imported.

use crate::{DataSource, Driver, Place};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;

pub const CONFIG_FILE: &str = ".litebrisk-ide/dataSources.json";

/// The data sources of the file as written, one by one: an entry this version cannot read (a
/// driver of a later one) does not take the others with it.
fn entries(text: &str) -> Option<Vec<Value>> {
    let mut v: Value = serde_json::from_str(text).ok()?;
    match v.get_mut("dataSources").map(Value::take) {
        None => v.is_object().then(Vec::new),
        Some(Value::Array(a)) => Some(a),
        Some(_) => None,
    }
}

fn read(entry: &Value) -> Option<DataSource> {
    DataSource::deserialize(entry).ok()
}

/// Litebrisk IDE's settings folder (kept here for the callers that reach it through `db`).
pub use platform::dirs::config_dir;

/// Load data sources. Returns `(sources, imported_from_pycharm)`.
pub fn load(root: &Path) -> (Vec<DataSource>, bool) {
    let path = root.join(CONFIG_FILE);
    if let Ok(s) = std::fs::read_to_string(&path) {
        match entries(&s) {
            Some(e) => return (with_safe_ids(e.iter().filter_map(read).collect()), false),
            // Broken by a hand edit: keep it before the next save replaces the data sources.
            None => {
                let _ = std::fs::copy(&path, path.with_extension("json.bak"));
            }
        }
    }
    let imported = with_safe_ids(import_idea(root));
    let any = !imported.is_empty();
    (imported, any)
}

/// Ids name folders in the settings folder: one that could leave it (`..\..\x`) is
/// replaced by a stable safe one ([`crate::safe_id`]).
fn with_safe_ids(mut sources: Vec<DataSource>) -> Vec<DataSource> {
    for ds in &mut sources {
        ds.id = crate::safe_id(&ds.id);
    }
    sources
}

pub fn save(root: &Path, sources: &[DataSource]) -> std::io::Result<()> {
    let path = root.join(CONFIG_FILE);
    if let Some(d) = path.parent() {
        platform::fs::create_hidden_dir(d)?;
    }
    let mut all = sources.iter().map(serde_json::to_value).collect::<Result<Vec<_>, _>>().map_err(std::io::Error::other)?;
    // What is not understood here is somebody's data source still.
    all.extend(std::fs::read_to_string(&path).ok().and_then(|s| entries(&s)).unwrap_or_default().into_iter().filter(|e| read(e).is_none()));
    let json = serde_json::to_string_pretty(&json!({ "dataSources": all })).map_err(std::io::Error::other)?;
    platform::fs::write_atomic(&path, (json + "\n").as_bytes())
}

/// Values of `<tag>…</tag>` inside an XML fragment (no XML dependency for two small files).
fn tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let s = xml.find(&open)? + open.len();
    let e = xml[s..].find(&format!("</{name}>"))? + s;
    Some(unescape(&xml[s..e]))
}

fn attr(open_tag: &str, name: &str) -> Option<String> {
    let key = format!(" {name}=\"");
    let s = open_tag.find(&key)? + key.len();
    let e = open_tag[s..].find('"')? + s;
    Some(unescape(&open_tag[s..e]))
}

fn unescape(s: &str) -> String {
    s.replace("&quot;", "\"").replace("&apos;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// `(uuid, name, inner xml)` for each `<data-source>` element.
fn data_sources(xml: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<data-source ") {
        let after = &rest[i..];
        let Some(gt) = after.find('>') else { break };
        let open = &after[..gt];
        let (inner, next) = if open.ends_with('/') {
            // `<data-source …/>`: nothing inside; the next element starts right after it (its
            // `</data-source>` is not this one's).
            ("", gt + 1)
        } else {
            const CLOSE: &str = "</data-source>";
            let end = after.find(CLOSE).unwrap_or(after.len());
            (&after[gt + 1..end.max(gt + 1)], (end + CLOSE.len()).min(after.len()))
        };
        out.push((attr(open, "uuid").unwrap_or_default(), attr(open, "name").unwrap_or_default(), inner.to_string()));
        rest = &after[next..];
    }
    out
}

#[cfg(test)]
#[test]
fn self_closing_data_source_does_not_hide_the_next() {
    let xml = r#"<component><data-source source="LOCAL" name="empty" uuid="1"/>
<data-source source="LOCAL" name="pg" uuid="2"><jdbc-url>jdbc:postgresql://h/db</jdbc-url></data-source>
<data-source name="third" uuid="3"><jdbc-url>x</jdbc-url></data-source></component>"#;
    let v = data_sources(xml);
    assert_eq!(v.iter().map(|(id, n, _)| (id.as_str(), n.as_str())).collect::<Vec<_>>(), [("1", "empty"), ("2", "pg"), ("3", "third")]);
    assert_eq!(v[0].2, "");
    assert_eq!(tag(&v[1].2, "jdbc-url").as_deref(), Some("jdbc:postgresql://h/db"));
}

#[cfg(test)]
#[test]
fn entries_of_a_later_version_stay() {
    let root = std::env::temp_dir().join(format!("litebrisk-dsfile-{}", std::process::id()));
    std::fs::create_dir_all(root.join(".litebrisk-ide")).unwrap();
    let file = root.join(CONFIG_FILE);
    let text = r#"{"dataSources": [{"id": "a1", "name": "old", "driver": "postgres", "host": "h"}, {"id": "b2", "driver": "cassandra", "hosts": [1]}, {"id": "c3", "name": "lite", "driver": "sqlite", "file": "x.db"}]}"#;
    std::fs::write(&file, text).unwrap();
    let (mut v, imported) = load(&root);
    assert_eq!((v.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), imported), (vec!["a1", "c3"], false));
    v.remove(0);
    save(&root, &v).unwrap();
    save(&root, &v).unwrap();
    let after: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let ids: Vec<_> = after["dataSources"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["c3", "b2"]);
    assert_eq!(after["dataSources"][1]["hosts"][0], 1);
    // The new fields are written only where they are used.
    assert!(after["dataSources"][0].get("connection").is_none() && after["dataSources"][0].get("windowsSignIn").is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(test)]
#[test]
fn imports_every_product_by_its_url() {
    let root = std::env::temp_dir().join(format!("litebrisk-idea-{}", std::process::id()));
    std::fs::create_dir_all(root.join(".idea")).unwrap();
    let one = |id: &str, url: &str| format!("<data-source name=\"{id}\" uuid=\"{id}\"><jdbc-url>{url}</jdbc-url></data-source>");
    let xml = [
        one("ch", "jdbc:clickhouse://h:8443/logs?ssl=true"),
        one("ms", "jdbc:sqlserver://srv:1444;databaseName=shop;integratedSecurity=true"),
        one("dk", "jdbc:duckdb:$PROJECT_DIR$/a.duckdb"),
        one("re", "jdbc:redis://h:6380/2"),
        one("mo", "mongodb://h1:27018,h2:27018/shop?authSource=users"),
        one("srv", "mongodb+srv://h/shop"),
        one("or", "jdbc:oracle:thin:@h:1521:x"),
    ];
    std::fs::write(root.join(".idea/dataSources.xml"), format!("<c>{}</c>", xml.concat())).unwrap();
    let v = import_idea(&root);
    let of = |id: &str| v.iter().find(|d| d.id == id).unwrap();
    assert_eq!(v.len(), 5);
    assert_eq!((of("ch").driver, of("ch").port, of("ch").database.as_str(), of("ch").ssl), (Driver::Clickhouse, 8443, "logs", crate::Ssl::VerifyFull));
    assert_eq!((of("ms").driver, of("ms").port, of("ms").database.as_str(), of("ms").windows_sign_in), (Driver::SqlServer, 1444, "shop", true));
    assert_eq!((of("dk").driver, of("dk").file.as_str()), (Driver::DuckDb, "a.duckdb"));
    assert_eq!((of("re").driver, of("re").port, of("re").database.as_str()), (Driver::Redis, 6380, "2"));
    assert_eq!((of("mo").driver, of("mo").host.as_str(), of("mo").auth_database.as_str()), (Driver::MongoDb, "h1", "users"));
    let _ = std::fs::remove_dir_all(&root);
}

/// Import PyCharm/DataGrip data sources: `.idea/dataSources.xml` (URL, driver) and
/// `.idea/dataSources.local.xml` (user name). Passwords live in the JetBrains keychain and
/// are asked for on first connect.
pub fn import_idea(root: &Path) -> Vec<DataSource> {
    let Ok(xml) = std::fs::read_to_string(root.join(".idea/dataSources.xml")) else { return Vec::new() };
    let local = std::fs::read_to_string(root.join(".idea/dataSources.local.xml")).unwrap_or_default();
    let users: Vec<(String, String)> = data_sources(&local).into_iter().filter_map(|(id, _, inner)| tag(&inner, "user-name").map(|u| (id, u))).collect();
    let mut out = Vec::new();
    for (uuid, name, inner) in data_sources(&xml) {
        let Some(url) = tag(&inner, "jdbc-url") else { continue };
        // The URL says which driver it is; one of another product is left out.
        let mut ds = DataSource::new(Driver::Postgres);
        if ds.apply_url(&url).is_none() {
            continue;
        }
        if !uuid.is_empty() {
            ds.id = uuid.clone();
        }
        ds.name = name;
        if let Some((_, u)) = users.iter().find(|(id, _)| *id == uuid) {
            ds.user = u.clone();
        }
        if ds.driver.spec().place == Place::File {
            ds.file = ds.file.replace("$PROJECT_DIR$", "").trim_start_matches(['/', '\\']).to_string();
        }
        out.push(ds);
    }
    out
}
