//! Hide Secrets (Settings › Editor › General, on by default): API keys, tokens and passwords
//! in the text are drawn blurred. Moving the caret into one reveals it with a short wipe from
//! the caret, and keeps that value shown for ten minutes in this run; nothing is written to
//! disk. Only the look changes: copying, search and editing see the real text.
//!
//! What counts as a secret: tokens with a known shape (OpenAI, Anthropic, GitHub, GitLab,
//! Slack, Stripe, AWS, Google, Hugging Face, npm, PyPI, SendGrid, DigitalOcean, Telegram bot
//! tokens, JWTs), the password in `scheme://user:password@host`, the body of a PEM private
//! key, and the value of an assignment whose name says secret (`API_KEY=…`, `"password":
//! "…"`) when the value looks random, not like a placeholder or a word.
//! Lines are scanned when shown and cached for the current text version.

use super::Editor;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// More cached lines than this and the cache starts over.
const MAX_LINES: usize = 4000;
/// Lines longer than this are not scanned (minified files).
const MAX_LINE: usize = 4000;
/// How long a revealed value stays shown.
pub(super) const KEEP: Duration = Duration::from_secs(10 * 60);
/// How long the reveal wipe takes.
pub(super) const WIPE: Duration = Duration::from_millis(260);

/// Revealed values (by hash) and when; shared by all editors of this run.
static REVEALED: Mutex<Option<HashMap<u64, Instant>>> = Mutex::new(None);

#[derive(Default)]
pub(super) struct Secrets {
    version: u64,
    /// The file has a PEM private key, so long base64 lines are its body.
    pem: bool,
    /// Line → its secrets, as char columns.
    lines: HashMap<usize, Rc<[Range<usize>]>>,
    /// The caret at the last frame, to reveal on a move into a secret only.
    last_caret: Option<(usize, usize)>,
    /// Wipes running: value hash → (start, column in the value it spreads from).
    wipes: HashMap<u64, (Instant, usize)>,
    /// The hidden secret under the mouse: (line, columns, the column pointed at).
    pub(super) hover: Option<(usize, Range<usize>, usize)>,
}

/// How a secret on a line is drawn this frame.
pub(super) struct Shown {
    pub cols: Range<usize>,
    /// Per char of `cols`: 0 blurred … 1 clear.
    pub clear: Vec<f32>,
}

fn hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn revealed_at(h: u64) -> Option<Instant> {
    let mut g = REVEALED.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    map.retain(|_, t| t.elapsed() < KEEP);
    map.get(&h).copied()
}

fn reveal(h: u64) {
    let mut g = REVEALED.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(HashMap::new).insert(h, Instant::now());
}

/// Config, script and plain-text files, where a value may stand unquoted (`NAME=value`,
/// `API Key: value`); in code an unquoted value is an expression.
pub(crate) fn env_like(path: Option<&std::path::Path>) -> bool {
    let Some(p) = path else { return true };
    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.starts_with(".env")
        || name.ends_with(".env")
        || matches!(ext.as_str(), "" | "env" | "ini" | "cfg" | "conf" | "properties" | "sh" | "bash" | "zsh" | "ps1" | "bat" | "cmd" | "txt" | "md" | "yaml" | "yml" | "log")
}

