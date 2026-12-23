//! Whole-line operations (Edit › Lines): sorting, removing duplicates or blank lines,
//! trimming, reversing, shuffling and keeping or deleting the lines that match a query.
//!
//! They work on a piece of text made of whole lines and return the new text; the caller
//! applies it as one edit. Line endings follow the text (`\r\n` when its first line ends
//! with one), and a final line break stays where it was. Pure functions with no buffer
//! access, so they can run on a background thread.

use std::cmp::Ordering;
use std::collections::HashSet;

/// One Lines operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineOp {
    SortAscending,
    SortDescending,
    /// Ascending, ignoring case.
    SortCaseInsensitive,
    /// By the number the line starts with (after spaces); lines without one go last.
    SortNumeric,
    /// Shortest first; lines of the same length keep their order.
    SortByLength,
    /// Sorted ascending, each line once.
    RemoveDuplicatesSorted,
    /// The first of each set of equal lines stays where it is.
    RemoveDuplicates,
    /// Lines that are empty or only whitespace.
    RemoveEmpty,
    TrimTrailing,
    Reverse,
    /// In random order, from this seed.
    Shuffle(u64),
    /// Only the lines the predicate accepts stay.
    KeepMatching,
    /// The lines the predicate accepts go.
    DeleteMatching,
}

/// `text` with `op` applied to its lines. `matches` is used by Keep / Delete Matching (a
/// line without its line break); without it they change nothing.
pub fn apply(text: &str, op: LineOp, matches: Option<&dyn Fn(&str) -> bool>) -> String {
    let mut out = String::with_capacity(text.len());
    run(text, op, matches, &|_| true, &mut |t| out.push_str(t));
    out
}

/// Lines handled between two questions whether to go on.
const BATCH: usize = if cfg!(test) { 1 << 10 } else { 1 << 16 };
/// Lines sorted at once, in some 0.3 s: more than an ordinary file has, and those are sorted
/// fastest as a whole.
const PIECE: usize = if cfg!(test) { 1 << 12 } else { 1 << 19 };

/// [`apply`] for a text of any size: the result goes to `out` piece by piece. `going` gets the
/// share done (0 to 1) and says whether to go on; false when it was told to stop, and then
/// what was written so far is worth nothing.
pub fn run(text: &str, op: LineOp, matches: Option<&dyn Fn(&str) -> bool>, going: &dyn Fn(f32) -> bool, out: &mut dyn FnMut(&str)) -> bool {
    let (body, tail) = match text.strip_suffix('\n') {
        Some(b) => (b, if b.ends_with('\r') { "\r\n" } else { "\n" }),
        None => (text, ""),
    };
    let body = if tail == "\r\n" { &body[..body.len() - 1] } else { body };
    let crlf = tail == "\r\n" || body.split('\n').next().is_some_and(|l| l.ends_with('\r'));
    // The exact number: growing a list of millions of lines would copy it, twice as large.
    let mut lines: Vec<&str> = Vec::with_capacity(body.bytes().filter(|&b| b == b'\n').count() + 1);
    lines.extend(body.split('\n').map(|l| if crlf { l.strip_suffix('\r').unwrap_or(l) } else { l }));
    let working = |share: f32| going(0.1 + 0.7 * share);
    let done = match op {
        LineOp::SortAscending => sort(&mut lines, false, |a, b| a.cmp(b), &working),
        LineOp::SortDescending => sort(&mut lines, false, |a, b| b.cmp(a), &working),
        LineOp::SortCaseInsensitive => {
            // The lower-case key once per line, copied only for lines that have capitals.
            fn lower(l: &str) -> std::borrow::Cow<'_, str> {
                if l.is_ascii() && !l.bytes().any(|c| c.is_ascii_uppercase()) {
                    std::borrow::Cow::Borrowed(l)
                } else {
                    std::borrow::Cow::Owned(l.to_lowercase())
                }
            }
            // Its first bytes stand beside it: most pairs are told apart without reading the lines.
            fn key(l: &str) -> (u64, std::borrow::Cow<'_, str>) {
                let l = lower(l);
                let mut head = [0; 8];
                let n = l.len().min(8);
                head[..n].copy_from_slice(&l.as_bytes()[..n]);
                (u64::from_be_bytes(head), l)
            }
            sort_by_key(&mut lines, false, key, |a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)), &working)
        }
        // Each line's number is parsed once; lines without one go last, in their order.
        LineOp::SortNumeric => sort_by_key(
            &mut lines,
            true,
            leading_number,
            |a, b| match (a.0, b.0) {
                (Some(x), Some(y)) => x.total_cmp(&y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
            &working,
        ),
        LineOp::SortByLength => sort_by_key(&mut lines, true, |l| l.chars().count(), |a, b| a.0.cmp(&b.0), &working),
        LineOp::RemoveDuplicatesSorted => {
            let done = sort(&mut lines, false, |a, b| a.cmp(b), &working);
            lines.dedup();
            done
        }
        LineOp::RemoveDuplicates => {
            let mut seen = HashSet::with_capacity(lines.len());
            keep(&mut lines, |l| seen.insert(l), &working)
        }
        LineOp::RemoveEmpty => keep(&mut lines, |l| !l.trim().is_empty(), &working),
        LineOp::TrimTrailing => {
            lines.iter_mut().for_each(|l| *l = l.trim_end());
            true
        }
        LineOp::Reverse => {
            lines.reverse();
            true
        }
        LineOp::Shuffle(seed) => {
            shuffle(&mut lines, seed);
            true
        }
        LineOp::KeepMatching => matches.is_none_or(|m| keep(&mut lines, m, &working)),
        LineOp::DeleteMatching => matches.is_none_or(|m| keep(&mut lines, |l| !m(l), &working)),
    };
    if !done {
        return false;
    }
    let eol = if crlf { "\r\n" } else { "\n" };
    for (i, l) in lines.iter().enumerate() {
        if i % BATCH == 0 && !going(0.8 + 0.2 * i as f32 / lines.len() as f32) {
            return false;
        }
        if i > 0 {
            out(eol);
        }
        out(l);
    }
    // Everything removed: no line left to end.
    if !lines.is_empty() {
        out(tail);
    }
    true
}

