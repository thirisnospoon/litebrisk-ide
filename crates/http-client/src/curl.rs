//! curl commands and `.http` requests, both ways: a pasted `curl …` becomes the text of a
//! request ([`convert`]), and a request becomes a command to copy ([`command`]). Nothing is run
//! or sent.
//!
//! A command is read as bash reads it (`'…'`, `"…"`, `$'…'`, `\` at a line's end), or as
//! Windows cmd does when it uses `^` the way browsers copy it. Shell variables become
//! `{{variables}}`. An option that changes the request and has no place in the format is named
//! in a comment above it (its value is not: it may be a password).

use crate::encode;
use crate::parse::{BodyPart, HttpFile, METHODS};
use crate::vars::{Envs, Scope};
use std::path::Path;

/// What an option means for the request.
#[derive(Clone, Copy, PartialEq)]
enum Opt {
    Method,
    Header,
    /// Data where `@name` is a file.
    Data,
    DataRaw,
    DataUrlencode,
    Json,
    Form,
    FormString,
    User,
    Bearer,
    /// An option that is a header of its own.
    AsHeader(&'static str),
    Range,
    Cookie,
    Get,
    Head,
    Url,
    UrlQuery,
    MaxTime,
    ConnectTimeout,
    Upload,
    Compressed,
    Next,
    /// Output, retries, protocol versions: the request is the same without it.
    Ignored,
    /// Changes the request in a way the format cannot say.
    Unsupported,
}

/// Long name, short name (or a space), whether a value follows, meaning.
type Row = (&'static str, char, bool, Opt);

const OPTIONS: &[Row] = &[
    ("request", 'X', true, Opt::Method),
    ("header", 'H', true, Opt::Header),
    ("data", 'd', true, Opt::Data),
    ("data-ascii", ' ', true, Opt::Data),
    ("data-binary", ' ', true, Opt::Data),
    ("data-raw", ' ', true, Opt::DataRaw),
    ("data-urlencode", ' ', true, Opt::DataUrlencode),
    ("json", ' ', true, Opt::Json),
    ("form", 'F', true, Opt::Form),
    ("form-string", ' ', true, Opt::FormString),
    ("user", 'u', true, Opt::User),
    ("oauth2-bearer", ' ', true, Opt::Bearer),
    ("user-agent", 'A', true, Opt::AsHeader("User-Agent")),
    ("referer", 'e', true, Opt::AsHeader("Referer")),
    ("range", 'r', true, Opt::Range),
    ("cookie", 'b', true, Opt::Cookie),
    ("get", 'G', false, Opt::Get),
    ("head", 'I', false, Opt::Head),
    ("url", ' ', true, Opt::Url),
    ("url-query", ' ', true, Opt::UrlQuery),
    ("max-time", 'm', true, Opt::MaxTime),
    ("connect-timeout", ' ', true, Opt::ConnectTimeout),
    ("upload-file", 'T', true, Opt::Upload),
    ("compressed", ' ', false, Opt::Compressed),
    ("next", ':', false, Opt::Next),
    // The same request without them.
    ("location", 'L', false, Opt::Ignored),
    ("silent", 's', false, Opt::Ignored),
    ("show-error", 'S', false, Opt::Ignored),
    ("verbose", 'v', false, Opt::Ignored),
    ("include", 'i', false, Opt::Ignored),
    ("show-headers", ' ', false, Opt::Ignored),
    ("fail", 'f', false, Opt::Ignored),
    ("fail-with-body", ' ', false, Opt::Ignored),
    ("fail-early", ' ', false, Opt::Ignored),
    ("progress-bar", '#', false, Opt::Ignored),
    ("progress-meter", ' ', false, Opt::Ignored),
    ("globoff", 'g', false, Opt::Ignored),
    ("buffer", 'N', false, Opt::Ignored),
    ("remote-name", 'O', false, Opt::Ignored),
    ("remote-header-name", 'J', false, Opt::Ignored),
    ("remote-time", 'R', false, Opt::Ignored),
    ("create-dirs", ' ', false, Opt::Ignored),
    ("disable", 'q', false, Opt::Ignored),
    ("basic", ' ', false, Opt::Ignored),
    ("http1.0", '0', false, Opt::Ignored),
    ("http1.1", ' ', false, Opt::Ignored),
    ("http2", ' ', false, Opt::Ignored),
    ("http2-prior-knowledge", ' ', false, Opt::Ignored),
    ("http3", ' ', false, Opt::Ignored),
    ("http3-only", ' ', false, Opt::Ignored),
    ("ipv4", '4', false, Opt::Ignored),
    ("ipv6", '6', false, Opt::Ignored),
    ("tlsv1", '1', false, Opt::Ignored),
    ("tlsv1.0", ' ', false, Opt::Ignored),
    ("tlsv1.1", ' ', false, Opt::Ignored),
    ("tlsv1.2", ' ', false, Opt::Ignored),
    ("tlsv1.3", ' ', false, Opt::Ignored),
    ("tcp-nodelay", ' ', false, Opt::Ignored),
    ("keepalive", ' ', false, Opt::Ignored),
    ("retry-all-errors", ' ', false, Opt::Ignored),
    ("retry-connrefused", ' ', false, Opt::Ignored),
    ("styled-output", ' ', false, Opt::Ignored),
    ("trace-time", ' ', false, Opt::Ignored),
    ("output", 'o', true, Opt::Ignored),
    ("output-dir", ' ', true, Opt::Ignored),
    ("write-out", 'w', true, Opt::Ignored),
    ("dump-header", 'D', true, Opt::Ignored),
    ("cookie-jar", 'c', true, Opt::Ignored),
    ("retry", ' ', true, Opt::Ignored),
    ("retry-delay", ' ', true, Opt::Ignored),
    ("retry-max-time", ' ', true, Opt::Ignored),
    ("max-redirs", ' ', true, Opt::Ignored),
    ("max-filesize", ' ', true, Opt::Ignored),
    ("keepalive-time", ' ', true, Opt::Ignored),
    ("limit-rate", ' ', true, Opt::Ignored),
    ("speed-limit", 'Y', true, Opt::Ignored),
    ("speed-time", 'y', true, Opt::Ignored),
    ("stderr", ' ', true, Opt::Ignored),
    ("trace", ' ', true, Opt::Ignored),
    ("trace-ascii", ' ', true, Opt::Ignored),
    // Known, so that their values are not taken for the URL.
    ("insecure", 'k', false, Opt::Unsupported),
    ("netrc", 'n', false, Opt::Unsupported),
    ("append", 'a', false, Opt::Unsupported),
    ("digest", ' ', false, Opt::Unsupported),
    ("ntlm", ' ', false, Opt::Unsupported),
    ("negotiate", ' ', false, Opt::Unsupported),
    ("anyauth", ' ', false, Opt::Unsupported),
    ("proxytunnel", 'p', false, Opt::Unsupported),
    ("proxy", 'x', true, Opt::Unsupported),
    ("proxy-user", 'U', true, Opt::Unsupported),
    ("proxy-header", ' ', true, Opt::Unsupported),
    ("preproxy", ' ', true, Opt::Unsupported),
    ("noproxy", ' ', true, Opt::Unsupported),
    ("socks4", ' ', true, Opt::Unsupported),
    ("socks4a", ' ', true, Opt::Unsupported),
    ("socks5", ' ', true, Opt::Unsupported),
    ("socks5-hostname", ' ', true, Opt::Unsupported),
    ("cert", 'E', true, Opt::Unsupported),
    ("cert-type", ' ', true, Opt::Unsupported),
    ("key", ' ', true, Opt::Unsupported),
    ("key-type", ' ', true, Opt::Unsupported),
    ("pass", ' ', true, Opt::Unsupported),
    ("cacert", ' ', true, Opt::Unsupported),
    ("capath", ' ', true, Opt::Unsupported),
    ("ciphers", ' ', true, Opt::Unsupported),
    ("resolve", ' ', true, Opt::Unsupported),
    ("connect-to", ' ', true, Opt::Unsupported),
    ("interface", ' ', true, Opt::Unsupported),
    ("unix-socket", ' ', true, Opt::Unsupported),
    ("aws-sigv4", ' ', true, Opt::Unsupported),
    ("config", 'K', true, Opt::Unsupported),
    ("continue-at", 'C', true, Opt::Unsupported),
    ("time-cond", 'z', true, Opt::Unsupported),
    ("request-target", ' ', true, Opt::Unsupported),
    ("netrc-file", ' ', true, Opt::Unsupported),
    ("quote", 'Q', true, Opt::Unsupported),
];

/// The words of the commands in `text`; `None` when a quote is not closed.
#[derive(Default)]
struct Words {
    commands: Vec<Vec<String>>,
    current: Vec<String>,
    word: Option<String>,
    /// The words up to the next separator belong to a pipe's other end.
    piped: bool,
    /// The next word is the file of a redirection.
    redirect: bool,
}

impl Words {
    fn push(&mut self, c: char) {
        self.word.get_or_insert_with(String::new).push(c);
    }

    fn push_str(&mut self, s: &str) {
        self.word.get_or_insert_with(String::new).push_str(s);
    }

    fn end_word(&mut self) {
        if let Some(w) = self.word.take() {
            if !std::mem::take(&mut self.redirect) {
                self.current.push(w);
            }
        }
    }

    fn end_command(&mut self, pipe: bool) {
        self.end_word();
        let c = std::mem::take(&mut self.current);
        if !c.is_empty() && !self.piped {
            self.commands.push(c);
        }
        self.piped = pipe;
    }

    /// `>`, `<`: the digits right before are a descriptor, the word after is a file.
    fn redirection(&mut self) {
        if self.word.as_ref().is_some_and(|w| w.chars().all(|c| c.is_ascii_digit())) {
            self.word = None;
        }
        self.end_word();
        self.redirect = true;
    }
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

fn bash_words(text: &str) -> Option<Vec<Vec<String>>> {
    let mut w = Words::default();
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' | '\r' => w.end_word(),
            '\n' | ';' => w.end_command(false),
            '|' => {
                let or = it.next_if_eq(&'|').is_some();
                w.end_command(!or);
            }
            '&' if it.peek() == Some(&'>') => {}
            '&' => {
                it.next_if_eq(&'&');
                w.end_command(false);
            }
            '>' | '<' => {
                while it.next_if(|c| matches!(c, '>' | '<' | '&')).is_some() {}
                w.redirection();
            }
            '#' if w.word.is_none() => while it.next_if(|c| *c != '\n').is_some() {},
            '\'' => {
                w.push_str("");
                loop {
                    match it.next()? {
                        '\'' => break,
                        c => w.push(c),
                    }
                }
            }
            '"' => double_quoted(&mut it, &mut w)?,
            '$' if it.peek() == Some(&'\'') => {
                it.next();
                w.push_str(&ansi_c(&mut it)?);
            }
            '$' if it.peek() == Some(&'"') => {}
            '$' => variable(&mut it, &mut w),
            '\\' => match it.next() {
                Some('\r') if it.peek() == Some(&'\n') => {
                    it.next();
                }
                Some('\n') | None => {}
                Some(c) => w.push(c),
            },
            c => w.push(c),
        }
    }
    w.end_command(false);
    Some(w.commands)
}

fn double_quoted(it: &mut Chars, w: &mut Words) -> Option<()> {
    w.push_str("");
    loop {
        match it.next()? {
            '"' => return Some(()),
            '$' => variable(it, w),
            '\\' => match it.next()? {
                '\n' => {}
                c @ ('"' | '\\' | '$' | '`') => w.push(c),
                c => {
                    w.push('\\');
                    w.push(c);
                }
            },
            c => w.push(c),
        }
    }
}

/// After a `$`: `NAME` and `{NAME}` become `{{NAME}}`; anything else stays as it is.
fn variable(it: &mut Chars, w: &mut Words) {
    let rest: String = it.clone().take(200).collect();
    let braced = rest.strip_prefix('{').and_then(|r| r.split_once('}')).map(|(n, _)| n);
    let bare = &rest[..rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len())];
    let name = braced.unwrap_or(bare);
    let named = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !named {
        return w.push('$');
    }
    for _ in 0..name.len() + if braced.is_some() { 2 } else { 0 } {
        it.next();
    }
    w.push_str(&format!("{{{{{name}}}}}"));
}

