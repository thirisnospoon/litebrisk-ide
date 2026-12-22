//! My Productivity's counting: lines written, tests passed, commits and time in the editor, by day.
//! Only on this computer, in `my-day.json` of the settings folder; nothing is sent or
//! exported, and nothing is counted while the setting is off (`settings::my_day`).
//!
//! A line counts once, when something is first typed on it: a paste, a completion of many
//! lines, a generated or reformatted file counts nothing. Time counts between two actions
//! (keys, the mouse) that are at most `IDLE_MS` apart, so there is no timer. The file is
//! written when the window loses the focus, at the end, and every few minutes of work.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// A longer pause than this is not work.
const IDLE_MS: i64 = 2 * 60 * 1000;
/// How often the file is written during work.
const SAVE_MS: i64 = 5 * 60 * 1000;
/// Older days are dropped.
const KEEP_DAYS: usize = 400;
/// Places on counted lines that an editor remembers.
const MAX_LINES: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub lines: u64,
    pub tests: u64,
    pub commits: u64,
    pub time_ms: u64,
}

impl Stats {
    fn add(&mut self, o: Stats) {
        self.lines += o.lines;
        self.tests += o.tests;
        self.commits += o.commits;
        self.time_ms += o.time_ms;
    }
}

/// Days since 1970, in local time.
pub type Day = i64;
pub type Days = BTreeMap<Day, Stats>;

#[derive(Default)]
struct Counter {
    /// Not in the file yet.
    new: Days,
    /// The last action, in UTC; None while the window is not active.
    last: Option<i64>,
    saved_at: Option<i64>,
    /// Today's tests that were counted: running them again does not count.
    tests: (Day, HashSet<u64>),
}

fn day_of(utc_ms: i64, offset_secs: i64) -> Day {
    (utc_ms / 1000 + offset_secs).div_euclid(86_400)
}

impl Counter {
    fn day(&mut self, day: Day) -> &mut Stats {
        self.new.entry(day).or_default()
    }

    /// Something was done at `now`. True when it is time to write the file.
    fn action(&mut self, now: i64, offset_secs: i64) -> bool {
        let gap = self.last.replace(now).map_or(0, |last| now - last);
        // A clock set back or far ahead is no work either.
        if (1..=IDLE_MS).contains(&gap) {
            self.day(day_of(now, offset_secs)).time_ms += gap as u64;
        }
        let due = now - *self.saved_at.get_or_insert(now) >= SAVE_MS;
        if due {
            self.saved_at = Some(now);
        }
        due && !self.new.is_empty()
    }

    fn tests_passed(&mut self, day: Day, tests: impl Iterator<Item = u64>) {
        if self.tests.0 != day {
            self.tests = (day, HashSet::new());
        }
        let n = tests.filter(|t| self.tests.1.insert(*t)).count();
        if n > 0 {
            self.day(day).tests += n as u64;
        }
    }
}

static COUNTER: Mutex<Option<Counter>> = Mutex::new(None);
/// One write of the file at a time.
static FILE: Mutex<()> = Mutex::new(());

fn with<R>(f: impl FnOnce(&mut Counter) -> R) -> R {
    let mut c: MutexGuard<Option<Counter>> = COUNTER.lock().unwrap_or_else(|e| e.into_inner());
    f(c.get_or_insert_with(Counter::default))
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub fn today() -> Day {
    day_of(now_ms(), platform::clock::local_offset_secs())
}

/// A key or the mouse was used in the active window. True: call [`save`] in the background.
pub fn action() -> bool {
    settings::my_day() && with(|c| c.action(now_ms(), platform::clock::local_offset_secs()))
}

/// The window is no longer the active one: what follows is not time in the editor.
pub fn left() {
    with(|c| c.last = None);
}

pub fn tests_passed<'a>(tests: impl Iterator<Item = (&'a Option<PathBuf>, &'a str)>) {
    if settings::my_day() {
        let hashed = tests.map(|t| {
            let mut h = DefaultHasher::new();
            t.hash(&mut h);
            h.finish()
        });
        with(|c| c.tests_passed(today(), hashed));
    }
}

pub fn committed() {
    if settings::my_day() {
        with(|c| c.day(today()).commits += 1);
    }
}

/// The lines of an editor that were counted, as places in its text.
#[derive(Default)]
pub struct Lines {
    version: u64,
    places: Vec<usize>,
}

