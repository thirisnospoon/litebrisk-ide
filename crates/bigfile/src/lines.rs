//! Edit › Lines (`text::lines`) over a rope: whole lines of it sorted, filtered or turned round
//! in the background, as one new rope that shares the rest of the text.

use crate::find::Builder;
use crate::Job;
use search::Query;
use std::ops::Range;
use text::lines::{self, LineOp};
use text::{RopeSlice, TextRope};

/// The most memory an operation may take besides the text itself and its undo step.
pub const MAX_MEMORY: usize = 2 << 30;

#[derive(Debug, PartialEq, Eq)]
pub enum Failed {
    Cancelled,
    /// It would take this much memory, over [`MAX_MEMORY`].
    TooLarge(usize),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Changed {
    pub rope: TextRope,
    /// Where the lines are now.
    pub range: Range<usize>,
    /// How many lines there were, and are.
    pub before: usize,
    pub after: usize,
}

fn count(s: RopeSlice) -> usize {
    let open = s.len_bytes() > 0 && s.byte(s.len_bytes() - 1) != b'\n';
    s.len_lines() - 1 + usize::from(open)
}

/// Bytes an operation takes at its peak: a copy of the text, the new text, and what is kept
/// about every line.
fn needs(op: LineOp, bytes: usize, lines: usize) -> usize {
    let per_line = match op {
        // The line and half as much for merging; with its key; with its lower-case copy.
        LineOp::SortAscending | LineOp::SortDescending | LineOp::RemoveDuplicatesSorted => 24,
        LineOp::SortNumeric | LineOp::SortByLength => 64,
        LineOp::SortCaseInsensitive => 96,
        LineOp::RemoveDuplicates => 56,
        _ => 16,
    };
    let copies = if op == LineOp::SortCaseInsensitive { 3 } else { 2 };
    bytes * copies + lines * per_line
}

/// The text with `op` applied to `range` (whole lines). `None`: nothing to change.
pub fn run(rope: &TextRope, range: Range<usize>, op: LineOp, matcher: Option<&Query>, job: &Job) -> Result<Option<Changed>, Failed> {
    let old = rope.byte_slice(range.clone());
    let before = count(old);
    let needs = needs(op, range.len(), before);
    if needs > MAX_MEMORY {
        return Err(Failed::TooLarge(needs));
    }
    let mut text = String::with_capacity(range.len());
    for c in old.chunks() {
        text.push_str(c);
    }
    let going = |share: f32| {
        job.set_done((share * range.len() as f32) as usize);
        !job.cancelled()
    };
    let matches = matcher.map(|q| move |l: &str| !q.ranges(l, 1).is_empty());
    let mut out = Builder::default();
    if !lines::run(&text, op, matches.as_ref().map(|m| m as &dyn Fn(&str) -> bool), &going, &mut |t| out.push(t)) {
        return Err(Failed::Cancelled);
    }
    drop(text);
    let new = out.finish();
    if new == old {
        return Ok(None);
    }
    let (after, len) = (count(new.slice(..)), new.len_bytes());
    let mut all = rope.clone();
    let rest = all.split_off(rope.byte_to_char(range.end));
    all.remove(rope.byte_to_char(range.start)..);
    all.append(new);
    all.append(rest);
    Ok(Some(Changed { rope: all, range: range.start..range.start + len, before, after }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(t: &str, range: Range<usize>, op: LineOp) -> (String, Range<usize>, usize, usize) {
        let c = run(&TextRope::from_str(t), range, op, None, &Job::default()).unwrap().unwrap();
        (c.rope.to_string(), c.range, c.before, c.after)
    }

    #[test]
    fn a_part_and_all_of_it() {
        let t = "ї\r\nb\r\nа\r\nb\r\n漢";
        assert_eq!(done(t, 0..t.len(), LineOp::SortAscending), ("b\r\nb\r\nа\r\nї\r\n漢".into(), 0..t.len(), 5, 5));
        // From the second line to the start of the last one.
        let part = 4..t.len() - 3;
        assert_eq!(done(t, part.clone(), LineOp::RemoveDuplicates), ("ї\r\nb\r\nа\r\n漢".into(), 4..11, 3, 2));
        let rope = TextRope::from_str("a\nb\n");
        assert_eq!(run(&rope, 0..4, LineOp::SortAscending, None, &Job::default()), Ok(None));
        assert_eq!(run(&TextRope::new(), 0..0, LineOp::RemoveEmpty, None, &Job::default()), Ok(None));
        assert_eq!(done("\n \n", 0..3, LineOp::RemoveEmpty), (String::new(), 0..0, 2, 0));
    }

    #[test]
    fn lines_of_a_query() {
        let q = Query::new(&search::Options { query: "^x".into(), regex: true, ..Default::default() }).unwrap();
        let rope = TextRope::from_str("x1\n x\nx2");
        let keep = run(&rope, 0..8, LineOp::KeepMatching, Some(&q), &Job::default()).unwrap().unwrap();
        assert_eq!((keep.rope.to_string().as_str(), keep.after), ("x1\nx2", 2));
        let drop = run(&rope, 0..8, LineOp::DeleteMatching, Some(&q), &Job::default()).unwrap().unwrap();
        assert_eq!((drop.rope.to_string().as_str(), drop.after), (" x", 1));
    }

    #[test]
    fn cancelled_and_too_large() {
        let job = Job::default();
        job.cancel();
        assert_eq!(run(&TextRope::from_str("b\na\n"), 0..4, LineOp::SortAscending, None, &job), Err(Failed::Cancelled));
        // 500 MB of ordinary lines fit; as many bytes of empty ones do not.
        assert!(needs(LineOp::SortAscending, 500 << 20, 10_000_000) < MAX_MEMORY);
        assert!(needs(LineOp::SortAscending, 500 << 20, 500 << 20) > MAX_MEMORY);
    }
}