fn tok(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Known token shapes: (prefix, shortest whole token, also '.' inside).
const PREFIXES: &[(&str, usize, bool)] = &[
    ("sk-ant-", 40, false),
    ("sk-proj-", 40, false),
    ("sk-svcacct-", 40, false),
    ("sk-", 32, false),
    ("ghp_", 36, false),
    ("gho_", 36, false),
    ("ghu_", 36, false),
    ("ghs_", 36, false),
    ("ghr_", 36, false),
    ("github_pat_", 40, false),
    ("glpat-", 24, false),
    ("xoxb-", 24, false),
    ("xoxp-", 24, false),
    ("xoxa-", 24, false),
    ("xoxr-", 24, false),
    ("xoxe-", 24, false),
    ("xapp-", 24, false),
    ("sk_live_", 24, false),
    ("rk_live_", 24, false),
    ("sk_test_", 24, false),
    ("rk_test_", 24, false),
    ("whsec_", 24, false),
    ("AIza", 39, false),
    ("hf_", 30, false),
    ("npm_", 36, false),
    ("pypi-", 50, false),
    ("dop_v1_", 60, false),
    ("SG.", 60, true),
    ("eyJ", 36, true),
];

/// The secrets of one line, as char columns.
pub(super) fn scan(line: &str, env: bool, pem: bool) -> Vec<Range<usize>> {
    if line.len() > MAX_LINE {
        return Vec::new();
    }
    scan_part(line, env, pem)
}

/// The secrets of a line or a part of one, however long.
pub(crate) fn scan_part(line: &str, env: bool, pem: bool) -> Vec<Range<usize>> {
    let line = line.trim_end_matches(['\n', '\r']);
    if line.len() < 8 {
        return Vec::new();
    }
    let c: Vec<char> = line.chars().collect();
    let mut out: Vec<Range<usize>> = Vec::new();
    known_tokens(&c, &mut out);
    url_password(&c, &mut out);
    assignment(&c, env, &mut out);
    if env {
        label(&c, &mut out);
    }
    if pem {
        let t = line.trim().trim_matches(|ch| ch == '"' || ch == '\'' || ch == ',');
        let t = t.strip_suffix("\\n").unwrap_or(t);
        if t.len() >= 40 && t.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '=')) {
            let start = line.find(t).map(|b| line[..b].chars().count()).unwrap_or(0);
            out.push(start..start + t.chars().count());
        }
    }
    out.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut merged: Vec<Range<usize>> = Vec::new();
    for r in out {
        match merged.last_mut() {
            Some(m) if r.start <= m.end => m.end = m.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

fn known_tokens(c: &[char], out: &mut Vec<Range<usize>>) {
    let n = c.len();
    let mut i = 0;
    while i < n {
        if (i > 0 && (tok(c[i - 1]) || c[i - 1] == '.')) || !tok(c[i]) {
            i += 1;
            continue;
        }
        let rest: String = c[i..n.min(i + 12)].iter().collect();
        let mut hit = None;
        for &(p, min, dots) in PREFIXES {
            if rest.starts_with(p) {
                let mut e = i;
                while e < n && (tok(c[e]) || (dots && c[e] == '.')) {
                    e += 1;
                }
                let ok = e - i >= min && (!dots || c[i..e].iter().filter(|&&ch| ch == '.').count() >= if p == "eyJ" { 2 } else { 1 });
                if ok && looks_random(&c[i + p.len()..e]) {
                    hit = Some(e);
                }
                break;
            }
        }
        // AWS access key ids: AKIA / ASIA and 16 upper-case letters or digits.
        if hit.is_none() && (rest.starts_with("AKIA") || rest.starts_with("ASIA")) && i + 20 <= n {
            let body = &c[i + 4..i + 20];
            if body.iter().all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit()) && (i + 20 == n || !tok(c[i + 20])) {
                hit = Some(i + 20);
            }
        }
        // Telegram bot tokens: 8–10 digits, ':', 35 more.
        if hit.is_none() && c[i].is_ascii_digit() {
            let mut d = i;
            while d < n && c[d].is_ascii_digit() {
                d += 1;
            }
            if (8..=10).contains(&(d - i)) && d + 1 < n && c[d] == ':' {
                let mut e = d + 1;
                while e < n && tok(c[e]) {
                    e += 1;
                }
                if e - d > 35 {
                    hit = Some(e);
                }
            }
        }
        match hit {
            Some(e) => {
                out.push(i..e);
                i = e;
            }
            None => {
                while i < n && (tok(c[i]) || c[i] == '.') {
                    i += 1;
                }
            }
        }
    }
}

/// `scheme://user:password@host`: the password.
fn url_password(c: &[char], out: &mut Vec<Range<usize>>) {
    let n = c.len();
    let mut i = 0;
    while i + 3 < n {
        if c[i] == ':' && c[i + 1] == '/' && c[i + 2] == '/' {
            let s = i + 3;
            let mut e = s;
            while e < n && !matches!(c[e], '/' | ' ' | '"' | '\'' | '`' | '@' | '?' | '#') {
                e += 1;
            }
            if e < n && c[e] == '@' {
                if let Some(colon) = (s..e).find(|&k| c[k] == ':') {
                    let pw = &c[colon + 1..e];
                    let s: String = pw.iter().collect();
                    if pw.len() >= 3 && !placeholder(&s) {
                        out.push(colon + 1..e);
                    }
                }
            }
            i = e.max(i + 3);
        } else {
            i += 1;
        }
    }
}

/// Names that say the value is a secret.
fn secret_name(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    if ["public", "_url", "_file", "_path", "_name", "_id", "_type", "_header", "_len", "_length", "_expir", "_ttl", "_timeout", "_field"].iter().any(|w| l.contains(w)) {
        return false;
    }
    ["secret", "token", "passw", "pwd", "apikey", "api_key", "api-key", "access_key", "accesskey", "private_key", "privatekey", "credential", "auth_key", "signing_key", "encryption_key", "client_key", "master_key"]
        .iter()
        .any(|w| l.contains(w))
        || (name.len() > 4 && name.chars().all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_') && name.ends_with("_KEY"))
}

/// `NAME = "value"`, `"name": "value"`, `NAME=value` (the last in env-like files or as a
/// shell-style line): the value, when the name says secret and the value looks random.
fn assignment(c: &[char], env: bool, out: &mut Vec<Range<usize>>) {
    let n = c.len();
    let mut i = 0;
    while i < n {
        if !(c[i].is_ascii_alphabetic() || c[i] == '_') || (i > 0 && (tok(c[i - 1]) || c[i - 1] == '.')) {
            i += 1;
            continue;
        }
        let s = i;
        while i < n && (tok(c[i]) || c[i] == '.') {
            i += 1;
        }
        let name: String = c[s..i].iter().collect();
        let mut j = i;
        if j < n && matches!(c[j], '"' | '\'') {
            j += 1;
        }
        while j < n && c[j] == ' ' {
            j += 1;
        }
        if j >= n || !matches!(c[j], '=' | ':') || (c[j] == '=' && j + 1 < n && c[j + 1] == '=') {
            continue;
        }
        let sep = c[j];
        j += 1;
        while j < n && c[j] == ' ' {
            j += 1;
        }
        if !secret_name(&name) || j >= n {
            continue;
        }
        let (vs, ve) = if matches!(c[j], '"' | '\'' | '`') {
            let q = c[j];
            let Some(k) = (j + 1..n).find(|&k| c[k] == q && c[k - 1] != '\\') else { continue };
            (j + 1, k)
        } else {
            // Unquoted: only where a line is `NAME=value` (env files, shell, a line of its own).
            let first = c.iter().position(|ch| !ch.is_whitespace()).unwrap_or(s);
            let line_start = s - first < 64 && matches!(c[first..s].iter().collect::<String>().trim_end(), "" | "export" | "set");
            if !(sep == '=' && (env || line_start) || sep == ':' && env && line_start) {
                continue;
            }
            let mut k = j;
            while k < n && !c[k].is_whitespace() && !(c[k] == '#' && k > j && c[k - 1] == ' ') {
                k += 1;
            }
            (j, k)
        };
        let v: String = c[vs..ve].iter().collect();
        if ve > vs && v.len() >= 8 && !placeholder(&v) && looks_random(&c[vs..ve]) {
            out.push(vs..ve);
        }
        i = ve.max(i);
    }
}

/// A line `Label words: value` or `Label words = value` (notes, YAML): the value, when the
/// label says secret (`API Key`, `Client Secret`, `Password`) and the value is the line's
/// last word and looks random.
fn label(c: &[char], out: &mut Vec<Range<usize>>) {
    let n = c.len();
    let mut s = 0;
    while s < n && c[s].is_whitespace() {
        s += 1;
    }
    let Some(sep) = (s..n.min(s + 48)).find(|&k| matches!(c[k], ':' | '=')) else { return };
    let name: String = c[s..sep].iter().collect();
    let name = name.trim();
    if name.is_empty() || !name.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '_' | '-' | '.')) {
        return;
    }
    let key = name.to_ascii_lowercase().replace([' ', '-', '.'], "_");
    if !(secret_name(&key) || key.ends_with("_key") || key == "key") {
        return;
    }
    let mut vs = sep + 1;
    while vs < n && c[vs].is_whitespace() {
        vs += 1;
    }
    let mut ve = vs;
    while ve < n && !c[ve].is_whitespace() {
        ve += 1;
    }
    if c[ve..].iter().any(|ch| !ch.is_whitespace()) || ve - vs < 8 {
        return;
    }
    let v: String = c[vs..ve].iter().collect();
    if !placeholder(&v) && looks_random(&c[vs..ve]) {
        out.push(vs..ve);
    }
}

