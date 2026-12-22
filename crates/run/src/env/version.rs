//! Python package versions (PEP 440) and the specifiers of requirements and of Poetry
//! (`==`, `~=`, `>=`, `^`, `~`, …).

use std::cmp::Ordering;
use std::ops::Range;

/// A public version; the local part (`+cu118`) only says that there was one.
#[derive(Clone, Debug)]
pub struct Version {
    epoch: u64,
    release: Vec<u64>,
    /// Phase (0 alpha, 1 beta, 2 candidate) and number.
    pre: Option<(u8, u64)>,
    post: Option<u64>,
    dev: Option<u64>,
    pub local: bool,
}

/// Takes `words` (the first that fits) and the number after it, with the separators PEP 440
/// allows; `rest` moves on only when a word was there.
fn suffix(rest: &mut &str, words: &[(&str, u8)]) -> Option<(u8, u64)> {
    let unseparated = |t: &'_ str| t.len() - usize::from(t.starts_with(['.', '-', '_']));
    let after = &rest[rest.len() - unseparated(rest)..];
    let (word, phase) = words.iter().find(|(w, _)| after.starts_with(w))?;
    let after = &after[word.len()..];
    let number = &after[after.len() - unseparated(after)..];
    let digits = number.bytes().take_while(u8::is_ascii_digit).count();
    let n = number[..digits].parse().unwrap_or(0);
    *rest = if digits > 0 { &number[digits..] } else { after };
    Some((*phase, n))
}

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim().to_ascii_lowercase();
        let text = text.strip_prefix('v').unwrap_or(&text);
        let (text, local) = text.split_once('+').map_or((text, false), |(t, _)| (t, true));
        let (epoch, text) = match text.split_once('!') {
            Some((e, t)) => (e.parse().ok()?, t),
            None => (0, text),
        };
        let mut release = Vec::new();
        let mut rest = text;
        loop {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            release.push(rest[..digits].parse().ok()?);
            rest = &rest[digits..];
            match rest.strip_prefix('.') {
                Some(r) if r.starts_with(|c: char| c.is_ascii_digit()) => rest = r,
                _ => break,
            }
        }
        let pre = suffix(&mut rest, &[("alpha", 0), ("beta", 1), ("preview", 2), ("pre", 2), ("rc", 2), ("a", 0), ("b", 1), ("c", 2)]);
        let post = match rest.strip_prefix('-').filter(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
            // `1.0-1` is a post release.
            Some(r) => {
                let digits = r.bytes().take_while(u8::is_ascii_digit).count();
                rest = &r[digits..];
                Some(r[..digits].parse().ok()?)
            }
            None => suffix(&mut rest, &[("post", 0), ("rev", 0), ("r", 0)]).map(|(_, n)| n),
        };
        let dev = suffix(&mut rest, &[("dev", 0)]).map(|(_, n)| n);
        rest.is_empty().then_some(Version { epoch, release, pre, post, dev, local })
    }

    pub fn is_prerelease(&self) -> bool {
        self.pre.is_some() || self.dev.is_some()
    }

    fn part(&self, i: usize) -> u64 {
        self.release.get(i).copied().unwrap_or(0)
    }

    /// The first `n` numbers are those of `other`.
    fn same_start(&self, other: &Version, n: usize) -> bool {
        self.epoch == other.epoch && (0..n).all(|i| self.part(i) == other.part(i))
    }

    /// The first `n` numbers as text: `2.32.5` → `2.32`.
    fn cut(&self, n: usize) -> String {
        let numbers = (0..n).map(|i| self.part(i).to_string()).collect::<Vec<_>>().join(".");
        if self.epoch > 0 {
            format!("{}!{numbers}", self.epoch)
        } else {
            numbers
        }
    }
}

impl Ord for Version {
    fn cmp(&self, o: &Self) -> Ordering {
        // A development release of a final version comes before its alphas.
        let pre = |v: &Version| match v.pre {
            Some((phase, n)) => (1, phase, n),
            None if v.post.is_none() && v.dev.is_some() => (0, 0, 0),
            None => (2, 0, 0),
        };
        let release = || (0..self.release.len().max(o.release.len())).map(|i| self.part(i).cmp(&o.part(i))).find(|c| c.is_ne()).unwrap_or(Ordering::Equal);
        self.epoch
            .cmp(&o.epoch)
            .then_with(release)
            .then_with(|| pre(self).cmp(&pre(o)))
            .then_with(|| self.post.cmp(&o.post))
            .then_with(|| self.dev.unwrap_or(u64::MAX).cmp(&o.dev.unwrap_or(u64::MAX)))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

/// `1.0` and `1.0.0` are the same version.
impl PartialEq for Version {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o).is_eq()
    }
}

