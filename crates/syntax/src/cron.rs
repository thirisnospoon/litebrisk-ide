//! Cron expressions in code: where they are on a line, what they mean, and when they run next.
//! Only the five classic fields; an expression with seconds, years or the `L`, `W` and `#` of
//! some libraries is left alone rather than read wrong.

use crate::Lang;
use std::path::Path;
use tree_sitter::{Node, Tree};

/// A parsed expression: a bit for every value of a field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    /// 0 is Sunday.
    weekdays: u64,
    /// With both the day of the month and the day of the week given, a day needs both (Celery)
    /// instead of either (cron).
    needs_both: bool,
}

/// An expression on a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub cron: Cron,
    /// Its times are in UTC (GitHub), not those of the machine it runs on.
    pub utc: bool,
}

/// A minute of the calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const LEAP_CYCLE_DAYS: i64 = 8 * 366;

/// The values of one field (`*/15`, `1-5`, `MON,WED`, `10/20`) as bits.
fn field(s: &str, min: u32, max: u32, names: &[&str]) -> Option<u64> {
    let value = |v: &str| -> Option<u32> {
        if !v.is_empty() && v.len() <= 2 && v.bytes().all(|c| c.is_ascii_digit()) {
            return v.parse().ok();
        }
        // Whole names are Celery's and some libraries': `monday`.
        let v = v.to_ascii_lowercase();
        let short = v.get(..3)?;
        let i = names.iter().position(|n| *n == short)?;
        let full = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];
        (v.len() == 3 || (names.len() == 7 && full[i] == v)).then_some(i as u32 + min)
    };
    let mut bits = 0;
    for part in s.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, n)) => (r, Some(n.parse::<u32>().ok().filter(|n| *n > 0)?)),
            None => (part, None),
        };
        let (from, to) = match range.split_once('-') {
            _ if range == "*" => (min, max),
            Some((a, b)) => (value(a)?, value(b)?),
            None => {
                let v = value(range)?;
                (v, if step.is_some() { max } else { v })
            }
        };
        if from < min || to > max {
            return None;
        }
        // `fri-mon` goes over the end of the week.
        let to = if from <= to { to } else if names.len() == 7 { to + 7 } else { return None };
        for v in (from..=to).step_by(step.unwrap_or(1) as usize) {
            bits |= 1 << if v > max { v - 7 } else { v };
        }
    }
    Some(bits)
}

fn all(min: u32, max: u32) -> u64 {
    (min..=max).fold(0, |b, v| b | 1 << v)
}

impl Cron {
    /// `0 9 * * 1-5`: exactly five fields.
    pub fn parse(s: &str) -> Option<Cron> {
        let f: Vec<&str> = s.split_ascii_whitespace().collect();
        let [minute, hour, day, month, weekday] = f[..] else { return None };
        Cron::of(minute, hour, day, month, weekday, false)
    }

    fn of(minute: &str, hour: &str, day: &str, month: &str, weekday: &str, needs_both: bool) -> Option<Cron> {
        // Sunday is 0 and 7.
        let w = field(weekday, 0, 7, &WEEKDAYS)?;
        Some(Cron {
            minutes: field(minute, 0, 59, &[])?,
            hours: field(hour, 0, 23, &[])?,
            days: field(day, 1, 31, &[])?,
            months: field(month, 1, 12, &MONTHS)?,
            weekdays: (w | w >> 7 & 1) & 0x7f,
            // A field that begins with a star does not count as given.
            needs_both: needs_both || day.starts_with('*') || weekday.starts_with('*'),
        })
    }

    /// `@daily` and the others of a crontab; `@reboot` has no time.
    fn named(s: &str) -> Option<Cron> {
        Cron::parse(match s {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            _ => return None,
        })
    }

    pub fn minutes(&self) -> Vec<u32> {
        bits(self.minutes)
    }

    pub fn hours(&self) -> Vec<u32> {
        bits(self.hours)
    }

    /// The days of the month, or `None` for all of them.
    pub fn days(&self) -> Option<Vec<u32>> {
        (self.days != all(1, 31)).then(|| bits(self.days))
    }

    pub fn months(&self) -> Option<Vec<u32>> {
        (self.months != all(1, 12)).then(|| bits(self.months))
    }