impl Lines {
    /// Something was typed at the caret of `b`.
    pub fn typed(&mut self, b: &text::Buffer) {
        if settings::my_day() && self.is_new(b) {
            with(|c| c.day(today()).lines += 1);
        }
    }

    /// Whether the caret's line was not counted before; it is from now on.
    fn is_new(&mut self, b: &text::Buffer) -> bool {
        match b.changes_since(self.version) {
            Some(changes) => self.places.iter_mut().for_each(|p| *p = text::map_through(*p, &changes)),
            // Too much changed to follow, as after a reload from disk.
            None => self.places.clear(),
        }
        self.version = b.version();
        let rope = b.rope();
        let caret = b.primary().head.min(rope.len_chars());
        let line = rope.char_to_line(caret);
        let start = rope.line_to_char(line);
        let end = if line + 1 < rope.len_lines() { rope.line_to_char(line + 1) } else { rope.len_chars() + 1 };
        if self.places.iter().any(|p| (start..end).contains(p)) {
            return false;
        }
        if self.places.len() >= MAX_LINES {
            self.places.drain(..MAX_LINES / 2);
        }
        // The typed character itself: a line break before it takes the place along.
        self.places.push(caret.saturating_sub(1).max(start));
        true
    }
}

fn path() -> PathBuf {
    platform::dirs::config_dir().join("my-day.json")
}

/// Adds what is new to the file. Another window of the IDE may have added its own.
pub fn save() {
    let new = with(|c| std::mem::take(&mut c.new));
    if new.values().all(|s| *s == Stats::default()) {
        return;
    }
    if let Err(e) = add_to(&path(), &new) {
        // Kept for the next time.
        eprintln!("my-day.json: {e}");
        with(|c| merge(&mut c.new, &new));
    }
}

/// Every counted day, the ones of this minute too.
pub fn read() -> std::io::Result<Days> {
    let mut days = load(&path())?;
    with(|c| merge(&mut days, &c.new));
    Ok(days)
}

/// Forgets everything that was counted.
pub fn clear() -> std::io::Result<()> {
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    with(|c| *c = Counter::default());
    match std::fs::remove_file(path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn merge(into: &mut Days, from: &Days) {
    for (day, s) in from {
        into.entry(*day).or_default().add(*s);
    }
}

fn add_to(path: &Path, new: &Days) -> std::io::Result<()> {
    let _one = FILE.lock().unwrap_or_else(|e| e.into_inner());
    let mut days = load(path)?;
    merge(&mut days, new);
    while days.len() > KEEP_DAYS {
        days.pop_first();
    }
    let days: serde_json::Map<String, serde_json::Value> = days
        .iter()
        .map(|(day, s)| (crate::editor::annotate::date(day * 86_400), serde_json::json!({ "lines": s.lines, "tests": s.tests, "commits": s.commits, "time_ms": s.time_ms })))
        .collect();
    let text = serde_json::to_string_pretty(&serde_json::json!({ "format": 1, "days": days }))?;
    platform::fs::write_atomic(path, text.as_bytes())
}

/// The days of the file; none when there is no file or it is not ours to understand.
fn load(path: &Path) -> std::io::Result<Days> {
    let bytes = match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Days::new()),
        r => r?,
    };
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let days = v["days"].as_object().into_iter().flatten();
    Ok(days
        .filter_map(|(day, s)| {
            let n = |k: &str| s[k].as_u64().unwrap_or(0);
            Some((parse_day(day)?, Stats { lines: n("lines"), tests: n("tests"), commits: n("commits"), time_ms: n("time_ms") }))
        })
        .collect())
}