/// The text of `$'…'`, after the opening quote.
fn ansi_c(it: &mut Chars) -> Option<String> {
    let mut out: Vec<u8> = Vec::new();
    // Half of a character written as two `\u` escapes, as browsers copy an emoji.
    let mut high: Option<u32> = None;
    fn push(out: &mut Vec<u8>, c: char) {
        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    }
    fn number(it: &mut Chars, radix: u32, max: usize) -> Option<u32> {
        let mut n = None;
        for _ in 0..max {
            let Some(d) = it.peek().and_then(|c| c.to_digit(radix)) else { break };
            it.next();
            n = Some(n.unwrap_or(0u32).wrapping_mul(radix).wrapping_add(d));
        }
        n
    }
    loop {
        let c = it.next()?;
        if c == '\'' {
            return Some(String::from_utf8_lossy(&out).into_owned());
        }
        if c != '\\' {
            push(&mut out, c);
            continue;
        }
        match it.next()? {
            'n' => out.push(b'\n'),
            't' => out.push(b'\t'),
            'r' => out.push(b'\r'),
            'a' => out.push(7),
            'b' => out.push(8),
            'e' | 'E' => out.push(27),
            'f' => out.push(12),
            'v' => out.push(11),
            'x' => out.push(number(it, 16, 2)? as u8),
            u @ ('u' | 'U') => {
                let n = number(it, 16, if u == 'u' { 4 } else { 8 })?;
                match (high.take(), n) {
                    (_, 0xD800..=0xDBFF) => high = Some(n),
                    (Some(h), 0xDC00..=0xDFFF) => push(&mut out, char::from_u32(0x10000 + ((h - 0xD800) << 10) + (n - 0xDC00)).unwrap_or('\u{fffd}')),
                    (_, n) => push(&mut out, char::from_u32(n).unwrap_or('\u{fffd}')),
                }
            }
            d @ '0'..='7' => {
                let mut n = d.to_digit(8).unwrap_or(0);
                for _ in 0..2 {
                    let Some(d) = it.peek().and_then(|c| c.to_digit(8)) else { break };
                    it.next();
                    n = n * 8 + d;
                }
                out.push(n as u8);
            }
            c @ ('\'' | '"' | '\\' | '?') => out.push(c as u8),
            c => {
                out.push(b'\\');
                push(&mut out, c);
            }
        }
    }
}

