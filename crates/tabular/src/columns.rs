//! Which column each piece of the text belongs to, for coloring the lines in view.

use crate::{bom, field_end, MAX_QUOTED};
use std::ops::Range;

/// The start of a field, and the field's column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    at: usize,
    column: usize,
}

/// Where a scan of a big text may start: field starts about every [`ColumnSync::STEP`] bytes,
/// found while scanning and kept until an edit before them. Without them every frame would
/// read the file from its first byte to the screen.
#[derive(Debug, Default)]
pub struct ColumnSync {
    /// Ascending; each lies in text that has not changed since it was found.
    pub(crate) points: Vec<Point>,
}

impl ColumnSync {
    const STEP: usize = 64 * 1024;
    /// A frame does not scan further than this; [`scan`] does, in the background.
    const FAR: usize = 2 * 1024 * 1024;

    /// The text changed from byte `at` on. Points a little before it go too: whether a quoted
    /// field there closes may have changed.
    pub fn changed_from(&mut self, at: usize) {
        let keep = self.points.partition_point(|p| p.at + MAX_QUOTED <= at);
        self.points.truncate(keep);
    }

    /// The part of `bytes` too far from any known field start to be reached in a frame.
    pub fn is_far(&self, bytes: &Range<usize>) -> bool {
        bytes.start > self.before(bytes.start).at + Self::FAR
    }

    /// The points of the whole text, from [`scan`].
    pub fn adopt(&mut self, points: Vec<Point>) {
        self.points = points;
    }

    fn before(&self, at: usize) -> Point {
        let n = self.points.partition_point(|p| p.at <= at);
        n.checked_sub(1).map_or(Point { at: 0, column: 0 }, |n| self.points[n])
    }

    /// The fields that touch `bytes`, with their columns (delimiters belong to no field).
    /// Where the fields start is guessed when that is far ([`ColumnSync::is_far`]).
    pub fn spans(&mut self, text: &str, delim: u8, bytes: Range<usize>) -> Vec<(Range<usize>, usize)> {
        let mut out = Vec::new();
        let mut keep = |r: Range<usize>, column: usize| {
            if r.end > bytes.start && r.start < bytes.end {
                out.push((r, column));
            }
        };
        if self.is_far(&bytes) {
            let line = text.as_bytes()[..bytes.start.min(text.len())].iter().rev().take(Self::STEP).position(|&c| c == b'\n').map_or(bytes.start, |n| bytes.start - n);
            walk(text, delim, Point { at: line, column: 0 }, bytes.end, &mut keep);
            return out;
        }
        let from = self.before(bytes.start);
        let mut last = self.points.last().map_or(0, |p| p.at);
        let points = &mut self.points;
        walk(text, delim, from, bytes.end, |r, column| {
            if r.start >= last + Self::STEP {
                last = r.start;
                points.push(Point { at: r.start, column });
            }
            keep(r, column)
        });
        out
    }

    /// The column of the field at byte `at`; a delimiter belongs to the field before it.
    pub fn column_at(&mut self, text: &str, delim: u8, at: usize) -> Option<usize> {
        if self.is_far(&(at..at)) {
            return None;
        }
        let mut column = None;
        walk(text, delim, self.before(at), at + 1, |r, c| {
            if r.start <= at {
                column = Some(c);
            }
        });
        column
    }
}

/// All the points of `text` for [`ColumnSync::adopt`]: a scan of the whole text.
pub fn scan(text: &str, delim: u8) -> Vec<Point> {
    let mut points = Vec::new();
    let mut last = 0;
    walk(text, delim, Point { at: 0, column: 0 }, text.len(), |r, column| {
        if r.start >= last + ColumnSync::STEP {
            last = r.start;
            points.push(Point { at: r.start, column });
        }
    });
    points
}

/// Calls `field` for each field from `from` that starts before `end`, with its column.
fn walk(text: &str, delim: u8, from: Point, end: usize, mut field: impl FnMut(Range<usize>, usize)) {
    let b = text.as_bytes();
    let Point { mut at, mut column } = from;
    if at == 0 {
        at = bom(text);
    }
    while at < end.min(b.len()) {
        let (stop, _) = field_end(b, at, delim);
        field(at..stop, column);
        column = if b.get(stop) == Some(&delim) { column + 1 } else { 0 };
        at = stop + 1;
    }
}
