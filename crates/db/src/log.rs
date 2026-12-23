//! The statements run on each data source: a file of JSON lines in the settings folder, on this
//! machine only. No passwords: those a statement sets are left out before it is written.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Past this the older half of the file goes.
const MAX_FILE: u64 = 2 * 1024 * 1024;
/// The longest statement kept whole.
const MAX_SQL: usize = 64 * 1024;
const MAX_ERROR: usize = 2000;
/// What stands for something left out.
pub const HIDDEN: &str = "•••";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Seconds since 1970.
    pub at: u64,
    pub sql: String,
    pub ms: u64,
    /// Rows read or changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The end of a very long statement is missing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

impl Entry {
    /// It is the statement that ran, and can run again.
    pub fn whole(&self) -> bool {
        !self.cut && !self.sql.contains(HIDDEN)
    }
}

fn file(dir: &Path, source: &str) -> PathBuf {
    dir.join(format!("{}.jsonl", crate::safe_id(source)))
}

fn folder() -> PathBuf {
    crate::config_dir().join("sql-history")
}

/// One at a time: two statements may end at once.
static WRITING: Mutex<()> = Mutex::new(());

/// Adds a statement. `mask` hides what Hide Secrets hides.
pub fn add(source: &str, entry: Entry, mask: impl Fn(&str) -> String) -> std::io::Result<()> {
    add_in(&folder(), source, entry, mask)
}

fn add_in(dir: &Path, source: &str, mut entry: Entry, mask: impl Fn(&str) -> String) -> std::io::Result<()> {
    let cut = |s: &mut String, max: usize| {
        let long = s.len() > max;
        if long {
            s.truncate(s.floor_char_boundary(max));
        }
        long
    };
    entry.sql = mask(&without_passwords(&entry.sql));
    entry.cut = cut(&mut entry.sql, MAX_SQL);
    if let Some(e) = &mut entry.error {
        *e = mask(&without_passwords(e));
        cut(e, MAX_ERROR);
    }
    let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::create_dir_all(dir)?;
    let path = file(dir, source);
    let line = serde_json::to_string(&entry).map_err(std::io::Error::other)? + "\n";
    std::fs::OpenOptions::new().create(true).append(true).open(&path)?.write_all(line.as_bytes())?;
    if std::fs::metadata(&path)?.len() > MAX_FILE {
        let text = std::fs::read_to_string(&path)?;
        let half = text.floor_char_boundary(text.len() / 2);
        let from = text[half..].find('\n').map_or(text.len(), |i| half + i + 1);
        platform::fs::write_atomic(&path, &text.as_bytes()[from..])?;
    }
    Ok(())
}

/// The statements of a data source, the last one first.
pub fn load(source: &str) -> Vec<Entry> {
    load_in(&folder(), source)
}

