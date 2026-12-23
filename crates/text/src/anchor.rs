//! A line remembered by its text and the lines around it, to be found again when the file
//! changed while nobody followed the edits: a branch switch, another program, a new version.

/// Lines kept on each side.
const AROUND: usize = 3;
/// Characters kept of each line: a file of data can be one long line.
const MAX_LINE: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Anchor {
    pub line: String,
    /// The lines above, nearest first, and below. Shorter at the file's edges.
    pub above: Vec<String>,
    pub below: Vec<String>,
}

fn cut(s: &str) -> &str {
    let s = s.trim();
    s.char_indices().nth(MAX_LINE).map_or(s, |(i, _)| &s[..i])
}

/// A line many files have many of: alone it says nothing about the place.
fn common(s: &str) -> bool {
    s.chars().filter(|c| c.is_alphanumeric()).count() < 4 || matches!(s, "pass" | "else:" | "try:" | "return" | "finally:" | "break" | "continue" | "return None")
}

impl Anchor {
    /// The 0-based `line` of a text of `lines` lines; `get` gives one of them.
    pub fn of<S: AsRef<str>>(lines: usize, line: usize, get: impl Fn(usize) -> S) -> Anchor {
        let at = |l: usize| cut(get(l).as_ref()).to_string();
        Anchor {
            line: if line < lines { at(line) } else { String::new() },
            above: (line.saturating_sub(AROUND)..line.min(lines)).rev().map(at).collect(),
            below: (line + 1..(line + 1 + AROUND).min(lines)).map(at).collect(),
        }
    }

    /// Where the line is now, looked for from `near`, where it was. None when it is gone. A line
    /// that was changed itself is known by its neighbours.
    pub fn find<S: AsRef<str>>(&self, lines: usize, near: usize, get: impl Fn(usize) -> S) -> Option<usize> {
        let same = |l: Option<usize>, want: &str| l.filter(|l| *l < lines).is_some_and(|l| cut(get(l).as_ref()) == want);
        // Neighbours that are where they were; a blank one proves nothing.
        let around = |l: usize| {
            let above = self.above.iter().enumerate().filter(|(i, t)| !t.is_empty() && same(l.checked_sub(i + 1), t)).count();
            let below = self.below.iter().enumerate().filter(|(i, t)| !t.is_empty() && same(Some(l + i + 1), t)).count();
            above + below
        };
        let known = self.above.iter().chain(&self.below).filter(|t| !t.is_empty()).count();
        // What the neighbours have to say before a line that is common is believed.
        let needed = if common(&self.line) && known > 0 { known / 2 + 1 } else { 0 };
        if same(Some(near), &self.line) && around(near) >= known.div_ceil(2).max(needed) {
            return Some(near);
        }
        let best = |found: &dyn Fn(usize) -> Option<usize>| {
            (0..lines).filter_map(|l| Some((found(l)?, std::cmp::Reverse(l.abs_diff(near)), l))).max().map(|b| b.2)
        };
        if !(self.line.is_empty() && known == 0) {
            let exact = best(&|l| same(Some(l), &self.line).then(|| around(l)).filter(|a| *a >= needed));
            if exact.is_some() {
                return exact;
            }
        }
        let (above, below) = (self.above.first()?, self.below.first()?);
        if common(above) && common(below) {
            return None;
        }
        best(&|l| (same(l.checked_sub(1), above) && same(Some(l + 1), below)).then(|| around(l)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(t: &str) -> Vec<&str> {
        t.lines().collect()
    }

    fn of(t: &str, line: usize) -> Anchor {
        let l = lines(t);
        Anchor::of(l.len(), line, |i| l[i])
    }

    fn find(a: &Anchor, t: &str, near: usize) -> Option<usize> {
        let l = lines(t);
        a.find(l.len(), near, |i| l[i])
    }

    const FILE: &str = "import os\n\ndef one():\n    x = load()\n    return x\n\ndef two():\n    y = load()\n    return y\n";

    #[test]
    fn follows_a_moved_line() {
        let a = of(FILE, 3);
        assert_eq!(find(&a, FILE, 3), Some(3));
        assert_eq!(find(&a, &format!("# new\n# lines\n{FILE}"), 3), Some(5));
        // Indented differently, in a class now.
        let moved = FILE.replace("\ndef one", "\nclass A:\n  def one");
        assert_eq!(find(&a, &moved, 3), Some(4));
    }

    #[test]
    fn a_changed_line_is_known_by_its_neighbours() {
        let a = of(FILE, 3);
        assert_eq!(find(&a, &format!("#\n{}", FILE.replace("    x = load()", "    x = read(1)")), 3), Some(4));
    }

    #[test]
    fn equal_lines_are_told_apart() {
        let text = "def a():\n    pass\n\ndef b():\n    pass\n\ndef c():\n    pass\n";
        let a = of(text, 4);
        assert_eq!(find(&a, &format!("x\ny\nz\n{text}"), 4), Some(7));
        assert_eq!(find(&a, &text.replace("def b():\n    pass\n\n", ""), 4), None);
    }

    #[test]
    fn gone_is_gone() {
        let a = of(FILE, 3);
        assert_eq!(find(&a, "print(1)\nprint(2)\n", 3), None);
        assert_eq!(find(&a, "", 3), None);
        assert_eq!(find(&of("", 0), "", 0), None);
    }

    #[test]
    fn unusual_texts() {
        let a = of("пошук = 1\r\n\t日本 🎉\r\nend\r\n", 1);
        assert_eq!(find(&a, "one\nпошук = 1\n日本 🎉\nend\n", 1), Some(2));
        let long = "я".repeat(100_000);
        assert_eq!(of(&long, 0).line.chars().count(), MAX_LINE);
        // A file of one line that stayed.
        assert_eq!(find(&of("}", 0), "}", 0), Some(0));
        // Past the end of the file it was in.
        assert_eq!(of("a\nb", 9).line, "");
    }
}