    /// 0 is Sunday; `None` for the whole week.
    pub fn weekdays(&self) -> Option<Vec<u32>> {
        (self.weekdays != all(0, 6)).then(|| bits(self.weekdays))
    }

    /// Whether a day has to be both one of `days` and one of `weekdays`.
    pub fn needs_both(&self) -> bool {
        self.needs_both
    }

    /// The first run after `now` (seconds of the zone's own clock since 1970), or `None` when
    /// there is no such day (30 February).
    pub fn next(&self, now: i64) -> Option<Moment> {
        let from = now.div_euclid(60) + 1;
        let today = from.div_euclid(24 * 60);
        for day in today..today + LEAP_CYCLE_DAYS {
            let (year, month, dom) = civil(day);
            let on_day = self.days >> dom & 1 == 1;
            // 1970-01-01 was a Thursday.
            let on_weekday = self.weekdays >> (day + 4).rem_euclid(7) & 1 == 1;
            let runs = if self.needs_both { on_day && on_weekday } else { on_day || on_weekday };
            if self.months >> month & 1 == 0 || !runs {
                continue;
            }
            let start = if day == today { from.rem_euclid(24 * 60) as u32 } else { 0 };
            let time = (start..24 * 60).find(|t| self.hours >> (t / 60) & 1 == 1 && self.minutes >> (t % 60) & 1 == 1);
            if let Some(t) = time {
                return Some(Moment { year, month, day: dom, hour: t / 60, minute: t % 60 });
            }
        }
        None
    }
}

fn bits(b: u64) -> Vec<u32> {
    (0..64).filter(|i| b >> i & 1 == 1).collect()
}

/// Year, month and day of day `z` since 1970-01-01.
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month as u32, (doy - (153 * mp + 2) / 5 + 1) as u32)
}

