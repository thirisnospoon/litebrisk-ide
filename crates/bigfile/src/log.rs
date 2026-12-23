//! Log lines: their level in the common formats, which lines belong to the record above, and
//! a filter by level and text.

use crate::{Job, Source};
use search::Query;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
}

pub const LEVELS: [Level; 6] = [Level::Trace, Level::Debug, Level::Info, Level::Warn, Level::Error, Level::Fatal];

impl Level {
    pub fn bit(self) -> u8 {
        1 << self as u8
    }
}

/// How much of a line is looked at: the level is near its start.
pub const HEAD: usize = 400;

fn named(word: &str) -> Option<Level> {
    // Longer than any of them: not worth folding.
    if !(3..=13).contains(&word.len()) {
        return None;
    }
    Some(match word.to_ascii_lowercase().as_str() {
        "trace" | "trc" | "verbose" | "finest" | "finer" => Level::Trace,
        "debug" | "dbg" | "dbug" | "fine" => Level::Debug,
        "info" | "inf" | "notice" | "information" | "informational" => Level::Info,
        "warn" | "warning" | "wrn" => Level::Warn,
        "error" | "err" | "eror" | "severe" | "fail" => Level::Error,
        "fatal" | "ftl" | "critical" | "crit" | "crt" | "emerg" | "emergency" | "alert" | "panic" => Level::Fatal,
        _ => return None,
    })
}

/// The level a line states. A word counts when it stands out as a level does: in capitals, in
/// brackets, before a colon, or as the value of `level`.
pub fn level(line: &str) -> Option<Level> {
    let mut end = line.len().min(HEAD);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let line = &line[..end];
    let b = line.as_bytes();
    // glog and logcat: `E1223 10:00:00`, `W/Tag: `, `10:00:00.123 1 2 E Tag: `.
    if let [c @ (b'V' | b'D' | b'I' | b'W' | b'E' | b'F'), rest @ ..] = b {
        if rest.first() == Some(&b'/') || (rest.len() > 4 && rest[..4].iter().all(u8::is_ascii_digit) && rest[4] == b' ') {
            return Some(match c {
                b'V' => Level::Trace,
                b'D' => Level::Debug,
                b'I' => Level::Info,
                b'W' => Level::Warn,
                b'E' => Level::Error,
                _ => Level::Fatal,
            });
        }
    }
    // Structured logs name the field; other words of the message do not count then.
    for key in ["\"level\":", "\"severity\":", "\"levelname\":", "\"lvl\":", "level=", "lvl=", "severity="] {
        if let Some(i) = line.find(key) {
            let v = line[i + key.len()..].trim_start().trim_start_matches('"');
            let word = &v[..v.find(|c: char| !c.is_alphanumeric()).unwrap_or(v.len())];
            // pino and bunyan: 10, 20 … 60.
            return named(word).or_else(|| match word.parse::<u32>().ok()? {
                10 => Some(Level::Trace),
                20 => Some(Level::Debug),
                30 => Some(Level::Info),
                40 => Some(Level::Warn),
                50 => Some(Level::Error),
                60 => Some(Level::Fatal),
                _ => None,
            });
        }
    }
    let mut from = 0;
    for (i, c) in line.char_indices().chain([(line.len(), ' ')]) {
        if c.is_alphanumeric() || c == '_' {
            continue;
        }
        let word = &line[from..i];
        let before = line[..from].chars().next_back();
        if let Some(l) = named(word) {
            let capitals = word.bytes().all(|b| b.is_ascii_uppercase());
            let boxed = matches!((before, c), (Some('['), ']') | (Some('<'), '>') | (Some('('), ')') | (Some('|'), '|')) || (before == Some('.') && c == ']');
            // `error: …` at the start, or after a time or a file name.
            let headed = c == ':' && before.is_none_or(|b| b == ' ' || b == ']');
            // `ERROR_CODE` and `INFO.txt` are names.
            if (capitals && !matches!(before, Some('/' | '.' | '-')) && !matches!(c, '/' | '.' | '=')) || boxed || headed {
                return Some(l);
            }
        }
        from = i + c.len_utf8();
    }
    None
}

/// Whether a line without a level goes on with the record above it: a stack trace, wrapped
/// text. Lines that begin with a time or a bracket are records of their own.
pub fn continues(line: &str) -> bool {
    !line.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '[' | '{' | '<')) && !line.is_empty()
}

/// What the filter shows.
#[derive(Clone)]
pub struct Spec {
    /// [`Level::bit`]s.
    pub levels: u8,
    pub text: Option<std::sync::Arc<Query>>,
}

impl Spec {
    pub const ALL: u8 = 0x3f;
    pub fn shows_all(&self) -> bool {
        self.levels == Self::ALL && self.text.is_none()
    }
}

/// Goes through the lines in order and remembers what a stack trace needs to know: the level
/// of its record and whether that record is shown.
pub struct Filter {
    spec: Spec,
    level: Option<Level>,
    head_shown: bool,
}

/// Lines a filter lists at most: their places alone take eight bytes each.
pub const MAX_LINES: usize = 5_000_000;

