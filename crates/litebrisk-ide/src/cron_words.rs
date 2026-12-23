//! A cron expression in words (`at 09:00, Monday to Friday`) and its next run, for the hints in
//! the editor. The parts are whole phrases, so that a translation can say them its own way.

use i18n::{tr, trf};
use syntax::cron::{Cron, Found, Moment};

/// Longer lists end with "…".
const MAX_LISTED: usize = 6;

fn list(items: impl ExactSizeIterator<Item = String>) -> String {
    let more = items.len() > MAX_LISTED;
    let mut s = items.take(MAX_LISTED).collect::<Vec<_>>().join(", ");
    if more {
        s.push_str(", …");
    }
    s
}

/// The step of `0, n, 2n, …` up to `max`.
fn step(v: &[u32], max: u32) -> Option<u32> {
    let n = *v.get(1)?;
    (v[0] == 0 && v.windows(2).all(|w| w[1] - w[0] == n) && v[v.len() - 1] + n >= max).then_some(n)
}

/// The ends of three or more values in a row.
fn row(v: &[u32]) -> Option<(u32, u32)> {
    (v.len() > 2 && v.windows(2).all(|w| w[1] == w[0] + 1)).then(|| (v[0], v[v.len() - 1]))
}

fn clock(hour: u32, minute: u32) -> String {
    format!("{hour:02}:{minute:02}")
}

fn weekday(d: u32) -> &'static str {
    match d % 7 {
        0 => tr("Sunday"),
        1 => tr("Monday"),
        2 => tr("Tuesday"),
        3 => tr("Wednesday"),
        4 => tr("Thursday"),
        5 => tr("Friday"),
        _ => tr("Saturday"),
    }
}

fn month(m: u32) -> &'static str {
    match m {
        1 => tr("January"),
        2 => tr("February"),
        3 => tr("March"),
        4 => tr("April"),
        5 => tr("May"),
        6 => tr("June"),
        7 => tr("July"),
        8 => tr("August"),
        9 => tr("September"),
        10 => tr("October"),
        11 => tr("November"),
        _ => tr("December"),
    }
}

fn times(c: &Cron) -> Vec<String> {
    let (minutes, hours) = (c.minutes(), c.hours());
    let every_hour = hours.len() == 24;
    if let [m] = minutes[..] {
        let minute = m.to_string();
        let one = match (every_hour, step(&hours, 24), row(&hours)) {
            (true, ..) if m == 0 => tr("every hour").to_string(),
            (true, ..) => trf("every hour at minute {minute}", &[("minute", &minute)]),
            (_, Some(n), _) if m == 0 => trf("every {n} hours", &[("n", &n.to_string())]),
            (_, Some(n), _) => trf("every {n} hours at minute {minute}", &[("n", &n.to_string()), ("minute", &minute)]),
            (_, _, Some((a, b))) => trf("every hour from {from} to {to}", &[("from", &clock(a, m)), ("to", &clock(b, m))]),
            _ => trf("at {times}", &[("times", &list(hours.iter().map(|h| clock(*h, m))))]),
        };
        return vec![one];
    }
    let mut out = vec![match step(&minutes, 60) {
        Some(1) => tr("every minute").to_string(),
        Some(n) => trf("every {n} minutes", &[("n", &n.to_string())]),
        None => trf("at minutes {minutes}", &[("minutes", &list(minutes.iter().map(u32::to_string)))]),
    }];
    let last = minutes[minutes.len() - 1];
    if !every_hour {
        let ends = row(&hours).or_else(|| (hours.len() == 1).then(|| (hours[0], hours[0])));
        out.push(match ends {
            Some((a, b)) => trf("from {from} to {to}", &[("from", &clock(a, minutes[0])), ("to", &clock(b, last))]),
            None => trf("in the hours {hours}", &[("hours", &list(hours.iter().map(u32::to_string)))]),
        });
    }
    out
}

fn days(c: &Cron) -> Vec<String> {
    let of_month = c.days().map(|d| match (&d[..], row(&d)) {
        ([one], _) => trf("on day {day} of the month", &[("day", &one.to_string())]),
        (_, Some((a, b))) => trf("on days {from} to {to} of the month", &[("from", &a.to_string()), ("to", &b.to_string())]),
        _ => trf("on days {days} of the month", &[("days", &list(d.iter().map(u32::to_string)))]),
    });
    let of_week = c.weekdays().map(|d| {
        // The week begins on Monday.
        let mut d: Vec<u32> = d.into_iter().map(|d| if d == 0 { 7 } else { d }).collect();
        d.sort_unstable();
        match row(&d) {
            Some((a, b)) => trf("{from} to {to}", &[("from", weekday(a)), ("to", weekday(b))]),
            None => trf("on {days}", &[("days", &list(d.iter().map(|d| weekday(*d).to_string())))]),
        }
    });
    match (of_month, of_week) {
        (Some(a), Some(b)) if !c.needs_both() => vec![trf("{days} or {weekdays}", &[("days", &a), ("weekdays", &b)])],
        (a, b) => a.into_iter().chain(b).collect(),
    }
}

