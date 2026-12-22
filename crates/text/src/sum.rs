//! The sum of a selection that consists of numbers (the status bar).

/// Digits kept after the decimal point.
const MAX_SCALE: u32 = 18;

/// The exact sum of the numbers in `parts` (one per selection), separated by white space, `;`
/// or `,`. None when there are fewer than two, when anything else is among them, or when a
/// comma can be read in two ways ("1,234" is a number or two): no sum is better than a wrong one.
pub fn sum<'a>(parts: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut numbers = 0usize;
    let (mut total, mut scale) = (0i128, 0u32);
    let mut add = |token: &str| -> Option<()> {
        let (value, s) = decimal(token)?;
        let to = scale.max(s);
        total = rescale(total, scale, to)?.checked_add(rescale(value, s, to)?)?;
        scale = to;
        numbers += 1;
        Some(())
    };
    for token in parts.into_iter().flat_map(|p| p.split(|c: char| c.is_whitespace() || c == ';')) {
        // "1, 2, 3": the comma before a space only separates.
        let token = token.strip_suffix(',').unwrap_or(token);
        if token.is_empty() {
            continue;
        }
        if !token.contains(',') {
            add(token)?;
        } else if let Some(plain) = grouped(token) {
            add(&plain)?;
        } else if token.matches(',').count() > 1 && !is_grouping(token) {
            token.split(',').try_for_each(&mut add)?;
        } else {
            return None;
        }
    }
    (numbers > 1).then(|| show(total, scale))
}

/// Whether the commas are where thousands separators would be: "1,234,567".
fn is_grouping(token: &str) -> bool {
    let mut groups = token.trim_start_matches(['+', '-']).split(',');
    let digits = |g: &str| g.bytes().all(|b| b.is_ascii_digit());
    groups.next().is_some_and(|g| (1..=3).contains(&g.len()) && digits(g)) && groups.all(|g| g.len() == 3 && digits(g))
}

/// "1,234.50" without its thousands separators: the decimal point tells what the commas are.
fn grouped(token: &str) -> Option<String> {
    let (whole, fraction) = token.split_once('.')?;
    (is_grouping(whole) && !fraction.contains(',')).then(|| token.replace(',', ""))
}

/// A decimal number as (digits, how many of them are after the point).
fn decimal(token: &str) -> Option<(i128, u32)> {
    let (negative, digits) = match token.strip_prefix(['-', '\u{2212}']) {
        Some(d) => (true, d),
        None => (false, token.strip_prefix('+').unwrap_or(token)),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    // An underscore only between digits: 1_000.
    let spaced = |s: &str| s.starts_with('_') || s.ends_with('_') || s.contains("__");
    if whole.len() + fraction.len() == 0 || spaced(whole) || spaced(fraction) {
        return None;
    }
    let (mut value, mut scale) = (0i128, 0u32);
    for (part, after_point) in [(whole, false), (fraction, true)] {
        for c in part.chars().filter(|&c| c != '_') {
            value = value.checked_mul(10)?.checked_add(c.to_digit(10)? as i128)?;
            scale += after_point as u32;
        }
    }
    (scale <= MAX_SCALE).then_some((if negative { -value } else { value }, scale))
}

fn rescale(value: i128, from: u32, to: u32) -> Option<i128> {
    value.checked_mul(10i128.checked_pow(to - from)?)
}

fn show(value: i128, scale: u32) -> String {
    let digits = format!("{:0>1$}", value.unsigned_abs(), scale as usize + 1);
    let (whole, fraction) = digits.split_at(digits.len() - scale as usize);
    let fraction = fraction.trim_end_matches('0');
    format!("{}{whole}{}{fraction}", if value < 0 { "-" } else { "" }, if fraction.is_empty() { "" } else { "." })
}

#[cfg(test)]
mod tests {
    use super::sum;

    fn one(text: &str) -> Option<String> {
        sum([text])
    }

    #[test]
    fn sums_are_exact() {
        assert_eq!(one("1 2 3").as_deref(), Some("6"));
        assert_eq!(one("0.1\n0.2\n").as_deref(), Some("0.3"));
        assert_eq!(one("1.50; 2.50").as_deref(), Some("4"));
        assert_eq!(one("-5\t+2.25").as_deref(), Some("-2.75"));
        assert_eq!(one("0.5 -1").as_deref(), Some("-0.5"));
        assert_eq!(one("1_000 .5 2.").as_deref(), Some("1002.5"));
        assert_eq!(sum(["10", "", "20", " 30 "]).as_deref(), Some("60"));
    }

    #[test]
    fn commas() {
        assert_eq!(one("1, 2, 3").as_deref(), Some("6"));
        assert_eq!(one("1,2,3").as_deref(), Some("6"));
        assert_eq!(one("1,234.50 2,000.25").as_deref(), Some("3234.75"));
        for ambiguous in ["1,234 5,678", "1,5 2,5", "100,200,300 1"] {
            assert_eq!(one(ambiguous), None, "{ambiguous}");
        }
    }

    #[test]
    fn no_sum() {
        for text in ["", "42", "1 two", "2026-12-22 1", "1.2.3 4", "1e5 2", "- 1 2", ". 1 2", "1,,2,3", "_1 2", "0x10 1", "[1, 2]"] {
            assert_eq!(one(text), None, "{text}");
        }
        assert_eq!(one(&format!("{0} {0}", "9".repeat(39))), None);
    }
}
