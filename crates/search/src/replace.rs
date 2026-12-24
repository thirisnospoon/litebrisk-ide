//! Replacing the matches the user was shown, and only those: each has its place, and may be
//! left out. What was replaced is kept as small [`Change`]s, enough to take it back.

use crate::{Match, Query};
use std::ops::Range;

/// A match by its place: line, char column in it.
pub type Place = (usize, usize);

/// One replacement, by its place in the new text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    at: usize,
    len: usize,
    old: String,
}

/// `text` with each range of `edits` (in the order of the text, none inside another) replaced.
pub fn replaced(text: &str, edits: &[(Range<usize>, String)]) -> (String, Vec<Change>) {
    let (mut out, mut changes, mut from) = (String::with_capacity(text.len()), Vec::with_capacity(edits.len()), 0);
    for (range, new) in edits {
        out.push_str(&text[from..range.start]);
        changes.push(Change { at: out.len(), len: new.len(), old: text[range.clone()].to_string() });
        out.push_str(new);
        from = range.end;
    }
    out.push_str(&text[from..]);
    (out, changes)
}

impl Query {
    /// Replaces the matches of `text` for which `shown` says true. None when the matches of
    /// `text` are not exactly those of `shown`: it is another text than the one shown.
    pub fn replace_shown(&self, text: &str, with: &str, shown: &[(Place, bool)]) -> Option<(String, Vec<Change>)> {
        let mut found = Vec::new();
        self.find_in(0, text, &mut found, shown.len() + 1);
        if found.len() != shown.len() || found.iter().zip(shown).any(|(m, (place, _))| (m.line, m.col.start) != *place) {
            return None;
        }
        let ticked = self.ranges(text, shown.len()).into_iter().zip(shown).filter(|(_, (_, take))| *take);
        let edits: Vec<_> = ticked.map(|(range, _)| (range.clone(), self.expand(text, range, with))).collect();
        Some(replaced(text, &edits))
    }

    /// What the match `m` becomes, from the line kept with it. None when that takes more than
    /// this line: a match over several lines whose parts are used again.
    pub fn shown_as(&self, m: &Match, with: &str) -> Option<String> {
        if !self.regex_mode || !with.contains(['$', '\\']) {
            return Some(with.to_string());
        }
        let caps = self.re.captures_at(&m.text, m.hl.start).filter(|c| c.get(0).is_some_and(|g| g.range() == m.hl))?;
        let mut out = String::new();
        crate::expand_template(&caps, with, &mut out);
        Some(out)
    }
}

/// `text`, which [`replaced`] made with `changes`, as it was before.
pub fn undo(text: &str, changes: &[Change]) -> Option<String> {
    let (mut out, mut from) = (String::with_capacity(text.len()), 0);
    for c in changes {
        out.push_str(text.get(from..c.at)?);
        out.push_str(&c.old);
        from = c.at + c.len;
    }
    out.push_str(text.get(from..)?);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Options;

    fn query(q: &str, regex: bool) -> Query {
        Query::new(&Options { query: q.into(), regex, ..Default::default() }).unwrap()
    }

    fn shown(q: &Query, text: &str) -> Vec<(Place, bool)> {
        let mut v = Vec::new();
        q.find_in(0, text, &mut v, usize::MAX);
        v.iter().map(|m| ((m.line, m.col.start), true)).collect()
    }

    #[test]
    fn only_the_ticked_ones_and_back() {
        let text = "ключ = old\r\nold, old\r\n";
        let q = query("old", false);
        let mut places = shown(&q, text);
        places[1].1 = false;
        let (new, changes) = q.replace_shown(text, "значення", &places).unwrap();
        assert_eq!(new, "ключ = значення\r\nold, значення\r\n");
        assert_eq!(undo(&new, &changes).as_deref(), Some(text));
        // An empty replacement, and one longer than the text.
        for with in ["", "$0", "long ".repeat(9).as_str()] {
            let (new, changes) = q.replace_shown(text, with, &shown(&q, text)).unwrap();
            assert_eq!(undo(&new, &changes).as_deref(), Some(text), "{with}");
        }
        // Not that text any more: nothing, and no panic.
        assert_eq!(undo("ф", &changes), None);
    }

    #[test]
    fn another_text_than_shown_is_refused() {
        let q = query("old", false);
        let places = shown(&q, "old\nold\n");
        assert!(q.replace_shown("old\nold\nold\n", "x", &places).is_none());
        assert!(q.replace_shown("old\n", "x", &places).is_none());
        assert!(q.replace_shown("old\n old\n", "x", &places).is_none());
        assert!(q.replace_shown("", "x", &places).is_none());
        assert_eq!(q.replace_shown("", "x", &[]).unwrap().0, "");
    }

    #[test]
    fn groups_in_the_preview_and_in_the_text() {
        let text = "me@host, you@там\n";
        let q = query(r"(\w+)@(\w+)", true);
        let mut v = Vec::new();
        q.find_in(0, text, &mut v, 10);
        assert_eq!(v.iter().map(|m| q.shown_as(m, "$2:$1").unwrap()).collect::<Vec<_>>(), ["host:me", "там:you"]);
        assert_eq!(q.replace_shown(text, "$2:$1", &shown(&q, text)).unwrap().0, "host:me, там:you\n");
        // Over two lines: replaced rightly, its preview cannot be told from one line.
        let (q, text) = (query(r"(a)\n(b)", true), "a\nb\n");
        let mut v = Vec::new();
        q.find_in(0, text, &mut v, 10);
        assert_eq!((q.shown_as(&v[0], "$2$1"), q.shown_as(&v[0], "ba")), (None, Some("ba".into())));
        assert_eq!(q.replace_shown(text, "$2$1", &shown(&q, text)).unwrap().0, "ba\n");
    }
}