/// `line` with its secrets as bullets (one for each character, so columns hold), for text
/// drawn outside the editor. `path` says how to read it, `pem` that its file has a private key.
pub fn masked(line: &str, path: Option<&std::path::Path>, pem: bool) -> String {
    bullets(line, &scan(line, env_like(path), pem))
}

/// A value of a table as it may be drawn: like [`masked`], and all of it when `name`, its
/// column, says that it is a secret.
pub fn masked_value(name: &str, value: &str) -> String {
    let c: Vec<char> = value.trim().chars().collect();
    let key = name.trim().to_ascii_lowercase().replace([' ', '-', '.'], "_");
    let named = (secret_name(&key) || key.ends_with("_key")) && !placeholder(value) && looks_random(&c);
    if named || value.contains("PRIVATE KEY-----") {
        return "•".repeat(c.len());
    }
    bullets(value, &scan(value, true, false))
}

/// Whether a value called `name` must not leave this computer.
pub fn names_secret(name: &str) -> bool {
    let key = name.trim().to_ascii_lowercase().replace([' ', '-', '.'], "_");
    secret_name(&key) || key.ends_with("_key") || ["authorization", "cookie", "sessionid", "session_id", "csrf", "jwt", "bearer"].iter().any(|w| key.contains(w))
}