/// Whether the command is escaped for Windows cmd: `^` before a quote or at a line's end.
fn is_cmd(text: &str) -> bool {
    text.contains(" ^\"") || text.lines().any(|l| l.trim_end().ends_with(" ^"))
}

/// The words as cmd (`^` escapes the next character outside quotes) and then the C runtime
/// (`"…"`, `\"`, `""` inside quotes) take them apart.
fn cmd_words(text: &str) -> Option<Vec<Vec<String>>> {
    let text = text.replace("\r\n", "\n");
    // cmd first: the characters left, and where a command ends.
    let mut parts: Vec<(String, bool)> = vec![(String::new(), false)];
    let mut quoted = false;
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        let line = &mut parts.last_mut()?.0;
        match c {
            '^' if !quoted => match it.next() {
                // The line goes on; the character after the line's end is taken as it is.
                Some('\n') => line.extend(it.next()),
                Some(c) => line.push(c),
                None => {}
            },
            '"' => {
                quoted = !quoted;
                line.push(c);
            }
            '\n' | '&' if !quoted => parts.push((String::new(), false)),
            '|' if !quoted => parts.push((String::new(), true)),
            c => line.push(c),
        }
    }
    let mut out = Vec::new();
    for (line, _) in parts.iter().filter(|(l, piped)| !piped && !l.trim().is_empty()) {
        let mut w = Words::default();
        let mut quoted = false;
        let mut it = line.chars().peekable();
        while let Some(c) = it.next() {
            match c {
                '\\' => {
                    let mut n = 1;
                    while it.next_if_eq(&'\\').is_some() {
                        n += 1;
                    }
                    // Backslashes escape only before a quote.
                    if it.peek() == Some(&'"') {
                        w.push_str(&"\\".repeat(n / 2));
                        if n % 2 == 1 {
                            it.next();
                            w.push('"');
                        }
                    } else {
                        w.push_str(&"\\".repeat(n));
                    }
                }
                '"' if quoted && it.peek() == Some(&'"') => {
                    it.next();
                    w.push('"');
                }
                '"' => {
                    quoted = !quoted;
                    w.push_str("");
                }
                ' ' | '\t' if !quoted => w.end_word(),
                c => w.push(c),
            }
        }
        if quoted {
            return None;
        }
        w.end_command(false);
        out.extend(w.commands);
    }
    Some(out)
}

