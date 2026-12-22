//! "3 days ago" for a Unix time.

use i18n::{mark, tr, trf};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const MONTH: i64 = 30 * DAY;
const YEAR: i64 = 365 * DAY;

/// How long ago the Unix time `t` was. A time in the future (another machine's clock) is now.
pub fn ago(t: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    ago_at(t, now)
}

fn ago_at(t: i64, now: i64) -> String {
    let s = now.saturating_sub(t).max(0);
    let (n, one, many) = match s {
        0..MINUTE => return tr("just now").into(),
        MINUTE..HOUR => (s / MINUTE, tr("1 minute ago"), mark("{n} minutes ago")),
        HOUR..DAY => (s / HOUR, tr("1 hour ago"), mark("{n} hours ago")),
        DAY..MONTH => (s / DAY, tr("1 day ago"), mark("{n} days ago")),
        MONTH..YEAR => (s / MONTH, tr("1 month ago"), mark("{n} months ago")),
        _ => (s / YEAR, tr("1 year ago"), mark("{n} years ago")),
    };
    if n == 1 {
        one.into()
    } else {
        trf(many, &[("n", &n.to_string())])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        let now = 1_800_000_000;
        for (s, shown) in [
            (-5, "just now"),
            (59, "just now"),
            (60, "1 minute ago"),
            (59 * MINUTE, "59 minutes ago"),
            (HOUR, "1 hour ago"),
            (47 * HOUR, "1 day ago"),
            (3 * DAY, "3 days ago"),
            (45 * DAY, "1 month ago"),
            (364 * DAY, "12 months ago"),
            (800 * DAY, "2 years ago"),
        ] {
            assert_eq!(ago_at(now - s, now), shown);
        }
    }
}