/// `text` for a file that leaves this computer, and the secrets that were in it: what looks like
/// one, and in a printed dict or object every value whose name says so, however it looks.
pub fn without_secrets(text: &str) -> (String, Vec<String>) {
    let c: Vec<char> = text.chars().collect();
    if text.contains("PRIVATE KEY-----") {
        return ("•••".into(), vec![text.to_string()]);
    }
    let mut hidden = scan_part(text, true, false);
    let word = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '-');
    let mut i = 0;
    while i < c.len() {
        let start = i;
        i += c[i..].iter().take_while(|ch| word(**ch)).count().max(1);
        if !word(c[start]) || !names_secret(&c[start..i].iter().collect::<String>()) {
            continue;
        }
        let quoted = c.get(i).copied().filter(|q| matches!(q, '\'' | '"'));
        let spaces = |at: usize| at + c[at.min(c.len())..].iter().take_while(|ch| **ch == ' ').count();
        let mut at = spaces(i + usize::from(quoted.is_some()));
        if !c.get(at).is_some_and(|ch| matches!(ch, ':' | '=') || quoted.is_some() && *ch == ',') {
            continue;
        }
        at = spaces(at + 1);
        // `b'…'`, `r"…"`.
        at += usize::from(c.get(at).is_some_and(|ch| ch.is_ascii_alphabetic()) && c.get(at + 1).is_some_and(|q| matches!(q, '\'' | '"')));
        let end = match c.get(at).copied() {
            Some(q @ ('\'' | '"')) => {
                at += 1;
                (at..c.len()).find(|&e| c[e] == q && c[e - 1] != '\\').unwrap_or(c.len())
            }
            _ => (at..c.len()).find(|&e| c[e].is_whitespace() || matches!(c[e], ',' | ')' | '}' | ']' | ';')).unwrap_or(c.len()),
        };
        let value: String = c[at.min(end)..end].iter().collect();
        if !value.is_empty() && !matches!(value.as_str(), "None" | "True" | "False" | "str" | "bytes") {
            hidden.push(at..end);
            i = end;
        }
    }
    hidden.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let (mut out, mut at, mut found) = (String::new(), 0, Vec::new());
    for r in hidden {
        if r.end <= at {
            continue;
        }
        let from = r.start.max(at);
        out.extend(&c[at..from]);
        out.push_str("•••");
        found.push(c[from..r.end].iter().collect());
        at = r.end;
    }
    out.extend(&c[at..]);
    (out, found)
}

/// What a line of `code` gave, as it may be drawn beside it: like [`masked`], and every string
/// and random-looking word of it when a name in the code says that it is a secret.
pub fn masked_result(code: &str, value: &str) -> String {
    let named = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| {
        let l = w.to_ascii_lowercase();
        secret_name(w) || l.ends_with("_key") || matches!(l.as_str(), "key" | "getpass")
    });
    let mut out = String::with_capacity(value.len());
    for (n, line) in value.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        if line.contains("PRIVATE KEY-----") {
            out.extend(line.chars().map(|_| '•'));
            continue;
        }
        let mut rest = line;
        while !rest.is_empty() {
            // `scan` skips a line longer than any code; a value on one line can be.
            let end = match rest.char_indices().nth(MAX_LINE / 4) {
                Some((limit, _)) => rest[..limit].rfind(' ').map_or(limit, |i| i + 1),
                None => rest.len(),
            };
            let (part, after) = rest.split_at(end);
            let mut secrets = scan(part, true, false);
            if named {
                // Without the exceptions for text in a file: this is the real value, however it
                // looks.
                let c: Vec<char> = part.chars().collect();
                let mut at = 0;
                for word in c.split(|ch| ch.is_whitespace() || matches!(ch, '\'' | '"' | ',' | '(' | ')' | '[' | ']' | '{' | '}')) {
                    if looks_random(word) {
                        secrets.push(at..at + word.len());
                    }
                    at += word.len() + 1;
                }
            }
            out += &bullets(part, &secrets);
            rest = after;
        }
    }
    out
}