impl Filter {
    pub fn new(spec: Spec) -> Filter {
        Filter { spec, level: None, head_shown: false }
    }

    pub fn shows(&mut self, line: &str) -> bool {
        let own = level(line);
        let more = own.is_none() && continues(line);
        if !more {
            self.level = own;
        }
        // Lines with no level at all are shown while no level is switched off.
        let by_level = self.level.map_or(self.spec.levels == Spec::ALL, |l| self.spec.levels & l.bit() != 0);
        let by_text = self.spec.text.as_ref().is_none_or(|q| !q.ranges(line, 1).is_empty());
        let shown = by_level && (by_text || (more && self.head_shown));
        if !more {
            self.head_shown = shown;
        }
        shown
    }

    /// The starts of the lines from `from` on that are shown. `found` gets them by pieces.
    /// Returns where the text ended, to go on from when it grows.
    pub fn scan(&mut self, s: &Source, from: usize, job: &Job, mut found: impl FnMut(Vec<usize>) -> bool) -> usize {
        const PIECE: usize = 2 << 20;
        let mut at = from;
        while at < s.len() && !job.cancelled() {
            // Whole lines; of an enormous one its beginning is enough.
            let end = s.line_end((at + PIECE).min(s.len()));
            let end = if end < s.len() { end + s.unit() } else { end };
            let mut lines = Vec::new();
            if end - at > 4 * PIECE || s.encoding() != text::encoding::encoding_rs::UTF_8 {
                let mut line = at;
                while line < end && !job.cancelled() {
                    let stop = s.line_end(line);
                    if self.shows(&s.text(line..s.floor(stop.min(line + PIECE)))) {
                        lines.push(line);
                    }
                    line = stop + s.unit();
                }
            } else {
                let t = s.bytes(at..end);
                let mut line = 0;
                for stop in memchr::memchr_iter(b'\n', &t).chain((t.last() != Some(&b'\n')).then_some(t.len())) {
                    if self.shows(&String::from_utf8_lossy(&t[line..stop])) {
                        lines.push(at + line);
                    }
                    line = stop + 1;
                }
            }
            at = end;
            job.set_done(at);
            if !found(lines) {
                break;
            }
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use text::TextRope;

    #[test]
    fn levels_in_common_formats() {
        use Level::*;
        for (l, want) in [
            ("2026-12-23 00:00:01,001 ERROR worker-1 request done", Some(Error)),
            ("2026-12-23T00:00:00Z  WARN app::x: slow", Some(Warn)),
            ("INFO:     127.0.0.1:5000 - \"GET /error HTTP/1.1\" 500", Some(Info)),
            ("[23/Dec/2026] [php:error] [pid 1] x", None),
            ("[Wed Oct 11 14:32:52 2026] [error] [client 1.1.1.1] denied", Some(Error)),
            ("2026/12/23 10:00:00 [crit] 1#1: *1 open() failed", Some(Fatal)),
            ("time=\"2026\" level=warning msg=\"an ERROR in text\"", Some(Warn)),
            ("{\"level\":\"debug\",\"msg\":\"x\"}", Some(Debug)),
            ("{\"level\": 50, \"msg\": \"x\"}", Some(Error)),
            ("E1223 10:00:00.1 1 a.cc:1] bad", Some(Error)),
            ("W/Tag: hi", Some(Warn)),
            ("error: could not compile", Some(Error)),
            ("main.py:3: warning: unused", Some(Warn)),
            ("SEVERE: Servlet failed", Some(Error)),
            ("no errors found, info is here", None),
            ("ERROR_CODE is INFO.txt", None),
            ("Рядок без рівня", None),
            ("", None),
        ] {
            assert_eq!(level(l), want, "{l}");
        }
        assert_eq!(level(&format!("{}漢 ERROR", "x".repeat(HEAD - 1))), None);
    }

    #[test]
    fn stack_traces_go_with_their_record() {
        let t = "10:00 INFO start\n10:01 ERROR boom\nTraceback (most recent call last):\n  File \"a.py\", line 1\nValueError: bad\n10:02 DEBUG x\n\n10:03 plain\n";
        let s = Source::Text(TextRope::from_str(t));
        let shown = |levels: u8, text: Option<&str>| {
            let text = text.map(|q| std::sync::Arc::new(Query::new(&search::Options { query: q.into(), ..Default::default() }).unwrap()));
            let mut out = Vec::new();
            let end = Filter::new(Spec { levels, text }).scan(&s, 0, &Job::default(), |l| {
                out.extend(l);
                true
            });
            assert_eq!(end, t.len());
            out.iter().map(|&l| s.text(l..s.line_end(l))).collect::<Vec<_>>()
        };
        assert_eq!(shown(Level::Error.bit(), None).len(), 4);
        assert_eq!(shown(Level::Error.bit(), Some("BOOM")).len(), 4);
        assert_eq!(shown(Spec::ALL, Some("line 1")), ["  File \"a.py\", line 1"]);
        assert_eq!(shown(Spec::ALL, None).len(), 8);
        assert_eq!(shown(Level::Debug.bit() | Level::Info.bit(), None), ["10:00 INFO start", "10:02 DEBUG x"]);
    }
}