impl Eq for Version {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// `~=2.1`
    Compatible,
    /// Poetry's `^2.1`
    Caret,
    /// Poetry's `~2.1`
    Tilde,
}

#[derive(Clone, Debug)]
struct Clause {
    op: Op,
    version: Version,
    /// `2.*`
    wild: bool,
    /// The version's bytes in the specifier.
    range: Range<usize>,
}

impl Clause {
    fn admits(&self, v: &Version) -> bool {
        let w = &self.version;
        let n = w.release.len();
        match self.op {
            Op::Eq if self.wild => v.same_start(w, n),
            Op::Ne if self.wild => !v.same_start(w, n),
            Op::Eq => v == w,
            Op::Ne => v != w,
            Op::Lt => v < w,
            Op::Le => v <= w,
            Op::Gt => v > w,
            Op::Ge => v >= w,
            Op::Compatible => v >= w && v.same_start(w, n - 1),
            // Up to the first number that is not zero (`^0.2.3` allows 0.2.x).
            Op::Caret => v >= w && v.same_start(w, w.release.iter().position(|p| *p > 0).unwrap_or(n - 1) + 1),
            Op::Tilde => v >= w && v.same_start(w, n.min(2)),
        }
    }
}

/// The versions a dependency allows: clauses joined with commas.
#[derive(Clone, Debug)]
pub struct Spec {
    clauses: Vec<Clause>,
}

const OPS: &[(&str, Op)] = &[
    ("===", Op::Eq),
    ("==", Op::Eq),
    ("~=", Op::Compatible),
    ("!=", Op::Ne),
    ("<=", Op::Le),
    (">=", Op::Ge),
    ("<", Op::Lt),
    (">", Op::Gt),
];
const POETRY_OPS: &[(&str, Op)] = &[("^", Op::Caret), ("~", Op::Tilde), ("=", Op::Eq)];

impl Spec {
    /// `None` for what is not understood, an empty one and `*` included. `poetry`: also `^`,
    /// `~` and a version without an operator.
    pub fn parse(text: &str, poetry: bool) -> Option<Spec> {
        let mut clauses = Vec::new();
        let mut at = 0;
        for part in text.split(',') {
            let start = at + part.len() - part.trim_start().len();
            at += part.len() + 1;
            let part = part.trim();
            let op = OPS.iter().chain(if poetry { POETRY_OPS } else { &[] }).find(|(o, _)| part.starts_with(o));
            let (sign, op) = op.copied().or(poetry.then_some(("", Op::Eq)))?;
            let version = part[sign.len()..].trim_start();
            let start = start + part.len() - version.len();
            let wild = matches!(op, Op::Eq | Op::Ne) && version.ends_with(".*");
            let parsed = Version::parse(if wild { &version[..version.len() - 2] } else { version })?;
            if op == Op::Compatible && parsed.release.len() < 2 {
                return None;
            }
            clauses.push(Clause { op, version: parsed, wild, range: start..start + version.len() });
        }
        Some(Spec { clauses })
    }

    pub fn admits(&self, v: &Version) -> bool {
        self.clauses.iter().all(|c| c.admits(v))
    }

    /// The clause an update changes: the one that says from which version on.
    fn base(&self) -> Option<&Clause> {
        let mut from = self.clauses.iter().filter(|c| !matches!(c.op, Op::Ne | Op::Lt | Op::Le));
        from.next().filter(|c| c.op != Op::Gt && !c.version.local && from.next().is_none())
    }

    /// The version the dependency names (`>=2.1` → 2.1).
    pub fn version(&self) -> Option<&Version> {
        self.base().map(|c| &c.version)
    }

    /// Whether the upper bounds and exclusions let `v` in.
    pub fn may_become(&self, v: &Version) -> bool {
        self.clauses.iter().filter(|c| matches!(c.op, Op::Ne | Op::Lt | Op::Le)).all(|c| c.admits(v))
    }