fn bullets(text: &str, secrets: &[Range<usize>]) -> String {
    if secrets.is_empty() {
        return text.to_string();
    }
    text.chars().enumerate().map(|(i, c)| if secrets.iter().any(|r| r.contains(&i)) { '•' } else { c }).collect()
}

/// Template text, examples and the like.
fn placeholder(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    v.contains("${")
        || v.contains("{{")
        || v.contains('{') && v.contains('}')
        || v.starts_with(['<', '$', '%', '*'])
        || v.contains("(")
        || ["your", "example", "changeme", "change_me", "placeholder", "xxxx", "****", "dummy", "sample", "redacted", "none", "null", "secret", "password", "replace"]
            .iter()
            .any(|w| l.contains(w))
        || v.chars().all(|ch| ch == v.chars().next().unwrap_or(' '))
}

/// Random-looking: letters and digits (or mixed case), many distinct chars, no spaces.
fn looks_random(c: &[char]) -> bool {
    if c.len() < 8 || c.iter().any(|ch| ch.is_whitespace()) {
        return false;
    }
    let digits = c.iter().any(|ch| ch.is_ascii_digit());
    let lower = c.iter().any(|ch| ch.is_ascii_lowercase());
    let upper = c.iter().any(|ch| ch.is_ascii_uppercase());
    let other = c.iter().any(|ch| !ch.is_ascii_alphanumeric());
    let mut set: Vec<char> = c.to_vec();
    set.sort_unstable();
    set.dedup();
    let kinds = [digits, lower, upper, other].iter().filter(|&&b| b).count();
    kinds >= 2 && set.len() * 3 >= c.len().min(48) && !(c.iter().all(|ch| ch.is_ascii_lowercase() || *ch == '_' || *ch == '-' || *ch == '.') )
}

impl Editor {
    pub(super) fn secrets_on(&self) -> bool {
        !self.is_field && settings::hide_secrets()
    }

    /// Before a frame: scan the shown lines not cached yet, and reveal a secret the caret
    /// has just moved into.
    pub(super) fn update_secrets(&mut self, height: f32) {
        if !self.secrets_on() {
            return;
        }
        let v = self.buffer.version();
        if self.secrets.version != v || self.secrets.lines.len() > MAX_LINES {
            self.secrets.version = v;
            self.secrets.lines.clear();
            self.secrets.pem = self.buffer.len_chars() < 2_000_000 && self.buffer.text().contains("PRIVATE KEY-----");
        }
        let env = env_like(self.path.as_deref());
        let n = self.buffer.len_lines();
        let first = ((self.scroll_y / super::line_height()).floor() as usize).min(self.display_rows().saturating_sub(1));
        let visible = (height / super::line_height()).ceil() as usize + 1;
        let mut next = self.line_of_row(first);
        let mut k = 0;
        while k < visible && next < n {
            if !self.secrets.lines.contains_key(&next) {
                let found: Rc<[Range<usize>]> = scan(&self.buffer.line(next), env, self.secrets.pem).into();
                self.secrets.lines.insert(next, found);
            }
            next = self.next_shown_line(next);
            k += 1;
        }
        let caret = self.caret_line_col();
        let moved = self.secrets.last_caret.is_some_and(|c| c != caret);
        self.secrets.last_caret = Some(caret);
        if moved {
            let (l, col) = caret;
            // Vim's block on the last character is where the thin caret is after it: `$` goes
            // along the ends of the lines without going into their values.
            let end = col + usize::from(self.vim_caret_pos().is_some());
            if let Some(r) = self.secrets.lines.get(&l).and_then(|rs| rs.iter().find(|r| r.start < col && end < r.end).cloned()) {
                self.reveal_secret(l, r, col);
            }
        }
        self.secrets.wipes.retain(|_, (t, _)| t.elapsed() < WIPE);
    }