fn load_in(dir: &Path, source: &str) -> Vec<Entry> {
    let text = std::fs::read(file(dir, source)).unwrap_or_default();
    // A line that was cut off by a crash is left out.
    String::from_utf8_lossy(&text).lines().rev().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

pub fn clear(source: &str) -> std::io::Result<()> {
    match std::fs::remove_file(file(&folder(), source)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The literals a statement gives as a password (`PASSWORD 'x'`, `IDENTIFIED BY 'x'`, `AUTH x`),
/// replaced.
fn without_passwords(sql: &str) -> String {
    let lower = sql.to_ascii_lowercase();
    let first = lower.split_whitespace().next().unwrap_or_default();
    // Redis: AUTH [user] password; CONFIG SET requirepass x; ACL SETUSER u >x.
    if first == "auth" {
        return format!("AUTH {HIDDEN}");
    }
    if (first == "config" && lower.contains("pass")) || (first == "acl" && lower.contains("setuser")) || lower.trim_start().starts_with("hello") {
        let words: Vec<&str> = sql.split_whitespace().take(3).collect();
        return if sql.split_whitespace().count() > 2 { format!("{} {HIDDEN}", words.join(" ")) } else { sql.to_string() };
    }
    let mut out = String::with_capacity(sql.len());
    let mut at = 0;
    while let Some((i, n)) = ["password", "identified", "pwd", "secret"].iter().filter_map(|w| lower[at..].find(w).map(|i| (at + i, w.len()))).min() {
        let from = i + n;
        // The literal that follows, if only the words that may be between are.
        let rest = &sql[from..];
        let quote = rest.find(['\'', '"']).filter(|&q| {
            let between = rest[..q].to_ascii_lowercase();
            between.len() < 60 && between.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).all(|w| {
                matches!(w, "by" | "with" | "as" | "for" | "to" | "encrypted" | "hash" | "n" | "e" | "mysql_native_password" | "caching_sha2_password" | "sha256_password" | "plaintext_password" | "sha256_hash")
            }) && !between.contains([';', ')'])
        });
        let Some(q) = quote else {
            out.push_str(&sql[at..from]);
            at = from;
            continue;
        };
        let mark = rest.as_bytes()[q];
        let b = rest.as_bytes();
        let mut end = q + 1;
        while end < b.len() && (b[end] != mark || b.get(end + 1) == Some(&mark)) {
            end += if b[end] == mark || b[end] == b'\\' { 2 } else { 1 };
        }
        // `"password" text` is the name of a column: only what is long after its quote ends.
        if mark == b'"' && rest[..q].trim().is_empty() && !rest[..q].contains(char::is_whitespace) {
            out.push_str(&sql[at..from + q + 1]);
            at = from + q + 1;
            continue;
        }
        out.push_str(&sql[at..=from + q]);
        out.push_str(HIDDEN);
        at = (from + end).min(sql.len());
        while !sql.is_char_boundary(at) {
            at += 1;
        }
    }
    out.push_str(&sql[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sql: &str) -> Entry {
        Entry { at: 1, sql: sql.into(), ms: 5, rows: Some(3), ..Default::default() }
    }

    #[test]
    fn keeps_newest_first_within_a_limit() {
        let dir = std::env::temp_dir().join(format!("litebrisk-log-{}", crate::new_id()));
        assert!(load_in(&dir, "a").is_empty());
        add_in(&dir, "a", entry("select 1\nfrom Ж"), str::to_string).unwrap();
        add_in(&dir, "a", Entry { error: Some("no table".into()), rows: None, ..entry("select 'tok'") }, |s| s.replace("tok", HIDDEN)).unwrap();
        let v = load_in(&dir, "a");
        assert_eq!(v.iter().map(|e| e.sql.as_str()).collect::<Vec<_>>(), ["select '•••'", "select 1\nfrom Ж"]);
        assert!(!v[0].whole() && v[1].whole());
        // A half-written line does not hide the others.
        std::fs::OpenOptions::new().append(true).open(file(&dir, "a")).unwrap().write_all(b"{\"at\": 1, \"sq\n").unwrap();
        assert_eq!(load_in(&dir, "a").len(), 2);
        let long = "я".repeat(40_000);
        for _ in 0..40 {
            add_in(&dir, "a", entry(&long), str::to_string).unwrap();
        }
        let v = load_in(&dir, "a");
        assert!(v[0].cut && v.len() < 42 && std::fs::metadata(file(&dir, "a")).unwrap().len() <= MAX_FILE);
        // An id cannot lead out of the folder.
        assert!(file(&dir, "../../x").starts_with(&dir) && !file(&dir, "../../x").to_string_lossy().contains(".."));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn passwords_are_left_out() {
        for (sql, want) in [
            ("alter user a with encrypted password 'p''w'; select 1", "alter user a with encrypted password '•••'; select 1"),
            ("CREATE USER a IDENTIFIED WITH mysql_native_password BY 'Жx' ", "CREATE USER a IDENTIFIED WITH mysql_native_password BY '•••' "),
            ("create login l with password = N'x', check_policy = off", "create login l with password = N'•••', check_policy = off"),
            ("update users set password = 'x' where id = 1", "update users set password = '•••' where id = 1"),
            ("select password from users where name = 'x'", "select password from users where name = 'x'"),
            ("select \"password\" from t where a = 'b'", "select \"password\" from t where a = 'b'"),
            ("AUTH me s3cret", "AUTH •••"),
            ("CONFIG SET requirepass abc", "CONFIG SET requirepass •••"),
            ("alter user a password 'open", "alter user a password '•••"),
        ] {
            assert_eq!(without_passwords(sql), want);
        }
    }
}