fn is_curl(word: &str) -> bool {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    name.eq_ignore_ascii_case("curl") || name.eq_ignore_ascii_case("curl.exe")
}

/// The request text of the curl command, or commands, that `text` consists of. `None` when it
/// is something else, or a command without a URL.
pub fn convert(text: &str) -> Option<String> {
    let t = text.trim();
    let t = t.strip_prefix("$ ").unwrap_or(t).trim_start();
    if !is_curl(t.split_whitespace().next()?) {
        return None;
    }
    let commands = if is_cmd(t) { cmd_words(t) } else { bash_words(t) }?;
    // Another command among them would be lost.
    if commands.is_empty() || !commands.iter().all(|c| is_curl(&c[0])) {
        return None;
    }
    let requests: Option<Vec<String>> = commands.iter().map(|c| Command::read(&c[1..])?.request()).collect();
    Some(requests?.join("\n###\n"))
}

/// `request` (from [`convert`]) as it goes into a file between `before` and `after`: on lines
/// of its own, separated with `###` from the requests around it.
pub fn placed(before: &str, after: &str, request: &str) -> String {
    let section = before.rfind("\n###").map_or(before, |i| &before[i + 1..]);
    let taken = !crate::parse(section).requests.is_empty();
    let mut out = String::new();
    if !before.is_empty() && !before.ends_with('\n') {
        out.push('\n');
    }
    if taken {
        if !before.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str("###\n");
    }
    out.push_str(request.trim_end_matches('\n'));
    out.push('\n');
    if !after.trim_start_matches([' ', '\t', '\r', '\n']).is_empty() {
        out.push('\n');
        if !after.trim_start().starts_with("###") {
            out.push_str("###\n");
        }
    }
    out
}

#[derive(Default)]
struct Command {
    method: Option<String>,
    url: Option<String>,
    headers: Vec<(String, String)>,
    /// Joined with `&` (`-d`) or with nothing (`--json`).
    data: Vec<BodyPart>,
    json: bool,
    form: Vec<Field>,
    query: Vec<String>,
    get: bool,
    head: bool,
    upload: Option<String>,
    user: Option<String>,
    compressed: bool,
    tags: Vec<String>,
    /// What the format cannot say.
    notes: Vec<String>,
}

/// A `-F` field.
struct Field {
    name: String,
    value: BodyPart,
    file_name: Option<String>,
    content_type: Option<String>,
}

fn looks_like_url(s: &str) -> bool {
    s.contains("://") || s.starts_with("{{") || s.starts_with("localhost")
}

impl Command {
    fn read(words: &[String]) -> Option<Command> {
        let mut c = Command::default();
        // The value given to an unknown option: the URL, if no other word is.
        let mut after_unknown = None;
        let mut i = 0;
        while i < words.len() {
            let w = words[i].as_str();
            i += 1;
            if let Some(long) = w.strip_prefix("--").filter(|l| !l.is_empty()) {
                match OPTIONS.iter().find(|o| o.0 == long) {
                    Some(&(name, _, takes, opt)) => {
                        let value = if takes { words.get(i).cloned() } else { None };
                        i += usize::from(takes);
                        if !c.apply(opt, &format!("--{name}"), value.unwrap_or_default()) {
                            break;
                        }
                    }
                    // `--no-…` switches off something that is on by default.
                    None if long.starts_with("no-") => {}
                    None => {
                        c.note(w);
                        if let Some(v) = words.get(i).filter(|v| !v.starts_with('-') && !looks_like_url(v)) {
                            after_unknown = Some(v.clone());
                            i += 1;
                        }
                    }
                }
            } else if w.len() > 1 && w.starts_with('-') && !w.starts_with("--") {
                let mut stop = false;
                for (at, l) in w[1..].char_indices() {
                    let Some(&(_, _, takes, opt)) = OPTIONS.iter().find(|o| o.1 == l && l != ' ') else {
                        c.note(&format!("-{l}"));
                        continue;
                    };
                    let mut value = String::new();
                    if takes {
                        // The rest of the word, else the next one.
                        value = w[1 + at + l.len_utf8()..].to_string();
                        if value.is_empty() {
                            value = words.get(i).cloned().unwrap_or_default();
                            i += 1;
                        }
                    }
                    stop = !c.apply(opt, &format!("-{l}"), value);
                    if takes || stop {
                        break;
                    }
                }
                if stop {
                    break;
                }
            } else {
                c.apply(Opt::Url, "", w.to_string());
            }
        }
        c.url = c.url.or(after_unknown);
        c.url.is_some().then_some(c)
    }

    fn note(&mut self, what: &str) {
        if !self.notes.iter().any(|n| n == what) {
            self.notes.push(what.to_string());
        }
    }

    fn header(&self, name: &str) -> bool {
        self.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
    }