impl Moment {
    /// Seconds since 1970 on the same clock.
    pub fn seconds(self) -> i64 {
        let y = self.year - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let doy = (153 * (i64::from(self.month) + if self.month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(self.day) - 1;
        let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
        days * 86_400 + i64::from(self.hour) * 3600 + i64::from(self.minute) * 60
    }

    pub fn from_seconds(s: i64) -> Moment {
        let (year, month, day) = civil(s.div_euclid(86_400));
        let t = s.rem_euclid(86_400) as u32;
        Moment { year, month, day, hour: t / 3600, minute: t % 3600 / 60 }
    }
}

/// Where a file's cron expressions are looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A crontab: at the start of every line.
    Crontab,
    /// A GitHub workflow: `cron:`, in UTC.
    Workflow,
    /// In strings after a word about schedules.
    Code,
}

impl Place {
    pub fn of(path: &Path, lang: Option<Lang>) -> Option<Place> {
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        let dir = |n: usize| path.ancestors().nth(n).and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or_default();
        if name == "crontab" || name.ends_with(".crontab") || name.ends_with(".cron") || dir(1) == "cron.d" {
            return Some(Place::Crontab);
        }
        match lang? {
            Lang::Yaml if dir(1) == "workflows" && dir(2) == ".github" => Some(Place::Workflow),
            Lang::Markdown | Lang::Html | Lang::Css => None,
            _ => Some(Place::Code),
        }
    }
}

/// The first cron expression on the line that starts at byte `start` of the text.
pub fn on_line(place: Place, tree: Option<&Tree>, text: &str, line: &str, start: usize) -> Option<Found> {
    let line = line.trim_end();
    if line.len() > 1000 {
        return None;
    }
    if place == Place::Crontab {
        let l = line.trim_start();
        let cron = if l.starts_with('@') {
            Cron::named(l.split_ascii_whitespace().next()?)?
        } else {
            // A sixth word: the command. Without one the line is not finished.
            let end = l.split_ascii_whitespace().nth(5)?.as_ptr() as usize - l.as_ptr() as usize;
            Cron::parse(&l[..end])?
        };
        return Some(Found { cron, utc: false });
    }
    let lower = line.to_ascii_lowercase();
    if !lower.contains("cron") && !lower.contains("schedule") {
        return None;
    }
    let node = |at: usize| tree.and_then(|t| t.root_node().descendant_for_byte_range(start + at, start + at));
    let comment = |at: usize| node(at).is_some_and(|n| std::iter::successors(Some(n), |n| n.parent()).any(|n| n.kind().ends_with("comment")));
    let found = |cron| Some(Found { cron, utc: place == Place::Workflow });
    if let Some(at) = find_word(&lower, "crontab(") {
        let call = node(at).and_then(|n| std::iter::successors(Some(n), |n| n.parent()).find(|n| n.kind() == "call"));
        if let Some(cron) = call.filter(|_| !comment(at)).and_then(|c| celery(c, text)) {
            return found(cron);
        }
    }
    // Strings after the word, and in YAML a plain value too.
    let word = ["cron", "schedule"].iter().filter_map(|w| lower.find(w)).min()?;
    // Past the word, and the quote after it when it is a key.
    let mut rest = word + line[word..].find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')).unwrap_or(line.len() - word);
    if line[rest..].starts_with(['"', '\'']) {
        rest += 1;
    }
    while let Some(open) = line[rest..].find(['"', '\'']).map(|i| i + rest) {
        let quote = &line[open..open + 1];
        let Some(close) = line[open + 1..].find(quote).map(|i| i + open + 1) else { break };
        if let Some(cron) = Cron::parse(&line[open + 1..close]).filter(|_| !comment(open + 1)) {
            return found(cron);
        }
        rest = close + 1;
    }
    let (key, value) = line.split_once(": ").filter(|_| tree.is_some_and(|t| t.root_node().kind() == "stream"))?;
    let key_lower = key.to_ascii_lowercase();
    if !(key_lower.contains("cron") || key_lower.contains("schedule")) || comment(key.len() + 2) {
        return None;
    }
    found(Cron::parse(value.split(" #").next()?)?)
}

/// `word` where a name begins.
fn find_word(line: &str, word: &str) -> Option<usize> {
    line.match_indices(word).map(|(i, _)| i).find(|&i| !line[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_'))
}

/// Celery's `crontab(minute=0, hour='*/3', day_of_week='mon-fri')`. `None` when an argument is
/// not written out, or stands where its meaning depends on the version.
fn celery(call: Node, text: &str) -> Option<Cron> {
    let mut f = ["*"; 5].map(String::from);
    let args = call.child_by_field_name("arguments")?;
    let mut w = args.walk();
    for (i, a) in args.named_children(&mut w).filter(|a| a.kind() != "comment").enumerate() {
        let (at, value) = if a.kind() == "keyword_argument" {
            let at = match text.get(a.child_by_field_name("name")?.byte_range())? {
                "minute" => 0,
                "hour" => 1,
                "day_of_month" => 2,
                "month_of_year" => 3,
                "day_of_week" => 4,
                _ => return None,
            };
            (at, a.child_by_field_name("value")?)
        } else {
            (Some(i).filter(|i| *i < 2)?, a)
        };
        let v = text.get(value.byte_range())?;
        f[at] = match value.kind() {
            "integer" => v.to_string(),
            "string" => v.trim_matches(['"', '\'']).split_ascii_whitespace().collect(),
            _ => return None,
        };
    }
    Cron::of(&f[0], &f[1], &f[2], &f[3], &f[4], true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(s: &str, now: (i64, u32, u32, u32, u32)) -> String {
        let (year, month, day, hour, minute) = now;
        let now = Moment { year, month, day, hour, minute }.seconds();
        match Cron::parse(s).unwrap().next(now) {
            Some(m) => format!("{:04}-{:02}-{:02} {:02}:{:02}", m.year, m.month, m.day, m.hour, m.minute),
            None => "never".into(),
        }
    }

    #[test]
    fn next_runs() {
        // 2026-12-22 is a Tuesday.
        let now = (2026, 12, 22, 9, 0);
        assert_eq!(next("0 9 * * *", now), "2026-12-23 09:00", "the minute that runs now is over");
        assert_eq!(next("*/15 * * * *", now), "2026-12-22 09:15");
        assert_eq!(next("0 9 * * 1-5", (2026, 12, 25, 9, 1)), "2026-12-28 09:00");
        assert_eq!(next("0 0 1 1 *", now), "2027-01-01 00:00");
        assert_eq!(next("0 0 29 2 *", now), "2028-02-29 00:00");
        assert_eq!(next("0 0 30 2 *", now), "never");
        assert_eq!(next("59 23 31 12 *", (2026, 12, 31, 23, 59)), "2027-12-31 23:59");
        // Either of the days, as cron does it; with a star in one of them, only the other counts.
        assert_eq!(next("0 0 1 * MON", now), "2026-12-28 00:00");
        assert_eq!(next("0 0 */2 * 1", now), "2027-01-11 00:00");
        assert_eq!(next("0 0 * * 7", now), "2026-12-27 00:00");
    }

    #[test]
    fn fields() {
        assert_eq!(Cron::parse("5/20 0 * * *").unwrap().minutes(), [5, 25, 45]);
        assert_eq!(Cron::parse("0 8-18/5 1,15 JAN-mar fri-mon").map(|c| (c.hours(), c.days(), c.months(), c.weekdays())), Some((vec![8, 13, 18], Some(vec![1, 15]), Some(vec![1, 2, 3]), Some(vec![0, 1, 5, 6]))));
        for bad in ["", "* * * *", "* * * * * *", "60 * * * *", "* 24 * * *", "* * 0 * *", "* * * 13 *", "* * * * 8", "a b c d e", "*/0 * * * *", "5-1 * * * *", "* * L * *", "1, * * * *", "* * * * 5#2", "ж * * * *"] {
            assert_eq!(Cron::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn dates_round_trip() {
        for s in [0, 951_782_400, 1_766_361_600, -86_400, 4_102_444_740] {
            assert_eq!(Moment::from_seconds(s).seconds(), s);
        }
    }

    fn lines(path: &str, text: &str) -> Vec<usize> {
        let lang = Lang::from_path(Path::new(path));
        let place = Place::of(Path::new(path), lang).unwrap();
        let tree = lang.and_then(|l| crate::parse_full(l, text, None));
        let mut at = 0;
        let mut out = Vec::new();
        for (i, l) in text.split_inclusive('\n').enumerate() {
            if on_line(place, tree.as_ref(), text, l, at).is_some() {
                out.push(i);
            }
            at += l.len();
        }
        out
    }

    #[test]
    fn places() {
        assert_eq!(lines("/etc/cron.d/backup", "# 0 9 * * * no\nMAILTO=me\n0 9 * * 1-5 root run\r\n@daily root run\n@reboot x\n0 9 * * *\n"), [2, 3]);
        assert_eq!(lines("/p/.github/workflows/ci.yml", "on:\n  schedule:\n    - cron: '0 9 * * 1-5'\r\n    # - cron: '0 9 * * 1-5'\n    - cron: 0 9 * * * # daily\nname: '1 2 3 4 5'\n"), [2, 4]);
        assert_eq!(lines("/p/job.yaml", "spec:\n  schedule: \"*/5 * * * *\"\n  other: \"*/5 * * * *\"\n"), [1]);
        assert_eq!(lines("/p/a.py", "x = '1 2 3 4 5'\nCronTrigger.from_crontab('0 9 * * *')\n# cron '0 9 * * *'\nDAG(schedule=\"0 9 * * *\")\ncron = f'{m} 9 * * *'\n"), [1, 3]);
        assert_eq!(lines("/p/vercel.json", "{\"crons\": [{\"path\": \"/x\", \"schedule\": \"0 5 * * *\"}]}"), [0]);
    }

    #[test]
    fn celery_calls() {
        let of = |s: &str| {
            let tree = crate::parse_full(Lang::Python, s, None).unwrap();
            on_line(Place::Code, Some(&tree), s, s.lines().next().unwrap(), 0).map(|f| f.cron)
        };
        let both = Cron::of("30", "7", "*", "*", "1", true);
        assert_eq!(of("s = crontab(hour=7, minute=30, day_of_week=1)"), both);
        assert_eq!(of("s = crontab(\n    hour=7,\n    minute=30,  # half\n    day_of_week='monday',\n)"), both);
        assert_eq!(of("crontab()").map(|c| c.minutes().len()), Some(60));
        assert_eq!(of("crontab(0, 5)").map(|c| c.hours()), Some(vec![5]));
        assert_eq!(of("crontab(minute=M)"), None);
        assert_eq!(of("crontab(0, 5, 1)"), None, "the third one changed its meaning");
        assert_eq!(of("my_crontab(0, 5)"), None);
        // Celery needs both days.
        let c = of("crontab(0, 0, day_of_month='13', day_of_week='fri')").unwrap();
        assert_eq!(c.next(Moment { year: 2026, month: 12, day: 22, hour: 0, minute: 0 }.seconds()).map(|m| (m.year, m.month, m.day)), Some((2027, 8, 13)));
    }
}
