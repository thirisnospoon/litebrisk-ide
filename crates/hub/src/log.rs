//! A job's log: its lines with their times, folded groups, colours, errors and warnings, and
//! the step each line belongs to. The text is kept once; lines are ranges of it.

use crate::runs::{time, State, Step};
use std::ops::Range;

/// What a line is, from the `##[…]` the runner puts in front of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Text,
    Error,
    Warning,
    Notice,
    Debug,
    Command,
    /// The head of a group.
    Group,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Style {
    pub color: Option<Color>,
    pub background: Option<Color>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    /// One of the terminal's 256.
    Index(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Debug)]
struct Line {
    text: Range<usize>,
    /// Its time since the epoch.
    seconds: u64,
    millis: u16,
    kind: Kind,
    step: u16,
    /// The line of its group's head.
    group: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Log {
    text: String,
    lines: Vec<Line>,
    /// Coloured pieces of `text`, in order.
    styles: Vec<(Range<usize>, Style)>,
    /// The log was longer than is kept: this many bytes at its start are left out.
    pub dropped: usize,
}

/// More than this of a log is not kept; its end is, where the errors are.
const MAX: usize = 48 << 20;
/// A longer line is cut: it is data, and shaping it would stop the window.
const MAX_LINE: usize = 4000;

impl Log {
    /// `steps`: the job's, for the step of each line.
    pub fn parse(raw: &str, steps: &[Step]) -> Log {
        Self::parse_within(raw, steps, MAX)
    }

    fn parse_within(raw: &str, steps: &[Step], max: usize) -> Log {
        let mut log = Log::default();
        let mut raw = raw.trim_start_matches('\u{feff}');
        if raw.len() > max {
            let from = raw.len() - max;
            let from = raw.as_bytes()[from..].iter().position(|b| *b == b'\n').map_or(raw.len(), |i| from + i + 1);
            log.dropped = from;
            raw = &raw[from..];
        }
        log.text.reserve(raw.len());
        let mut split = Splitter::new(steps);
        let mut group = None;
        let mut before = (0, 0);
        let mut style = Style::default();
        for l in raw.lines() {
            let (at, body) = split_time(l).map_or((before, l), |(s, m, body)| ((s, m), body));
            before = at;
            let (kind, body) = marker(body);
            let end_group = body == "##[endgroup]";
            let step = split.step(at.0, kind, body);
            if end_group {
                group = None;
                continue;
            }
            // Colours do not go from step to step; the runner resets them.
            if kind == Kind::Group {
                style = Style::default();
            }
            let start = log.text.len();
            log.push_text(body, &mut style);
            let n = log.lines.len() as u32;
            let mine = if kind == Kind::Group { None } else { group };
            log.lines.push(Line { text: start..log.text.len(), seconds: at.0, millis: at.1, kind, step, group: mine });
            if kind == Kind::Group {
                group = Some(n);
            }
        }
        log.text.shrink_to_fit();
        log
    }

    /// Adds the visible text of `s`; its escape sequences become `styles`.
    fn push_text(&mut self, s: &str, style: &mut Style) {
        let start = self.text.len();
        let mut from = start;
        let mut rest = s;
        while let Some(at) = rest.find(['\u{1b}', '\r', '\t', '\u{8}']) {
            self.text.push_str(&rest[..at]);
            let c = rest.as_bytes()[at];
            rest = &rest[at + 1..];
            match c {
                b'\t' => {
                    let col = self.text[start..].chars().count();
                    self.text.extend(std::iter::repeat_n(' ', 4 - col % 4));
                }
                b'\r' if !rest.is_empty() => {
                    // A progress line written over itself: the last state counts.
                    self.text.truncate(start);
                    while self.styles.last().is_some_and(|s| s.0.end > start) {
                        self.styles.pop();
                    }
                    from = start;
                }
                0x1b => {
                    self.close_style(&mut from, *style);
                    rest = escape(rest, style);
                }
                _ => {}
            }
        }
        self.text.push_str(rest);
        if self.text.len() - start > MAX_LINE {
            let mut cut = start + MAX_LINE;
            while !self.text.is_char_boundary(cut) {
                cut -= 1;
            }
            self.text.truncate(cut);
            self.text.push('…');
            while let Some(s) = self.styles.last_mut().filter(|s| s.0.end > cut) {
                s.0.end = cut;
                if s.0.start >= cut {
                    self.styles.pop();
                } else {
                    break;
                }
            }
            from = from.min(self.text.len());
        }
        self.close_style(&mut from, *style);
    }