    /// Takes one option in; false: the request ends here (`--next`).
    fn apply(&mut self, opt: Opt, name: &str, v: String) -> bool {
        match opt {
            Opt::Ignored => {}
            Opt::Unsupported => self.note(name),
            Opt::Next => {
                self.note(name);
                return false;
            }
            Opt::Method => self.method = Some(v.to_ascii_uppercase()),
            Opt::Url if self.url.is_some() => self.note("the second URL"),
            Opt::Url => self.url = Some(v),
            Opt::Header => match v.split_once(':') {
                _ if v.starts_with('@') => self.note(&format!("{name} @file")),
                // `Name:` takes out a header curl adds by itself.
                Some((_, value)) if value.trim().is_empty() => {}
                Some((k, value)) => self.headers.push((k.trim().to_string(), one_line(value))),
                // `Name;` is a header without a value.
                None => self.headers.push((v.trim_end_matches(';').trim().to_string(), String::new())),
            },
            Opt::AsHeader(h) => self.headers.push((h.to_string(), one_line(&v))),
            Opt::Range => self.headers.push(("Range".into(), format!("bytes={v}"))),
            Opt::Bearer => self.headers.push(("Authorization".into(), format!("Bearer {v}"))),
            Opt::User => self.user = Some(v),
            // Without `=` it is a cookie file.
            Opt::Cookie if !v.contains('=') => self.note(&format!("{name} (a cookie file)")),
            Opt::Cookie => match self.headers.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("cookie")) {
                Some((_, old)) => *old = format!("{old}; {}", one_line(&v)),
                None => self.headers.push(("Cookie".into(), one_line(&v))),
            },
            Opt::Get => self.get = true,
            Opt::Head => self.head = true,
            Opt::Compressed => self.compressed = true,
            Opt::Data | Opt::Json if v.starts_with('@') => {
                self.json |= opt == Opt::Json;
                match &v[1..] {
                    "-" => self.note(&format!("{name} @- (standard input)")),
                    file => self.data.push(BodyPart::File(file.to_string())),
                }
            }
            Opt::Data | Opt::DataRaw | Opt::Json => {
                self.json |= opt == Opt::Json;
                self.data.push(BodyPart::Text(v));
            }
            Opt::DataUrlencode | Opt::UrlQuery => match urlencoded(&v) {
                Some(t) if opt == Opt::UrlQuery => self.query.push(t),
                Some(t) => self.data.push(BodyPart::Text(t)),
                None => self.note(&format!("{name} with a file")),
            },
            Opt::Form | Opt::FormString => match v.split_once('=') {
                Some((n, value)) => self.form_field(n, value, opt == Opt::FormString, name),
                None => self.note(name),
            },
            Opt::Upload => self.upload = Some(v),
            Opt::MaxTime | Opt::ConnectTimeout => {
                let tag = if opt == Opt::MaxTime { "timeout" } else { "connection-timeout" };
                match v.parse::<f64>().ok().filter(|s| *s > 0.0 && *s < 1e6) {
                    Some(s) if s.fract() == 0.0 => self.tags.push(format!("# @{tag} {s}")),
                    Some(s) => self.tags.push(format!("# @{tag} {} ms", (s * 1000.0).round())),
                    None => self.note(name),
                }
            }
        }
        true
    }

    fn form_field(&mut self, name: &str, value: &str, literal: bool, option: &str) {
        let mut f = Field { name: name.to_string(), value: BodyPart::Text(value.to_string()), file_name: None, content_type: None };
        let file = value.strip_prefix('@').or_else(|| value.strip_prefix('<'));
        if literal || (file.is_none() && !value.contains(";type=")) {
            return self.form.push(f);
        }
        let mut parts = file.unwrap_or(value).split(';');
        let main = parts.next().unwrap_or_default().trim_matches('"').to_string();
        for p in parts {
            match p.trim().split_once('=') {
                Some(("type", t)) => f.content_type = Some(t.trim_matches('"').to_string()),
                Some(("filename", n)) => f.file_name = Some(n.trim_matches('"').to_string()),
                _ => self.note(&format!("a part of {option} {name}")),
            }
        }
        if value.starts_with('@') {
            f.file_name.get_or_insert_with(|| main.rsplit(['/', '\\']).next().unwrap_or(&main).to_string());
            f.content_type.get_or_insert_with(|| content_type(&main).to_string());
        }
        f.value = if file.is_some() { BodyPart::File(main) } else { BodyPart::Text(main) };
        self.form.push(f);
    }

    /// The request as `.http` text.
    fn request(mut self) -> Option<String> {
        let mut url = self.url.take()?;
        if !url.contains("://") && !url.starts_with("{{") {
            url = format!("http://{url}");
        }
        if url.contains(char::is_whitespace) {
            url = url.split_whitespace().collect::<Vec<_>>().join("%20");
        }
        // `http://name:password@host`: curl sends it as Basic authorization.
        if let Some((scheme, rest)) = url.clone().split_once("://") {
            let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            if let Some((user, host)) = rest[..host_end].rsplit_once('@') {
                if user.contains('%') {
                    self.note("the user name and password in the URL");
                } else {
                    self.user.get_or_insert_with(|| user.to_string());
                }
                url = format!("{scheme}://{host}{}", &rest[host_end..]);
            }
        }
        if let Some(u) = self.user.take().filter(|_| !self.header("authorization")) {
            if u.contains("{{") {
                // Variables are filled in when the request is sent, after this encoding.
                self.note("-u with a variable (its Base64 cannot be written here)");
            } else {
                let u = if u.contains(':') { u } else { format!("{u}:") };
                self.headers.push(("Authorization".into(), format!("Basic {}", encode::base64(u.as_bytes()))));
            }
        }
        if self.compressed {
            // The client asks for the encodings it can read.
            self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("accept-encoding"));
        }
        let has_body = !self.data.is_empty() || !self.form.is_empty();
        if self.get {
            for p in std::mem::take(&mut self.data) {
                match p {
                    BodyPart::Text(t) => self.query.push(t),
                    BodyPart::File(_) => self.note("-d @file in the query"),
                }
            }
        }
        if !self.query.is_empty() {
            let (base, fragment) = url.split_once('#').map_or((url.as_str(), String::new()), |(b, f)| (b, format!("#{f}")));
            let sep = if base.ends_with(['?', '&']) { "" } else if base.contains('?') { "&" } else { "?" };
            url = format!("{base}{sep}{}{fragment}", self.query.join("&"));
        }
        let method = self.method.clone().unwrap_or_else(|| {
            match () {
                _ if self.head => "HEAD",
                _ if self.get => "GET",
                _ if self.upload.is_some() => "PUT",
                _ if has_body => "POST",
                _ => "GET",
            }
            .to_string()
        });
        if !METHODS.contains(&method.as_str()) {
            return None;
        }
        let body = self.body();
        let mut out = String::new();
        if !self.notes.is_empty() {
            out.push_str(&format!("# Not converted from the curl command: {}\n", self.notes.join(", ")));
        }
        for t in &self.tags {
            out.push_str(&format!("{t}\n"));
        }
        out.push_str(&format!("{method} {url}\n"));
        for (k, v) in &self.headers {
            out.push_str(format!("{k}: {v}").trim_end());
            out.push('\n');
        }
        if !body.is_empty() {
            let text = body_text(&body);
            let whole = format!("{out}\n{text}\n");
            // A line of the body that means something in this format (`###`, `< file`).
            let same = crate::parse(&whole).requests.first().is_some_and(|r| body_text(&r.body).trim_end() == text.trim_end());
            if !same {
                out.insert_str(0, "# The body has lines that mean something else in this file: check it\n");
            }
            out.push_str(&format!("\n{text}\n"));
        }
        Some(out)
    }

    /// The body, and the headers it brings.
    fn body(&mut self) -> Vec<BodyPart> {
        if let Some(f) = self.upload.take() {
            if f == "-" || f == "." {
                self.note("-T - (standard input)");
                return Vec::new();
            }
            return vec![BodyPart::File(f)];
        }
        if !self.form.is_empty() {
            return self.multipart();
        }
        if self.data.is_empty() {
            return Vec::new();
        }
        let (kind, sep) = if self.json { ("application/json", "") } else { ("application/x-www-form-urlencoded", "&") };
        if !self.header("content-type") {
            self.headers.push(("Content-Type".into(), kind.into()));
        }
        if self.json && !self.header("accept") {
            self.headers.push(("Accept".into(), "application/json".into()));
        }
        let data = std::mem::take(&mut self.data);
        let texts: Vec<&str> = data.iter().filter_map(|p| if let BodyPart::Text(t) = p { Some(t.as_str()) } else { None }).collect();
        if texts.len() == data.len() {
            return vec![BodyPart::Text(texts.join(sep).replace("\r\n", "\n"))];
        }
        if data.len() > 1 {
            self.note("text and a file in one body (they are on lines of their own)");
        }
        data
    }

    fn multipart(&mut self) -> Vec<BodyPart> {
        let fields = std::mem::take(&mut self.form);
        let mut boundary = "FormBoundary".to_string();
        while fields.iter().any(|f| matches!(&f.value, BodyPart::Text(t) if t.contains(&boundary))) {
            boundary.push('0');
        }
        self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
        self.headers.push(("Content-Type".into(), format!("multipart/form-data; boundary={boundary}")));
        let mut out = Vec::new();
        let mut text = String::new();
        for f in fields {
            let quote = |s: &str| s.replace('"', "%22").replace(['\r', '\n'], " ");
            text.push_str(&format!("--{boundary}\nContent-Disposition: form-data; name=\"{}\"", quote(&f.name)));
            if let Some(n) = &f.file_name {
                text.push_str(&format!("; filename=\"{}\"", quote(n)));
            }
            text.push('\n');
            if let Some(t) = &f.content_type {
                text.push_str(&format!("Content-Type: {}\n", one_line(t)));
            }
            text.push('\n');
            match f.value {
                BodyPart::Text(t) => text.push_str(&format!("{}\n", t.replace("\r\n", "\n"))),
                file => {
                    out.push(BodyPart::Text(std::mem::take(&mut text)));
                    out.push(file);
                }
            }
        }
        text.push_str(&format!("--{boundary}--"));
        out.push(BodyPart::Text(text));
        out
    }
}