    /// The change (bytes in the specifier) that names `latest`, written as the old version was:
    /// `~=`, `^`, `~` and `.*` keep the count of their numbers. `None` when it already does.
    pub fn update(&self, latest: &str) -> Option<(Range<usize>, String)> {
        let c = self.base()?;
        let v = Version::parse(latest)?;
        let n = c.version.release.len();
        let short = c.wild || matches!(c.op, Op::Compatible | Op::Caret | Op::Tilde);
        let new = if short && v.release.len() > n { v.cut(n) } else { latest.to_string() };
        let newer = if c.wild { v > c.version && !v.same_start(&c.version, n) } else { Version::parse(&new)? > c.version };
        // `~=2` is no specifier.
        let new = if c.op == Op::Compatible && v.release.len() < 2 { format!("{new}.0") } else { new };
        newer.then(|| (c.range.clone(), if c.wild { format!("{new}.*") } else { new }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap_or_else(|| panic!("{s}"))
    }

    #[test]
    fn order_of_versions() {
        let order = [
            "1.0.dev456", "1.0a1", "1.0a2.dev456", "1.0a12.dev456", "1.0a12", "1.0b1.dev456", "1.0b2", "1.0b2.post345.dev456", "1.0b2.post345",
            "1.0rc1.dev456", "1.0rc1", "1.0", "1.0.post456.dev34", "1.0.post456", "1.0.15", "1.1.dev1", "1.2", "1.10", "2!0.1",
        ];
        for w in order.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{w:?}");
        }
        for (a, b) in [("1.0", "1.0.0"), ("v1.0", "1"), ("1.0-1", "1.0.post1"), ("1.0-alpha.1", "1.0a1"), ("1.0c2", "1.0rc2"), ("1.0+local", "1.0")] {
            assert_eq!(v(a), v(b));
        }
        for bad in ["", "x", "1.", "1.0x", "1..2", "1.0 2"] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
        assert!(v("1.0rc1").is_prerelease() && v("1.0.dev1").is_prerelease() && !v("1.0.post1").is_prerelease());
    }

    #[test]
    fn what_a_specifier_admits() {
        for (spec, yes, no) in [
            (">=3.8", "3.8", "3.7.9"),
            (">=3.8, <4", "3.12.1", "4.0"),
            ("==2.*", "2.9", "3.0"),
            ("!=2.1.*", "2.2", "2.1.5"),
            ("~=2.2", "2.9", "3.0"),
            ("~=1.4.5", "1.4.9", "1.5"),
            ("^1.2.3", "1.9", "2.0"),
            ("^0.2.3", "0.2.9", "0.3"),
            ("^0.0.3", "0.0.3", "0.0.4"),
            ("^0.0", "0.0.9", "0.1"),
            ("~1.2.3", "1.2.9", "1.3"),
            ("~1", "1.9", "2.0"),
            ("1.2", "1.2.0", "1.3"),
        ] {
            let s = Spec::parse(spec, true).unwrap_or_else(|| panic!("{spec}"));
            assert!(s.admits(&v(yes)) && !s.admits(&v(no)), "{spec}");
        }
        for (spec, poetry) in [("", false), ("*", true), ("1.2", false), ("^1.2", false), ("^1 || ^2", true), ("~=2", false), ("==", false), (">=1,", false)] {
            assert!(Spec::parse(spec, poetry).is_none(), "{spec}");
        }
    }

    #[test]
    fn updates_keep_the_style() {
        for (spec, latest, want) in [
            ("==2.31.0", "2.32.5", "==2.32.5"),
            ("== 2.31.0", "2.32.5", "== 2.32.5"),
            (">=2.0,<3", "2.32.5", ">=2.32.5,<3"),
            ("<3, >=2.0", "2.32.5", "<3, >=2.32.5"),
            ("~=2.1", "2.32.5", "~=2.32"),
            ("~=2.1.0", "2.32.5", "~=2.32.5"),
            ("~=2.1", "3", "~=3.0"),
            ("^2.1", "3.0.2", "^3.0"),
            ("^2", "3.0.2", "^3"),
            ("~2.1", "2.4.2", "~2.4"),
            ("==2.*", "3.1", "==3.*"),
            ("2.1.0", "2.4.2", "2.4.2"),
        ] {
            let (r, new) = Spec::parse(spec, true).unwrap().update(latest).unwrap_or_else(|| panic!("{spec}"));
            let mut s = spec.to_string();
            s.replace_range(r, &new);
            assert_eq!(s, want);
        }
        for (spec, latest) in [("==2.32.5", "2.32.5"), ("~=2.32", "2.32.5"), ("==2.*", "2.9"), ("^3", "3.4"), (">2.0", "3"), ("<3", "2.9"), ("==1.0+cu118", "2.0"), (">=3", "2.9"), (">=1,==1.*", "2")] {
            assert!(Spec::parse(spec, true).unwrap().update(latest).is_none(), "{spec}");
        }
    }
}