    fn close_style(&mut self, from: &mut usize, style: Style) {
        let end = self.text.len();
        if *from < end && style != Style::default() {
            self.styles.push((*from..end, style));
        }
        *from = end;
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn line(&self, i: usize) -> &str {
        self.lines.get(i).map_or("", |l| &self.text[l.text.clone()])
    }

    pub fn kind(&self, i: usize) -> Kind {
        self.lines.get(i).map_or(Kind::Text, |l| l.kind)
    }

    pub fn step(&self, i: usize) -> usize {
        self.lines.get(i).map_or(0, |l| l.step as usize)
    }

    /// The head of the group the line is in.
    pub fn group(&self, i: usize) -> Option<usize> {
        self.lines.get(i)?.group.map(|g| g as usize)
    }

    /// Its styled pieces, in bytes of the line.
    pub fn styles(&self, i: usize) -> impl Iterator<Item = (Range<usize>, Style)> + '_ {
        let r = self.lines.get(i).map_or(0..0, |l| l.text.clone());
        let first = self.styles.partition_point(|s| s.0.end <= r.start);
        self.styles[first..]
            .iter()
            .take_while(move |s| s.0.start < r.end)
            .map(move |(s, st)| (s.start - r.start..s.end - r.start, *st))
    }

    /// "10:04:07.123", UTC as the service writes it.
    pub fn clock(&self, i: usize) -> String {
        let Some(l) = self.lines.get(i).filter(|l| l.seconds > 0) else { return String::new() };
        let s = l.seconds % 86_400;
        format!("{:02}:{:02}:{:02}.{:03}", s / 3600, s / 60 % 60, s % 60, l.millis)
    }

    /// The lines with an error, in order.
    pub fn errors(&self) -> Vec<usize> {
        (0..self.lines.len()).filter(|i| self.lines[*i].kind == Kind::Error).collect()
    }

    /// The first line of a step.
    pub fn step_start(&self, step: usize) -> Option<usize> {
        self.lines.iter().position(|l| l.step as usize == step)
    }

    /// Lines that have `needle`, letter case aside.
    pub fn find(&self, needle: &str) -> Vec<usize> {
        if needle.is_empty() {
            return Vec::new();
        }
        let ascii = needle.is_ascii();
        let lower = needle.to_lowercase();
        let has = |t: &str| {
            if ascii {
                t.as_bytes().windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
            } else {
                t.to_lowercase().contains(&lower)
            }
        };
        (0..self.lines.len()).filter(|i| has(self.line(*i))).collect()
    }
}

/// `2026-12-01T10:00:00.1234567Z text` → seconds, thousandths, text.
fn split_time(l: &str) -> Option<(u64, u16, &str)> {
    let b = l.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[10] != b'T' {
        return None;
    }
    let z = b.iter().take(32).position(|c| *c == b'Z')?;
    let seconds = time(l.get(..z + 1)?)?;
    let millis = l.get(20..23).and_then(|m| m.parse().ok()).unwrap_or(0);
    let rest = &l[z + 1..];
    Some((seconds, millis, rest.strip_prefix(' ').unwrap_or(rest)))
}

fn marker(body: &str) -> (Kind, &str) {
    const MARKS: [(&str, Kind); 7] = [
        ("##[group]", Kind::Group),
        ("##[error]", Kind::Error),
        ("##[warning]", Kind::Warning),
        ("##[notice]", Kind::Notice),
        ("##[debug]", Kind::Debug),
        ("##[command]", Kind::Command),
        ("[command]", Kind::Command),
    ];
    MARKS.iter().find_map(|(m, k)| body.strip_prefix(m).map(|r| (*k, r))).unwrap_or((Kind::Text, body))
}

/// Reads one escape sequence (after its ESC): colours change `style`, the rest is dropped.
fn escape<'a>(s: &'a str, style: &mut Style) -> &'a str {
    let Some(body) = s.strip_prefix('[') else {
        // OSC (a title, a link's address): to its end.
        if let Some(body) = s.strip_prefix(']') {
            let end = body.find(['\u{7}', '\u{1b}']);
            return end.map_or("", |e| body[e + 1..].trim_start_matches('\\'));
        }
        let mut c = s.chars();
        c.next();
        return c.as_str();
    };
    let Some(end) = body.find(|c: char| ('\u{40}'..='\u{7e}').contains(&c)) else { return "" };
    if body.as_bytes()[end] == b'm' {
        sgr(&body[..end], style);
    }
    &body[end + 1..]
}