/// "at 09:00, Monday to Friday".
pub fn describe(f: &Found) -> String {
    let c = &f.cron;
    let mut parts = times(c);
    let days = days(c);
    let months = c.months().map(|m| match row(&m) {
        Some((a, b)) => trf("{from} to {to}", &[("from", month(a)), ("to", month(b))]),
        None => trf("in {months}", &[("months", &list(m.iter().map(|m| month(*m).to_string())))]),
    });
    if days.is_empty() && months.is_none() && c.hours().len() < 24 {
        parts.push(tr("every day").into());
    }
    parts.extend(days);
    parts.extend(months);
    let s = parts.join(", ");
    if f.utc { trf("{schedule} (UTC)", &[("schedule", &s)]) } else { s }
}

fn date(m: Moment) -> String {
    format!("{:04}-{:02}-{:02} {}", m.year, m.month, m.day, clock(m.hour, m.minute))
}

/// The tooltip: the next run after `now` (seconds since 1970, UTC) on a clock `offset` seconds
/// ahead of UTC.
pub fn next_run(f: &Found, now: i64, offset: i64) -> String {
    let zone = if f.utc { 0 } else { offset };
    let Some(m) = f.cron.next(now + zone) else { return tr("Never runs: there is no such day").into() };
    if f.utc && offset != 0 {
        let here = Moment::from_seconds(m.seconds() + offset);
        return trf("Next run: {time} UTC, {local} here", &[("time", &date(m)), ("local", &date(here))]);
    }
    trf("Next run: {time}", &[("time", &date(m))])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(s: &str) -> String {
        describe(&Found { cron: Cron::parse(s).unwrap(), utc: false })
    }

    #[test]
    fn words() {
        for (cron, words) in [
            ("* * * * *", "every minute"),
            ("*/5 * * * *", "every 5 minutes"),
            ("0 * * * *", "every hour"),
            ("15 * * * *", "every hour at minute 15"),
            ("0 */6 * * *", "every 6 hours, every day"),
            ("30 */6 * * *", "every 6 hours at minute 30, every day"),
            ("0 9 * * *", "at 09:00, every day"),
            ("0 9 * * 1-5", "at 09:00, Monday to Friday"),
            ("30 8,17 * * 6,0", "at 08:30, 17:30, on Saturday, Sunday"),
            ("0 9-17 * * *", "every hour from 09:00 to 17:00, every day"),
            ("*/10 9-17 * * 1-5", "every 10 minutes, from 09:00 to 17:50, Monday to Friday"),
            ("* 3 * * *", "every minute, from 03:00 to 03:59, every day"),
            ("1,2 1,5 * * *", "at minutes 1, 2, in the hours 1, 5, every day"),
            ("0 0 1 * *", "at 00:00, on day 1 of the month"),
            ("0 0 1-7 * 1", "at 00:00, on days 1 to 7 of the month or on Monday"),
            ("0 0 1,15 1,7 *", "at 00:00, on days 1, 15 of the month, in January, July"),
            ("0 0 * 6-8 *", "at 00:00, June to August"),
            ("0 1,3,4,6,7,9,10 * * *", "at 01:00, 03:00, 04:00, 06:00, 07:00, 09:00, …, every day"),
        ] {
            assert_eq!(say(cron), words, "{cron}");
        }
    }

    #[test]
    fn next() {
        let now = Moment { year: 2026, month: 12, day: 22, hour: 10, minute: 0 }.seconds();
        let f = |s: &str, utc| Found { cron: Cron::parse(s).unwrap(), utc };
        assert_eq!(next_run(&f("0 9 * * *", false), now, 7200), "Next run: 2026-12-23 09:00");
        assert_eq!(next_run(&f("0 23 * * *", true), now, 7200), "Next run: 2026-12-22 23:00 UTC, 2026-12-23 01:00 here");
        assert_eq!(next_run(&f("0 23 * * *", true), now, 0), "Next run: 2026-12-22 23:00");
        assert_eq!(next_run(&f("0 0 31 2 *", false), now, 0), "Never runs: there is no such day");
        assert_eq!(describe(&f("0 9 * * *", true)), "at 09:00, every day (UTC)");
    }
}