/// "2026-12-22" as days since 1970.
fn parse_day(s: &str) -> Option<Day> {
    let mut parts = s.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1970..10_000).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Days from civil: the year begins in March.
    let y = if m <= 2 { y - 1 } else { y };
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    Some(y * 365 + y / 4 - y / 100 + y / 400 + doy - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;
    /// 2026-12-22 12:00 UTC.
    const NOON: i64 = 1_797_940_800_000;

    #[test]
    fn dates_round_trip() {
        for day in [0, 59, 60, 11_016, 20_809, 25_000] {
            assert_eq!(parse_day(&crate::editor::annotate::date(day * 86_400)), Some(day));
        }
        for bad in ["", "2026", "2026-13-01", "2026-1-0", "x-y-z", "99999999999999999999-1-1"] {
            assert_eq!(parse_day(bad), None, "{bad}");
        }
    }

    #[test]
    fn pauses_are_not_work() {
        let mut c = Counter::default();
        for t in [0, 1000, 31_000, 31_000 + IDLE_MS, 31_000 + IDLE_MS * 3, 32_000 + IDLE_MS * 3] {
            c.action(NOON + t, 0);
        }
        assert_eq!(c.new[&day_of(NOON, 0)].time_ms, 31_000 + IDLE_MS as u64 + 1000);
    }

    #[test]
    fn another_window_and_a_changed_clock_are_not_work() {
        let mut c = Counter::default();
        c.action(NOON, 0);
        c.last = None;
        c.action(NOON + MIN, 0);
        c.action(NOON - 60 * MIN, 0);
        assert!(c.new.is_empty());
        c.action(NOON - 59 * MIN, 0);
        assert_eq!(c.new.values().map(|s| s.time_ms).sum::<u64>(), MIN as u64);
    }

    #[test]
    fn days_change_at_local_midnight() {
        assert_eq!(day_of(NOON, 0), day_of(NOON, 11 * 3600));
        assert_eq!(day_of(NOON, 0) + 1, day_of(NOON, 13 * 3600));
        assert_eq!(day_of(NOON, 0) - 1, day_of(NOON, -13 * 3600));
    }

    #[test]
    fn the_file_is_written_every_few_minutes_of_work() {
        let mut c = Counter::default();
        let due: Vec<bool> = (0..12).map(|m| c.action(NOON + m * MIN, 0)).collect();
        assert_eq!(due.iter().filter(|d| **d).count(), 2);
        assert!(due[5] && due[10]);
    }

    #[test]
    fn a_test_counts_once_a_day() {
        let mut c = Counter::default();
        c.tests_passed(1, [1, 2, 2].into_iter());
        c.tests_passed(1, [2, 3].into_iter());
        c.tests_passed(2, [2].into_iter());
        assert_eq!((c.new[&1].tests, c.new[&2].tests), (3, 1));
    }

    #[test]
    fn a_line_counts_once_and_pastes_do_not() {
        let mut b = text::Buffer::new("one\ntwo\n");
        let mut l = Lines::default();
        let mut typed = |b: &mut text::Buffer, s: &str| {
            s.chars()
                .filter(|c| {
                    b.type_char(*c);
                    !c.is_whitespace() && l.is_new(b)
                })
                .count()
        };
        assert_eq!(typed(&mut b, "abc"), 1);
        assert_eq!(typed(&mut b, "def"), 0);
        // A paste of many lines, then a change in one of them.
        b.insert("\nx = 1\ny = 2\nz = 3");
        assert_eq!(typed(&mut b, "4"), 1);
        // A new line after a counted one; blanks alone are nothing.
        b.insert("\n");
        assert_eq!(typed(&mut b, "  "), 0);
        assert_eq!(typed(&mut b, "ж🙂"), 1);
        // Lines above do not make a counted line new.
        let caret = b.primary().head;
        b.set_caret(0, false);
        b.insert("top\n\n");
        b.set_caret(caret + 5, false);
        assert_eq!(typed(&mut b, "k"), 0);
    }

    #[test]
    fn the_file_adds_up_and_forgets_old_days() {
        let dir = std::env::temp_dir().join(format!("litebrisk-my-day-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("my-day.json");
        let one = Stats { lines: 1, tests: 2, commits: 3, time_ms: 4 };
        add_to(&p, &Days::from([(20_000, one)])).unwrap();
        add_to(&p, &Days::from([(20_000, one), (20_001, one)])).unwrap();
        let days = load(&p).unwrap();
        assert_eq!(days[&20_000], Stats { lines: 2, tests: 4, commits: 6, time_ms: 8 });
        assert_eq!(days[&20_001], one);
        add_to(&p, &(20_002..20_002 + KEEP_DAYS as i64).map(|d| (d, one)).collect()).unwrap();
        let days = load(&p).unwrap();
        assert_eq!((days.len(), days.contains_key(&20_000)), (KEEP_DAYS, false));
        std::fs::write(&p, "broken").unwrap();
        assert!(load(&p).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