fn sgr(params: &str, style: &mut Style) {
    let mut p = params.split([';', ':']).map(|n| n.parse::<u16>().unwrap_or(0));
    while let Some(n) = p.next() {
        match n {
            0 => *style = Style::default(),
            1 => style.bold = true,
            2 => style.dim = true,
            3 => style.italic = true,
            4 => style.underline = true,
            22 => (style.bold, style.dim) = (false, false),
            23 => style.italic = false,
            24 => style.underline = false,
            30..=37 => style.color = Some(Color::Index(n as u8 - 30)),
            90..=97 => style.color = Some(Color::Index(n as u8 - 90 + 8)),
            39 => style.color = None,
            40..=47 => style.background = Some(Color::Index(n as u8 - 40)),
            100..=107 => style.background = Some(Color::Index(n as u8 - 100 + 8)),
            49 => style.background = None,
            38 | 48 => {
                let color = match p.next() {
                    Some(5) => p.next().map(|i| Color::Index(i as u8)),
                    Some(2) => match (p.next(), p.next(), p.next()) {
                        (Some(r), Some(g), Some(b)) => Some(Color::Rgb(r as u8, g as u8, b as u8)),
                        _ => None,
                    },
                    _ => None,
                };
                *(if n == 38 { &mut style.color } else { &mut style.background }) = color;
            }
            _ => {}
        }
    }
}

/// Which step a line is of. The log does not say: the steps' start times do, to a second, and
/// within that second the line a step begins with.
struct Splitter {
    /// Steps that ran: (index, start, end).
    ran: Vec<(usize, u64, u64)>,
    at: usize,
}

impl Splitter {
    fn new(steps: &[Step]) -> Self {
        let ran = steps.iter().enumerate().filter(|(_, s)| s.state != State::Skipped);
        let ran = ran.filter_map(|(i, s)| Some((i, time(&s.started)?, time(&s.completed).unwrap_or(u64::MAX)))).collect();
        Self { ran, at: 0 }
    }