    /// Reveal the secret at `cols` of `line`, the wipe spreading from column `from`.
    fn reveal_secret(&mut self, line: usize, cols: Range<usize>, from: usize) {
        let value: String = self.buffer.line(line).chars().skip(cols.start).take(cols.len()).collect();
        let h = hash(&value);
        if revealed_at(h).is_none() {
            reveal(h);
            self.secrets.wipes.insert(h, (Instant::now(), from.clamp(cols.start, cols.end.saturating_sub(1)) - cols.start));
        }
    }

    /// The mouse over the text at `pos` (None: it left): which hidden secret it is on, for the
    /// hand pointer and the hover look. True when that changed.
    pub(super) fn secret_hover(&mut self, pos: Option<usize>) -> bool {
        let found = pos.filter(|_| self.secrets_on()).and_then(|pos| {
            let (l, col) = self.buffer.pos_to_line_col(pos);
            let r = self.secrets.lines.get(&l)?.iter().find(|r| r.start <= col && col < r.end)?.clone();
            let value: String = self.buffer.line(l).chars().skip(r.start).take(r.len()).collect();
            revealed_at(hash(&value)).is_none().then_some((l, r, col))
        });
        let changed = found.as_ref().map(|(l, r, _)| (*l, r.clone())) != self.secrets.hover.as_ref().map(|(l, r, _)| (*l, r.clone()));
        self.secrets.hover = found;
        changed
    }

    /// A click on a hidden secret reveals it from the point clicked (the caret goes there too).
    pub(super) fn reveal_hovered_secret(&mut self) {
        if let Some((l, r, col)) = self.secrets.hover.take() {
            self.reveal_secret(l, r, col);
        }
    }

    /// Whether a reveal wipe is running (the view asks for the next frame).
    pub(super) fn secrets_animating(&self) -> bool {
        !self.secrets.wipes.is_empty()
    }

    /// The secrets of a line to draw blurred, fully or partly (none when off or all revealed).
    pub(super) fn secrets_of(&self, line: usize, text: &str) -> Vec<Shown> {
        if self.is_secret {
            let n = text.trim_end_matches(['\n', '\r']).chars().count();
            return if n == 0 { Vec::new() } else { vec![Shown { cols: 0..n, clear: vec![0.; n] }] };
        }
        if !self.secrets_on() {
            return Vec::new();
        }
        let Some(rs) = self.secrets.lines.get(&line) else { return Vec::new() };
        let mut out = Vec::new();
        for r in rs.iter() {
            let value: String = text.chars().skip(r.start).take(r.len()).collect();
            let h = hash(&value);
            let len = r.len();
            let clear = match (revealed_at(h), self.secrets.wipes.get(&h)) {
                (Some(_), Some(&(t, from))) => {
                    // A wipe from the caret outwards, each char fading over a few neighbours.
                    let p = (t.elapsed().as_secs_f32() / WIPE.as_secs_f32()).min(1.);
                    let p = 1. - (1. - p).powi(3);
                    let reach = from.max(len - from) as f32 + 4.;
                    (0..len).map(|i| ((p * reach - (i as f32 - from as f32).abs()) / 4.).clamp(0., 1.)).collect()
                }
                (Some(_), None) => continue,
                (None, _) => vec![0.; len],
            };
            out.push(Shown { cols: r.clone(), clear });
        }
        out
    }

    /// Smoke: the secrets found on a line (char columns) and whether each is hidden now.
    #[cfg(feature = "smoke")]
    pub fn secrets_for_smoke(&self, line: usize) -> Vec<(Range<usize>, bool)> {
        let text = self.buffer.line(line);
        let shown = self.secrets_of(line, &text);
        self.secrets.lines.get(&line).map_or(Vec::new(), |rs| rs.iter().map(|r| (r.clone(), shown.iter().any(|s| s.cols == *r))).collect())
    }
}

/// `text` from somewhere else (a problem's message, a link) with the secrets in it that are
/// still hidden replaced by dots.
pub fn masked_message(text: &str) -> String {
    let hidden = if settings::hide_secrets() { scan(text, true, false) } else { Vec::new() };
    if hidden.is_empty() {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut out, mut at) = (String::new(), 0);
    for r in hidden {
        let value: String = chars[r.clone()].iter().collect();
        if r.start >= at && revealed_at(hash(&value)).is_none() {
            out.extend(&chars[at..r.start]);
            out.push_str("•••");
            at = r.end;
        }
    }
    out.extend(&chars[at..]);
    out
}