/// A header's value may not break the line.
fn one_line(v: &str) -> String {
    v.trim().replace(['\r', '\n'], " ")
}

/// `--data-urlencode`: `text`, `=text`, `name=text`; `None` for `@file` and `name@file`.
fn urlencoded(v: &str) -> Option<String> {
    match v.find(['=', '@']) {
        None => Some(encode::percent(v)),
        Some(i) if v[i..].starts_with('@') => None,
        Some(0) => Some(encode::percent(&v[1..])),
        Some(i) => Some(format!("{}={}", &v[..i], encode::percent(&v[i + 1..]))),
    }
}

/// The type curl gives a file of a form.
fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "txt" => "text/plain",
        "htm" | "html" => "text/html",
        "pdf" => "application/pdf",
        "xml" => "application/xml",
        _ => "application/octet-stream",
    }
}

/// A body as it is written in the file: text, and `< path` lines.
fn body_text(parts: &[BodyPart]) -> String {
    let mut out = String::new();
    for p in parts {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        match p {
            BodyPart::Text(t) => out.push_str(t),
            BodyPart::File(f) => out.push_str(&format!("< {f}\n")),
        }
    }
    out.trim_end_matches('\n').to_string()
}

/// Request `ix` of `file` as a curl command for bash, variables filled in. Files of the body
/// are named by their full path (relative to `dir` in the file).
pub fn command(file: &HttpFile, ix: usize, envs: &Envs, env: Option<&str>, dir: &Path) -> Result<String, String> {
    let r = file.requests.get(ix).ok_or("No such request")?;
    if r.is_websocket() {
        return Err("A WebSocket request cannot be written as a curl command".into());
    }
    let scope = Scope { file: &file.vars, before_line: r.line, envs, env };
    let data = match r.body.as_slice() {
        [] => None,
        [BodyPart::Text(t)] => Some(("--data-raw", scope.substitute(t)?)),
        [BodyPart::File(f)] => Some(("--data-binary", format!("@{}", dir.join(scope.substitute(f)?).display()))),
        _ => return Err("A body made of text and files cannot be written as a curl command".into()),
    };
    let mut args = vec![format!("curl {}", quoted(&scope.substitute(&r.url)?))];
    match (r.method.as_str(), &data) {
        ("GET", None) | ("POST", Some(_)) => {}
        ("HEAD", None) => args.push("--head".into()),
        (m, _) => args.push(format!("-X {m}")),
    }
    for (k, v) in &r.headers {
        args.push(format!("-H {}", quoted(&format!("{}: {}", scope.substitute(k)?, scope.substitute(v)?))));
    }
    if data.is_some() && !r.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
        // curl would call the body a form.
        args.push("-H 'Content-Type:'".into());
    }
    if let Some((option, v)) = data {
        args.push(format!("{option} {}", quoted(&v)));
    }
    if !r.no_redirect {
        args.push("--location".into());
    }
    for (option, t) in [("--max-time", r.timeout), ("--connect-timeout", r.connect_timeout)] {
        if let Some(t) = t {
            args.push(format!("{option} {}", t.as_secs_f64()));
        }
    }
    Ok(args.join(" \\\n  "))
}

fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn one(curl: &str) -> crate::Request {
        let text = convert(curl).unwrap_or_else(|| panic!("not converted: {curl}"));
        let f = parse(&text);
        assert_eq!(f.requests.len(), 1, "{text}");
        f.requests[0].clone()
    }

    fn text_of(r: &crate::Request) -> &str {
        match r.body.as_slice() {
            [BodyPart::Text(t)] => t,
            b => panic!("{b:?}"),
        }
    }

    fn header<'a>(r: &'a crate::Request, name: &str) -> &'a str {
        crate::client::header(&r.headers, name).unwrap_or("-")
    }

    #[test]
    fn plain_requests() {
        assert_eq!(convert("curl https://example.org/a").unwrap(), "GET https://example.org/a\n");
        assert_eq!(convert("  $ curl -sSL example.org | jq .\n").unwrap(), "GET http://example.org\n");
        assert_eq!(convert("curl -I 'http://h/x y'").unwrap(), "HEAD http://h/x%20y\n");
        assert_eq!(convert("curl -XDELETE http://h/1 2>/dev/null").unwrap(), "DELETE http://h/1\n");
        assert_eq!(convert("/usr/bin/curl http://h > out.json").unwrap(), "GET http://h\n");
        for no in ["", "echo curl", "curling http://h", "curl", "curl --help", "curl 'http://h", "cd x\ncurl http://h", "curl http://h && rm x", "curl -X BREW http://h"] {
            assert_eq!(convert(no), None, "{no}");
        }
    }

    #[test]
    fn json_with_headers_over_lines() {
        let r = one("curl -X POST https://api.example.org/items?x=1 \\\n  -H 'Content-Type: application/json' \\\r\n  -H \"Authorization: Bearer $TOKEN\" \\\n  -d '{\"name\": \"it'\\''s\"}'");
        assert_eq!((r.method.as_str(), r.url.as_str()), ("POST", "https://api.example.org/items?x=1"));
        assert_eq!(header(&r, "authorization"), "Bearer {{TOKEN}}");
        assert_eq!(text_of(&r), "{\"name\": \"it's\"}");
        let r = one("curl http://h -H 'X-Empty;' -H 'Accept:' --json '{\"a\":' --json '1}'");
        assert_eq!(header(&r, "x-empty"), "");
        assert_eq!((header(&r, "content-type"), header(&r, "accept"), text_of(&r)), ("application/json", "application/json", "{\"a\":1}"));
    }

    #[test]
    fn data_forms() {
        let r = one("curl http://h -d a=1 -d 'b=2' --data-urlencode 'c=x y&z'");
        assert_eq!((r.method.as_str(), text_of(&r)), ("POST", "a=1&b=2&c=x%20y%26z"));
        assert_eq!(header(&r, "content-type"), "application/x-www-form-urlencoded");
        assert_eq!(one("curl -G http://h/s?p=1#top -d q=1 --data-urlencode 'w=a b'").url, "http://h/s?p=1&q=1&w=a%20b#top");
        assert_eq!(one("curl http://h --data-binary @./in.json").body, [BodyPart::File("./in.json".into())]);
        assert_eq!(text_of(&one("curl http://h --data-raw @name")), "@name");
        let r = one("curl -T up.bin http://h/up.bin");
        assert_eq!((r.method.as_str(), r.body), ("PUT", vec![BodyPart::File("up.bin".into())]));
    }

    #[test]
    fn ansi_c_quotes() {
        let r = one(r"curl http://h --data-raw $'line1\nit\'s \u0021 \ud83d\ude00 \xc3\xa9'");
        assert_eq!(text_of(&r), "line1\nit's ! \u{1f600} \u{e9}");
    }

    #[test]
    fn auth_cookies_and_small_options() {
        let r = one("curl -u user:pa:ss -A agent/1 -e http://from -b 'a=1' -b b=2 -r 0-9 -m 5 --connect-timeout 1.5 http://h");
        assert_eq!(header(&r, "authorization"), "Basic dXNlcjpwYTpzcw==");
        assert_eq!((header(&r, "user-agent"), header(&r, "referer"), header(&r, "cookie"), header(&r, "range")), ("agent/1", "http://from", "a=1; b=2", "bytes=0-9"));
        assert_eq!((r.timeout, r.connect_timeout), (Some(std::time::Duration::from_secs(5)), Some(std::time::Duration::from_millis(1500))));
        let r = one("curl http://user:pw@h:81/x");
        assert_eq!((r.url.as_str(), header(&r, "authorization")), ("http://h:81/x", "Basic dXNlcjpwdw=="));
    }

    #[test]
    fn what_has_no_place_is_named() {
        let t = convert("curl -k --proxy http://me:secret@p:1 --brand-new thing --compressed -H 'Accept-Encoding: br' http://h").unwrap();
        assert_eq!(t, "# Not converted from the curl command: -k, --proxy, --brand-new\nGET http://h\n");
        assert_eq!(convert("curl --odd example.org").unwrap(), "# Not converted from the curl command: --odd\nGET http://example.org\n");
        assert!(convert("curl http://h -b jar.txt").unwrap().contains("cookie file"));
        assert!(convert("curl http://h -d $'a\\n### b'").unwrap().starts_with("# The body has lines"));
        assert!(convert("curl http://a --next http://b").unwrap().ends_with("GET http://a\n"));
    }

    #[test]
    fn cmd_as_browsers_copy_it() {
        let t = "curl ^\"https://h/a?x=1^&y=^%^41^\" ^\n  -H ^\"accept: */*^\" ^\n  -H ^\"sec-ch-ua: ^\\^\"Chromium^\\^\";v=^\\^\"1^\\^\"^\" ^\n  --data-raw ^\"^{^\\^\"a^\\^\":1^}^\n\nend^\"";
        for t in [t.to_string(), t.replace('\n', "\r\n")] {
            let r = one(&t);
            assert_eq!((r.method.as_str(), r.url.as_str()), ("POST", "https://h/a?x=1&y=%41"));
            assert_eq!((header(&r, "accept"), header(&r, "sec-ch-ua")), ("*/*", "\"Chromium\";v=\"1\""));
            assert_eq!(text_of(&r), "{\"a\":1}\nend");
        }
        assert_eq!(text_of(&one("curl.exe \"http://h\" ^\r\n -d \"{\"\"a\"\":1}\"")), "{\"a\":1}");
    }

    #[test]
    fn multipart_is_sent_as_a_form() {
        let dir = std::env::temp_dir().join(format!("litebrisk-curl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        let t = convert("curl http://h -F 'name=x; y' -F 'doc=@a.txt' -F 'j={\"a\":1};type=application/json'").unwrap();
        let p = crate::prepare(&parse(&t), 0, &Envs::default(), None, &dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(crate::client::header(&p.headers, "content-type"), Some("multipart/form-data; boundary=FormBoundary"));
        assert_eq!(
            String::from_utf8(p.body).unwrap(),
            "--FormBoundary\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\nx; y\r\n\
             --FormBoundary\r\nContent-Disposition: form-data; name=\"doc\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\none\n\r\n\
             --FormBoundary\r\nContent-Disposition: form-data; name=\"j\"\r\nContent-Type: application/json\r\n\r\n{\"a\":1}\r\n--FormBoundary--"
        );
    }

    #[test]
    fn several_commands_and_their_place() {
        let two = convert("curl http://a &\ncurl http://b -d x=1;\n").unwrap();
        assert_eq!(parse(&two).requests.iter().map(|r| r.url.as_str()).collect::<Vec<_>>(), ["http://a", "http://b"]);
        let r = "GET http://n\n";
        assert_eq!(placed("", "", r), r);
        assert_eq!(placed("@host = x\n", "", r), r);
        assert_eq!(placed("GET http://a\n", "", r), "\n###\nGET http://n\n");
        assert_eq!(placed("GET http://a\n\n### b\n", "\n\nGET http://b", r), "GET http://n\n\n###\n");
        assert_eq!(placed("### a", "\n### b\nGET http://b", r), "\nGET http://n\n\n");
    }

    #[test]
    fn requests_as_commands() {
        let f = parse("@host = h:1\n### one\n# @timeout 5\nPOST http://{{host}}/x\nContent-Type: application/json\n\n{\"a\": \"it's\"}\n### two\nGET http://h\n### three\n# @no-redirect\nPUT http://h\n\n< ./f.bin\n### four\nPOST http://h\n\na\n< b\n");
        let cmd = |i| command(&f, i, &Envs::default(), None, Path::new("dir"));
        assert_eq!(cmd(0).unwrap(), "curl 'http://h:1/x' \\\n  -H 'Content-Type: application/json' \\\n  --data-raw '{\"a\": \"it'\\''s\"}' \\\n  --location \\\n  --max-time 5");
        assert_eq!(cmd(1).unwrap(), "curl 'http://h' \\\n  --location");
        let put = cmd(2).unwrap();
        assert!(put.starts_with("curl 'http://h' \\\n  -X PUT \\\n  -H 'Content-Type:' \\\n  --data-binary '@dir") && !put.contains("--location"), "{put}");
        assert!(cmd(3).is_err());
        // There and back.
        let r = one(&cmd(0).unwrap());
        assert_eq!((r.url.as_str(), text_of(&r)), ("http://h:1/x", "{\"a\": \"it's\"}"));
    }
}