    fn step(&mut self, seconds: u64, kind: Kind, body: &str) -> u16 {
        let begins = (kind == Kind::Group && body.starts_with("Run ")) || body == "Post job cleanup." || body == "Cleaning up orphan processes";
        if begins && self.ran.get(self.at + 1).is_some_and(|n| seconds >= n.1) {
            self.at += 1;
        }
        while self.ran.get(self.at).is_some_and(|c| c.2 < seconds) && self.ran.get(self.at + 1).is_some_and(|n| n.1 <= seconds) {
            self.at += 1;
        }
        self.ran.get(self.at).map_or(0, |s| s.0 as u16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(name: &str, from: &str, to: &str, state: State) -> Step {
        let at = |t: &str| format!("2026-12-01T10:{t}Z");
        Step { name: name.into(), state, started: at(from), completed: at(to), ..Step::default() }
    }

    #[test]
    fn groups_kinds_and_colours() {
        let raw = "\u{feff}2026-12-01T10:00:00.1234567Z ##[group]Run make\r\n2026-12-01T10:00:00.2000000Z \u{1b}[36;1mmake\u{1b}[0m all\r\n2026-12-01T10:00:00.3Z ##[endgroup]\n2026-12-01T10:00:01.0000000Z ##[error]a.py:3: bad\n\tno time\n2026-12-01T10:00:02.0000000Z";
        let log = Log::parse(raw, &[]);
        assert_eq!((0..log.len()).map(|i| log.line(i)).collect::<Vec<_>>(), ["Run make", "make all", "a.py:3: bad", "    no time", ""]);
        assert_eq!((log.kind(0), log.group(0), log.group(1), log.group(2)), (Kind::Group, None, Some(0), None));
        assert_eq!(log.errors(), [2]);
        let st: Vec<_> = log.styles(1).collect();
        assert_eq!((st.len(), st[0].0.clone(), st[0].1.color, st[0].1.bold), (1, 0..4, Some(Color::Index(6)), true));
        assert_eq!(log.styles(2).count(), 0);
        assert_eq!((log.clock(0).as_str(), log.clock(3).as_str()), ("10:00:00.123", "10:00:01.000"));
        assert_eq!(log.find("MAKE"), [0, 1]);
        assert!(log.find("").is_empty());
    }

    #[test]
    fn steps_by_time_and_by_their_first_line() {
        let steps = [
            step("Set up job", "00:00", "00:01", State::Success),
            step("checkout", "00:01", "00:01", State::Success),
            step("never", "00:01", "00:01", State::Skipped),
            step("build", "00:01", "00:05", State::Failure),
            step("Post checkout", "00:05", "00:05", State::Success),
            step("Complete job", "00:05", "00:05", State::Success),
        ];
        let lines = [
            ("00:00", "Current runner version", 0),
            ("00:01", "Download action", 0),
            ("00:01", "##[group]Run actions/checkout@v4", 1),
            ("00:01", "with: x", 1),
            ("00:01", "##[group]Run make", 3),
            ("00:03", "##[group]Run inside a composite", 3),
            ("00:05", "##[error]Process completed with exit code 1.", 3),
            ("00:05", "Post job cleanup.", 4),
            ("00:05", "Cleaning up orphan processes", 5),
            ("00:06", "end", 5),
        ];
        let raw: String = lines.iter().map(|(t, l, _)| format!("2026-12-01T10:{t}.0000000Z {l}\n")).collect();
        let log = Log::parse(&raw, &steps);
        assert_eq!((0..log.len()).map(|i| log.step(i)).collect::<Vec<_>>(), lines.iter().map(|l| l.2).collect::<Vec<_>>());
        assert_eq!((log.step_start(3), log.step_start(2)), (Some(4), None));
    }

    #[test]
    fn progress_and_escapes() {
        let log = Log::parse("10%\r\u{1b}[31m50%\r100%\u{1b}[0m done\u{1b}]0;title\u{7}!\u{1b}[2K\u{1b}[38;2;1;2;3mx\u{1b}[48;5;200my\u{1b}", &[]);
        assert_eq!(log.line(0), "100% done!xy");
        let st: Vec<_> = log.styles(0).collect();
        assert_eq!(st[0].0, 0..4);
        assert_eq!(st[1].1.color, Some(Color::Rgb(1, 2, 3)));
        assert_eq!(st[2].1.background, Some(Color::Index(200)));
        for s in ["\u{1b}", "\u{1b}[", "\u{1b}[38m", "\u{1b}[38;5m", "\u{1b}]", "\u{1b}é", "##[endgroup]", "##[group]", "2026-12-01T", "日本\r語\t|"] {
            Log::parse(s, &[]);
        }
    }

    #[test]
    fn long_lines_and_logs() {
        let log = Log::parse(&format!("\u{1b}[31m{}\u{1b}[32mgreen\u{1b}[0m\nnext", "ї".repeat(5000)), &[]);
        assert!(log.line(0).len() <= MAX_LINE + 3 && log.line(0).ends_with('…'));
        assert!(log.styles(0).all(|(r, _)| log.line(0).get(r).is_some()));
        assert_eq!((log.line(1), log.styles(1).count()), ("next", 0));
        let raw: String = (0..1000).map(|i| format!("line {i}\n")).collect();
        let log = Log::parse_within(&raw, &[], 100);
        assert!(log.dropped > 0 && log.line(0).starts_with("line 9"));
        assert_eq!(log.line(log.len() - 1), "line 999");
        assert!(Log::parse("", &[]).is_empty());
    }
}