/// The places (in bytes) of a line, or a part of one, that Hide Secrets hides now, for the views
/// that are not this editor. The one with `caret` inside is revealed, as in the editor.
pub fn hidden_secrets(text: &str, path: Option<&std::path::Path>, pem: bool, caret: Option<usize>) -> Vec<Range<usize>> {
    if !settings::hide_secrets() {
        return Vec::new();
    }
    let found = scan_part(text, env_like(path), pem);
    if found.is_empty() {
        return Vec::new();
    }
    let starts: Vec<usize> = text.char_indices().map(|c| c.0).chain([text.len()]).collect();
    let mut out: Vec<Range<usize>> = found.into_iter().map(|r| starts[r.start]..starts[r.end]).collect();
    out.retain(|r| {
        let h = hash(&text[r.clone()]);
        if caret.is_some_and(|c| r.start < c && c < r.end) {
            reveal(h);
        }
        revealed_at(h).is_none()
    });
    out
}

/// Forget every revealed value (smokes).
#[cfg(feature = "smoke")]
pub fn forget_revealed() {
    *REVEALED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
mod tests {
    use super::{masked_message, scan, without_secrets};

    fn hidden(line: &str, env: bool) -> Vec<String> {
        let c: Vec<char> = line.chars().collect();
        scan(line, env, false).into_iter().map(|r| c[r].iter().collect()).collect()
    }

    #[test]
    fn known_tokens() {
        let k = "sk-proj-nfsHyxwA9DOLwLA2cPg55sQstNeBoW6UsEEd4W7oBvU31uMkkE987qg";
        assert_eq!(hidden(k, false), vec![k]);
        assert_eq!(hidden(&format!("key = \"{k}\""), false), vec![k]);
        let gh = "ghp_aB3dE5fG7hI9jK1lM3nO5pQ7rS9tU1vW3xY5";
        assert_eq!(hidden(&format!("token: {gh}"), false), vec![gh]);
        assert_eq!(hidden("aws = AKIAIOSFODNN7EXAMPL3 x", false), vec!["AKIAIOSFODNN7EXAMPL3"]);
        let tg = "123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw1";
        assert_eq!(hidden(&format!("BOT={tg}"), false), vec![tg]);
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        assert_eq!(hidden(jwt, false), vec![jwt]);
    }

    #[test]
    fn nothing_secret_leaves_the_computer() {
        let clean = |t: &str| without_secrets(t).0;
        assert_eq!(without_secrets("{'password': 'hunter', 'user': 'ї'}"), ("{'password': '•••', 'user': 'ї'}".into(), vec!["hunter".to_string()]));
        assert_eq!(clean("User(name='x', token=b'a\\'b', age=5)"), "User(name='x', token=••• age=5)");
        assert_eq!(clean("[('API_KEY', 'abc'), ('b', 1)]"), "[('API_KEY', '•••'), ('b', 1)]");
        assert_eq!(clean("Authorization: Bearer"), "Authorization: •••");
        assert_eq!(clean("postgres://ann:pw12345@host/db"), "postgres://ann:•••@host/db");
        for same in ["", "password=None", "def f(password: str, n):", "the password is wrong", "tokens", "secret"] {
            assert_eq!(clean(same), same);
        }
        // Cut in the middle of a secret, and a long text.
        assert_eq!(clean("{'secret': 'abc"), "{'secret': '•••");
        let long = format!("{}'password': 'q'", "ї ".repeat(20_000));
        assert!(clean(&long).ends_with("'password': '•••'"));
    }

    #[test]
    fn messages_are_masked() {
        let gh = "ghp_zZ9dE5fG7hI9jK1lM3nO5pQ7rS9tU1vW3xY5";
        assert_eq!(masked_message(&format!("Name `{gh}` twice: {gh}")), "Name `•••` twice: •••");
        assert_eq!(masked_message("Undefined name `прайс`"), "Undefined name `прайс`");
        assert_eq!(masked_message(""), "");
    }

    #[test]
    fn results_are_masked() {
        use super::masked_result;
        let bullets = |n: usize| "•".repeat(n);
        assert_eq!(masked_result("api_key = load()", "'a8Fk29dkQ0xx1'"), format!("'{}'", bullets(13)));
        assert_eq!(masked_result("print(settings.API_KEY, n)", "a8Fk29dkQ0xx1 3"), format!("{} 3", bullets(13)));
        assert_eq!(masked_result("cities = load()", "'a8Fk29dkQ0xx1'"), "'a8Fk29dkQ0xx1'", "nothing says that it is one");
        assert_eq!(masked_result("cfg", "{'password': 'hunter2-Zq81', 'city': 'Kyiv'}"), format!("{{'password': '{}', 'city': 'Kyiv'}}", bullets(12)));
        let token = format!("ghp_{}", "aB3dE6gH9jK2mN5pQ8rS1tU4vW7xY0zA1bC2");
        assert_eq!(masked_result("x", &format!("a\n{token}")), format!("a\n{}", bullets(token.len())));
        assert_eq!(masked_result("pem", "-----BEGIN PRIVATE KEY-----"), bullets(27));
        let long = format!("[{}'{token}']", "'жук', ".repeat(2000));
        assert!(!masked_result("x", &long).contains("ghp_"));
        assert_eq!(masked_result("x", &long).chars().count(), long.chars().count());
        assert_eq!(masked_result("password", ""), "");
    }

    #[test]
    fn masked_text() {
        let k = "ghp_aB3dE5fG7hI9jK1lM3nO5pQ7rS9tU1vW3xY5";
        let line = format!("é = \"{k}\" # x");
        let m = super::masked(&line, None, false);
        assert_eq!(m, format!("é = \"{}\" # x", "•".repeat(k.len())));
        assert_eq!(m.chars().count(), line.chars().count());
        assert_eq!(super::masked_value("API Key", "a8Fk29dkQ0xx1"), "•".repeat(13));
        assert_eq!(super::masked_value("city", "a8Fk29dkQ0xx1"), "a8Fk29dkQ0xx1");
        assert_eq!(super::masked_value("password", "<your password>"), "<your password>");
        assert_eq!(super::masked_value("note", &format!("see {k}")), format!("see {}", "•".repeat(k.len())));
    }

    #[test]
    fn ordinary_code_stays() {
        for l in [
            "def task-runner-for-the-project-with-long-name(): pass",
            "x = sk-learn",
            "color: #a1b2c3;",
            "password = request.form['password']",
            "SECRET_KEY = os.environ['SECRET_KEY']",
            "token = get_token(user_id)",
            "DEBUG=True",
            "PORT=8000",
            "API_KEY=your-api-key-here",
            "PASSWORD=${DB_PASSWORD}",
            "primary_key = models.AutoField(primary_key=True)",
            "if password == 'x1y2z3w4v5':",
        ] {
            assert!(hidden(l, true).is_empty(), "{l}: {:?}", hidden(l, true));
        }
    }

    #[test]
    fn assignments() {
        assert_eq!(hidden("DATABASE_PASSWORD=Xk9fT2mQ8vLp", true), vec!["Xk9fT2mQ8vLp"]);
        assert_eq!(hidden("export STRIPE_KEY=a8Fh3kL0qP2zX7wM # live", false), vec!["a8Fh3kL0qP2zX7wM"]);
        assert_eq!(hidden("    \"client_secret\": \"9f8e7D6c5B4a3F2e1D0c\",", false), vec!["9f8e7D6c5B4a3F2e1D0c"]);
        assert_eq!(hidden("SECRET_KEY = 'django-insecure-4k#9x!m2p@q7w'", false), vec!["django-insecure-4k#9x!m2p@q7w"]);
        assert!(hidden("SECRET_KEY = 'django-insecure-4k#9x!m2p@q7w'", false).len() == 1);
    }

    #[test]
    fn labels_in_notes() {
        assert_eq!(hidden("API Key: deec74-0cfb8a2", true), vec!["deec74-0cfb8a2"]);
        assert_eq!(hidden("API Secret: c51dfc-a8f9f0-401c65-74ac1e-dfdc6ad0", true), vec!["c51dfc-a8f9f0-401c65-74ac1e-dfdc6ad0"]);
        assert_eq!(hidden("  client secret = Zq8pL2xV9mT4", true), vec!["Zq8pL2xV9mT4"]);
        assert!(hidden("API Key: deec74-0cfb8a2", false).is_empty(), "not in code files");
        for l in ["Monkey: 12345678abc", "API Key: see the vault", "Password: hunter2", "key: value-with-words", "API Key: ab12cd34 and more"] {
            assert!(hidden(l, true).is_empty(), "{l}: {:?}", hidden(l, true));
        }
    }

    #[test]
    fn url_passwords_and_pem() {
        assert_eq!(hidden("DSN=postgres://app:S3cr3tPw@db:5432/app", true), vec!["S3cr3tPw"]);
        assert!(hidden("see https://user:${PASS}@host/x", false).is_empty());
        let body = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7";
        assert_eq!(scan(body, false, true), vec![0..body.len()]);
        assert!(scan(body, false, false).is_empty());
    }
}