/// A sort that can be stopped: pieces first, then neighbours together. The standard sort finds
/// the two sorted halves by itself and only merges them. `stable` is for an order that puts
/// different lines level; without it the pieces go faster.
fn sort<T>(v: &mut [T], stable: bool, cmp: impl Fn(&T, &T) -> Ordering, going: &dyn Fn(f32) -> bool) -> bool {
    let merges = v.len().div_ceil(PIECE).next_power_of_two().trailing_zeros();
    let mut size = PIECE;
    for pass in 0..=merges {
        let pieces = v.len().div_ceil(size);
        for (i, piece) in v.chunks_mut(size).enumerate() {
            if !going((pass as f32 + i as f32 / pieces as f32) / (merges + 1) as f32) {
                return false;
            }
            if pass == 0 && !stable {
                piece.sort_unstable_by(&cmp);
            } else {
                piece.sort_by(&cmp);
            }
        }
        size *= 2;
    }
    true
}

/// [`sort`] by something found out about each line once.
fn sort_by_key<'a, K>(
    lines: &mut [&'a str],
    stable: bool,
    key: impl Fn(&'a str) -> K,
    cmp: impl Fn(&(K, &'a str), &(K, &'a str)) -> Ordering,
    going: &dyn Fn(f32) -> bool,
) -> bool {
    let mut keyed: Vec<(K, &str)> = lines.iter().map(|l| (key(l), *l)).collect();
    let done = sort(&mut keyed, stable, cmp, going);
    for (l, k) in lines.iter_mut().zip(keyed) {
        *l = k.1;
    }
    done
}

/// Drops the lines `wanted` refuses.
fn keep<'a>(lines: &mut Vec<&'a str>, mut wanted: impl FnMut(&'a str) -> bool, going: &dyn Fn(f32) -> bool) -> bool {
    let (mut i, mut on, all) = (0, true, lines.len() as f32);
    lines.retain(|l| {
        if on && i % BATCH == 0 {
            on = going(i as f32 / all);
        }
        i += 1;
        on && wanted(l)
    });
    on
}

/// The number at the start of a line (after spaces): `-12`, `3.5`, `1e3`.
fn leading_number(line: &str) -> Option<f64> {
    let s = line.trim_start();
    let b = s.as_bytes();
    let mut end = 0;
    if end < b.len() && (b[end] == b'-' || b[end] == b'+') {
        end += 1;
    }
    let digits = end;
    while end < b.len() && (b[end].is_ascii_digit() || b[end] == b'.') {
        end += 1;
    }
    if end == digits {
        return None;
    }
    if end < b.len() && (b[end] == b'e' || b[end] == b'E') {
        let mut e = end + 1;
        if e < b.len() && (b[e] == b'-' || b[e] == b'+') {
            e += 1;
        }
        if e < b.len() && b[e].is_ascii_digit() {
            while e < b.len() && b[e].is_ascii_digit() {
                e += 1;
            }
            end = e;
        }
    }
    s[..end].parse().ok()
}

/// Fisher-Yates with a xorshift generator (no dependency for a random order).
fn shuffle<T>(v: &mut [T], seed: u64) {
    let mut x = seed | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &str, op: LineOp) -> String {
        apply(t, op, None)
    }

    #[test]
    fn sorts() {
        assert_eq!(run("b\na\nC\n", LineOp::SortAscending), "C\na\nb\n");
        assert_eq!(run("b\na\nC", LineOp::SortDescending), "b\na\nC");
        assert_eq!(run("b\na\nC\n", LineOp::SortCaseInsensitive), "a\nb\nC\n");
        // Alike in their first bytes, shorter than those, and not ASCII.
        assert_eq!(run("Longline 2\nlongline 10\nLong\nlongline\nÄb\nä\n\n", LineOp::SortCaseInsensitive), "\nLong\nlongline\nlongline 10\nLongline 2\nä\nÄb\n");
        assert_eq!(run("10 x\n9\nfoo\n-1.5\n1e2\n", LineOp::SortNumeric), "-1.5\n9\n10 x\n1e2\nfoo\n");
        assert_eq!(run("ccc\na\nbb\nd\n", LineOp::SortByLength), "a\nd\nbb\nccc\n");
    }

    #[test]
    fn duplicates_and_blanks() {
        assert_eq!(run("b\na\nb\na\n", LineOp::RemoveDuplicates), "b\na\n");
        assert_eq!(run("b\na\nb\na\n", LineOp::RemoveDuplicatesSorted), "a\nb\n");
        assert_eq!(run("a\n\n  \nb\n", LineOp::RemoveEmpty), "a\nb\n");
        assert_eq!(run("\n\n", LineOp::RemoveEmpty), "");
        assert_eq!(run("a  \nb\t\n", LineOp::TrimTrailing), "a\nb\n");
    }

    #[test]
    fn crlf_reverse_shuffle_matching() {
        assert_eq!(run("a\r\nb\r\nc\r\n", LineOp::Reverse), "c\r\nb\r\na\r\n");
        assert_eq!(run("a\r\nb", LineOp::Reverse), "b\r\na");
        let s = run("1\n2\n3\n4\n5\n", LineOp::Shuffle(7));
        let mut l: Vec<&str> = s.lines().collect();
        l.sort();
        assert_eq!(l, ["1", "2", "3", "4", "5"]);
        let m = |l: &str| l.contains("x");
        assert_eq!(apply("ax\nb\ncx\n", LineOp::KeepMatching, Some(&m)), "ax\ncx\n");
        assert_eq!(apply("ax\nb\ncx\n", LineOp::DeleteMatching, Some(&m)), "b\n");
    }

    #[test]
    fn many_pieces_sort_as_one_and_can_be_stopped() {
        // Several pieces, the last one short; equal numbers keep their order.
        let n = PIECE * 5 + 123;
        let text: String = (0..n).map(|i| format!("{} {i}\n", i.wrapping_mul(7919) % 1000)).collect();
        let mut want: Vec<&str> = text.lines().collect();
        want.sort_by_key(|l| l.split(' ').next().and_then(|x| x.parse::<u32>().ok()));
        assert!(run(&text, LineOp::SortNumeric).lines().eq(want.iter().copied()));
        want.sort_unstable();
        assert!(run(&text, LineOp::SortAscending).lines().eq(want.iter().copied()));
        want.reverse();
        assert!(run(&text, LineOp::SortDescending).lines().eq(want.iter().copied()));

        let shares = std::cell::RefCell::new(Vec::new());
        for stop_at in [0.0, 0.3, 0.85, 2.0] {
            let going = |share: f32| {
                shares.borrow_mut().push(share);
                share < stop_at
            };
            for op in [LineOp::SortAscending, LineOp::SortCaseInsensitive, LineOp::RemoveDuplicates, LineOp::RemoveEmpty] {
                assert_eq!(super::run(&text, op, None, &going, &mut |_| ()), stop_at > 1.0, "{op:?} {stop_at}");
            }
        }
        assert!(shares.borrow().iter().all(|s| (0.0..=1.0).contains(s)));
    }
}
