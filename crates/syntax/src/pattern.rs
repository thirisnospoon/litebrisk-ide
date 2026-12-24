//! Search by structure: Python code with placeholders (`open($path$)`), compared with syntax
//! trees rather than with text. `$name$` stands for one expression, name, argument, parameter or
//! statement, `$name*$` for any number of them in a row, `$name+$` for at least one; the same
//! name twice means the same code twice (`$_$` is any code each time). Conditions say more about a match: what it is in, and
//! what a placeholder may be. What a match is replaced with is in `replace`.

mod replace;

pub use replace::{Left, Replacement, Rewrite};

use regex::Regex;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Longer patterns are refused: they are compared level by level, on the stack.
const MAX_PATTERN: usize = 4000;
/// Comparisons spent on one place of the code before it is given up.
const MAX_STEPS: usize = 100_000;
/// Placeholders for any number of things in one list: each multiplies the ways to try.
const MAX_MANY: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Many {
    One,
    Any,
    Some,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Hole {
    name: String,
    many: Many,
}

/// Why a pattern, a replacement or a condition cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternError {
    Empty,
    TooLong,
    /// Not whole Python code; the line (1-based) where it stops making sense.
    Syntax(usize),
    /// Only a placeholder: it would match everything.
    TooBroad,
    /// Inside a string a placeholder is only text.
    InString(String),
    /// `$x$` and `$x*$` in one pattern.
    Mixed(String),
    /// More than two `*` or `+` placeholders side by side.
    TooManyLists,
    /// The replacement or a condition names a placeholder the pattern does not have.
    Unknown(String),
    /// A condition that is not understood.
    Condition(String),
}

/// Code with its placeholders written as names no program has.
struct Code {
    text: String,
    tree: Tree,
    holes: Vec<Hole>,
}

/// The name a placeholder has while the code is parsed.
const MARK: &str = "lb__hole_";

fn stand_in(i: usize) -> String {
    format!("{MARK}{i}_")
}

/// The placeholder a name stands for.
fn hole_of(n: Node, text: &str) -> Option<usize> {
    if n.kind() != "identifier" {
        return None;
    }
    text.get(n.byte_range())?.strip_prefix(MARK)?.strip_suffix('_')?.parse().ok()
}

/// `n` or what it only wraps, when that is a placeholder: a statement of one name, the name of
/// an imported module.
fn slot(n: Node, text: &str) -> Option<usize> {
    match n.kind() {
        "expression_statement" | "dotted_name" => {
            let one = (n.child_count() == 1).then(|| n.child(0)).flatten()?;
            hole_of(one, text)
        }
        _ => hole_of(n, text),
    }
}

impl Code {
    /// `known`: the placeholders of the pattern, for a replacement.
    fn read(source: &str, known: Option<&[Hole]>) -> Result<Code, PatternError> {
        if source.len() > MAX_PATTERN {
            return Err(PatternError::TooLong);
        }
        let source = dedent(source);
        if source.is_empty() {
            return Err(PatternError::Empty);
        }
        let mut holes: Vec<Hole> = known.map(<[Hole]>::to_vec).unwrap_or_default();
        let mut text = String::with_capacity(source.len() + 32);
        let mut rest = source.as_str();
        while let Some(i) = rest.find('$') {
            text.push_str(&rest[..i]);
            let after = &rest[i + 1..];
            let Some((hole, len)) = placeholder(after) else {
                text.push('$');
                rest = after;
                continue;
            };
            let at = match holes.iter().position(|h| h.name == hole.name) {
                // The replacement may leave the sign out: `$args$` is what `$args*$` found.
                Some(at) if known.is_some() || holes[at].many == hole.many => at,
                Some(_) => return Err(PatternError::Mixed(hole.name)),
                None if known.is_some() => return Err(PatternError::Unknown(hole.name)),
                None => {
                    holes.push(hole);
                    holes.len() - 1
                }
            };
            text.push_str(&stand_in(at));
            rest = &after[len..];
        }
        text.push_str(rest);
        text.push('\n');
        let tree = crate::parse_full(crate::Lang::Python, &text, None).ok_or(PatternError::Syntax(1))?;
        let mut in_string = None;
        let mut bad = None;
        each(tree.root_node(), |n| {
            if n.is_error() || n.is_missing() {
                bad.get_or_insert(n.start_position().row + 1);
            }
            if n.kind() == "string_content" {
                let inside = text.get(n.byte_range()).unwrap_or("");
                if let Some(i) = inside.find(MARK) {
                    let digits: String = inside[i + MARK.len()..].chars().take_while(char::is_ascii_digit).collect();
                    in_string = digits.parse::<usize>().ok().and_then(|i| holes.get(i)).map(|h| h.name.clone());
                }
            }
        });
        if let Some(name) = in_string {
            return Err(PatternError::InString(name));
        }
        if tree.root_node().has_error() {
            return Err(PatternError::Syntax(bad.unwrap_or(1)));
        }
        Ok(Code { text, tree, holes })
    }

    fn statements(&self) -> Vec<Node<'_>> {
        kids(self.tree.root_node())
    }

    /// The only thing the code is: a statement, or the expression that is one.
    fn single(&self) -> Option<Node<'_>> {
        let [one] = self.statements()[..] else { return None };
        Some(if one.kind() == "expression_statement" && one.child_count() == 1 { one.child(0)? } else { one })
    }
}

/// `name$`, `name*$`, `name+$` after a `$`, and its length.
fn placeholder(s: &str) -> Option<(Hole, usize)> {
    let end = s.find('$')?;
    let (name, many) = match s[..end].strip_suffix(['*', '+']) {
        Some(name) if s[..end].ends_with('*') => (name, Many::Any),
        Some(name) => (name, Many::Some),
        None => (&s[..end], Many::One),
    };
    crate::classes::is_identifier(name).then(|| (Hole { name: name.to_string(), many }, end + 1))
}

/// Without the indentation all lines share, and without empty lines around.
fn dedent(s: &str) -> String {
    let s = s.replace("\r\n", "\n");
    let lines: Vec<&str> = s.lines().collect();
    let blank = |l: &&str| l.trim().is_empty();
    let from = lines.iter().take_while(|l| blank(l)).count();
    let to = lines.len() - lines[from..].iter().rev().take_while(|l| blank(l)).count();
    let lines = &lines[from..to];
    let indent = lines.iter().filter(|l| !blank(l)).map(|l| l.len() - l.trim_start_matches([' ', '\t']).len()).min().unwrap_or(0);
    lines.iter().map(|l| l.get(indent..).unwrap_or("")).collect::<Vec<_>>().join("\n")
}

/// Every node under `n`, itself first. Without recursion: code can be nested deeply.
fn each<'t>(n: Node<'t>, mut f: impl FnMut(Node<'t>)) {
    let mut c = n.walk();
    loop {
        f(c.node());
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return;
            }
        }
    }
}

/// The children that mean something: no comments, and no commas, which may or may not end a
/// list. In a subscript a comma makes a tuple.
fn kids(n: Node) -> Vec<Node> {
    let commas = n.kind() == "subscript";
    let mut c = n.walk();
    n.children(&mut c).filter(|k| !k.is_extra() && (commas || k.kind() != ",") && k.kind() != ";").collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// Statements that hold others, by the kind of their node.
    Kind(&'static str),
    /// `with …:`, not the lines under it.
    WithHeader,
    Loop,
    Comprehension,
}

const PLACES: &[(&str, Place)] = &[
    ("with header", Place::WithHeader),
    ("with", Place::Kind("with_statement")),
    ("for", Place::Kind("for_statement")),
    ("while", Place::Kind("while_statement")),
    ("loop", Place::Loop),
    ("try", Place::Kind("try_statement")),
    ("except", Place::Kind("except_clause")),
    ("finally", Place::Kind("finally_clause")),
    ("if", Place::Kind("if_statement")),
    ("match", Place::Kind("match_statement")),
    ("function", Place::Kind("function_definition")),
    ("def", Place::Kind("function_definition")),
    ("class", Place::Kind("class_definition")),
    ("lambda", Place::Kind("lambda")),
    ("decorator", Place::Kind("decorator")),
    ("comprehension", Place::Comprehension),
];

const COMPREHENSIONS: &[&str] = &["list_comprehension", "set_comprehension", "dictionary_comprehension", "generator_expression"];

impl Place {
    fn is(self, n: Node) -> bool {
        match self {
            Place::Kind(k) => n.kind() == k,
            Place::WithHeader => n.kind() == "with_clause",
            Place::Loop => matches!(n.kind(), "for_statement" | "while_statement"),
            Place::Comprehension => COMPREHENSIONS.contains(&n.kind()),
        }
    }

    /// A function in a loop does not run in the loop: only what holds definitions reaches
    /// through one.
    fn through_functions(self) -> bool {
        matches!(self, Place::Kind("function_definition" | "class_definition"))
    }

    fn holds(self, n: Node) -> bool {
        let mut at = n;
        while let Some(p) = at.parent() {
            if self.is(p) {
                return true;
            }
            if matches!(p.kind(), "function_definition" | "lambda") && !self.through_functions() {
                return false;
            }
            at = p;
        }
        false
    }
}

const KINDS: &[(&str, &[&str])] = &[
    ("name", &["identifier"]),
    ("string", &["string", "concatenated_string"]),
    ("number", &["integer", "float"]),
    ("constant", &["string", "concatenated_string", "integer", "float", "true", "false", "none"]),
    ("call", &["call"]),
    ("attribute", &["attribute"]),
    ("list", &["list"]),
    ("dict", &["dictionary"]),
    ("set", &["set"]),
    ("tuple", &["tuple"]),
    ("lambda", &["lambda"]),
    ("comprehension", COMPREHENSIONS),
];

enum Condition {
    Inside { not: bool, places: Vec<Place> },
    Is { hole: usize, not: bool, kinds: Vec<&'static [&'static str]> },
    Matches { hole: usize, not: bool, re: Regex },
}

impl Condition {
    /// One line: `not inside with`, `$x$ is string`, `$x$ not matches ^_`.
    fn read(line: &str, holes: &[Hole]) -> Result<Condition, PatternError> {
        let bad = || PatternError::Condition(line.to_string());
        let negated = |s: &'_ str| -> Option<String> { s.strip_prefix("not ").map(|r| r.trim_start().to_string()) };
        if let Some(name) = line.strip_prefix('$') {
            let (hole, len) = placeholder(name).ok_or_else(bad)?;
            let at = holes.iter().position(|h| h.name == hole.name).ok_or(PatternError::Unknown(hole.name))?;
            let rest = name[len..].trim();
            if let Some(kinds) = rest.strip_prefix("is ") {
                let kinds = kinds.trim_start();
                let not = negated(kinds);
                let list = not.as_deref().unwrap_or(kinds);
                let kinds = list.split(',').map(|k| KINDS.iter().find(|(n, _)| *n == k.trim()).map(|k| k.1)).collect::<Option<Vec<_>>>();
                return Ok(Condition::Is { hole: at, not: not.is_some(), kinds: kinds.ok_or_else(bad)? });
            }
            let not = negated(rest);
            let re = not.as_deref().unwrap_or(rest).strip_prefix("matches ").ok_or_else(bad)?.trim();
            let re = Regex::new(re).map_err(|_| bad())?;
            return Ok(Condition::Matches { hole: at, not: not.is_some(), re });
        }
        let not = negated(line);
        let list = not.as_deref().unwrap_or(line).strip_prefix("inside ").ok_or_else(bad)?;
        let places = list.split(',').map(|p| {
            let p = p.split_whitespace().collect::<Vec<_>>().join(" ");
            PLACES.iter().find(|(n, _)| *n == p).map(|p| p.1)
        });
        Ok(Condition::Inside { not: not.is_some(), places: places.collect::<Option<_>>().ok_or_else(bad)? })
    }

    fn holds(&self, node: Node, binds: &[Option<Bound>], text: &str) -> bool {
        let of = |hole: usize| binds.get(hole).and_then(Option::as_ref);
        match self {
            Condition::Inside { not, places } => places.iter().any(|p| p.holds(node)) != *not,
            Condition::Is { hole, not, kinds } => {
                let is = |n: &Node| kinds.iter().any(|k| k.contains(&n.kind()));
                of(*hole).is_some_and(|b| b.nodes.iter().all(is)) != *not
            }
            Condition::Matches { hole, not, re } => of(*hole).is_some_and(|b| re.is_match(text.get(b.range()).unwrap_or(""))) != *not,
        }
    }
}

/// What a placeholder stands for in one match: things side by side, or none.
#[derive(Clone, Debug)]
struct Bound<'t> {
    nodes: Vec<Node<'t>>,
}

impl Bound<'_> {
    fn range(&self) -> Range<usize> {
        match (self.nodes.first(), self.nodes.last()) {
            (Some(a), Some(b)) => a.start_byte()..b.end_byte(),
            _ => 0..0,
        }
    }
}

type Binds<'t> = Vec<Option<Bound<'t>>>;

/// A place that matches: one node, or statements in a row.
struct Hit<'t> {
    nodes: Vec<Node<'t>>,
    binds: Binds<'t>,
}

impl Hit<'_> {
    fn range(&self) -> Range<usize> {
        self.nodes[0].start_byte()..self.nodes[self.nodes.len() - 1].end_byte()
    }
}

pub struct Pattern {
    code: Code,
    conditions: Vec<Condition>,
    /// Names, keywords and signs a file must have to be worth parsing, the longest first.
    words: Vec<String>,
}

impl Pattern {
    /// `conditions`: one on a line; empty lines and lines that begin with `#` are skipped.
    pub fn new(pattern: &str, conditions: &str) -> Result<Pattern, PatternError> {
        let code = Code::read(pattern, None)?;
        let single = code.single();
        if code.statements().is_empty() {
            return Err(PatternError::Empty);
        }
        if code.statements().iter().all(|n| slot(*n, &code.text).is_some()) || single.is_some_and(|n| slot(n, &code.text).is_some()) {
            return Err(PatternError::TooBroad);
        }
        let mut crowded = false;
        let mut words: Vec<String> = Vec::new();
        each(code.tree.root_node(), |n| {
            let many = kids(n).iter().filter(|k| slot(**k, &code.text).is_some_and(|h| code.holes[h].many != Many::One)).count();
            crowded |= many > MAX_MANY;
            let t = code.text.get(n.byte_range()).unwrap_or("");
            // `==`, `with`; `is not` may have any spaces inside.
            let token = !n.is_named() && t.len() > 1 && !t.contains(char::is_whitespace) || matches!(n.kind(), "none" | "true" | "false");
            if (n.kind() == "identifier" && hole_of(n, &code.text).is_none() || token) && !words.iter().any(|w| w == t) {
                words.push(t.to_string());
            }
        });
        if crowded {
            return Err(PatternError::TooManyLists);
        }
        words.sort_by_key(|w| std::cmp::Reverse(w.len()));
        let lines = conditions.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
        let conditions = lines.map(|l| Condition::read(l, &code.holes)).collect::<Result<_, _>>()?;
        Ok(Pattern { code, conditions, words })
    }

    /// Whether a file with this text can have a match: asked before it is parsed.
    pub fn may_match(&self, text: &[u8]) -> bool {
        self.words.iter().all(|w| memchr::memmem::find(text, w.as_bytes()).is_some())
    }

    /// The bytes of every match, in the order they begin; `limit` of them at most.
    pub fn find(&self, tree: &Tree, text: &str, limit: usize) -> Vec<Range<usize>> {
        self.hits(tree, text, limit).iter().map(Hit::range).collect()
    }

    fn hits<'t>(&self, tree: &'t Tree, text: &str, limit: usize) -> Vec<Hit<'t>> {
        let mut out: Vec<Hit> = Vec::new();
        let single = self.code.single();
        let sequence = self.code.statements();
        each(tree.root_node(), |n| {
            if out.len() >= limit {
                return;
            }
            match single {
                Some(p) if p.kind_id() == n.kind_id() => {
                    let mut m = Matcher::new(self, text);
                    if let Some(binds) = m.node(p, n, vec![None; self.code.holes.len()]) {
                        self.keep(Hit { nodes: vec![n], binds }, text, &mut out);
                    }
                }
                None if matches!(n.kind(), "module" | "block") => {
                    let all = kids(n);
                    let mut from = 0;
                    while from < all.len() && out.len() < limit {
                        let mut m = Matcher::new(self, text);
                        let found = m.prefix(&sequence, &all[from..], vec![None; self.code.holes.len()]);
                        let Some((binds, used)) = found.filter(|f| f.1 > 0) else {
                            from += 1;
                            continue;
                        };
                        let kept = self.keep(Hit { nodes: all[from..from + used].to_vec(), binds }, text, &mut out);
                        from += if kept { used } else { 1 };
                    }
                }
                _ => {}
            }
        });
        out.sort_by_key(|h| (h.range().start, std::cmp::Reverse(h.range().end)));
        out
    }

    fn keep<'t>(&self, hit: Hit<'t>, text: &str, out: &mut Vec<Hit<'t>>) -> bool {
        let good = self.conditions.iter().all(|c| c.holds(hit.nodes[0], &hit.binds, text));
        if good {
            out.push(hit);
        }
        good
    }
}

struct Matcher<'a> {
    pattern: &'a Pattern,
    text: &'a str,
    steps: usize,
}

/// Something one placeholder can stand for. `*rest` and `key=value` are not one argument.
fn is_one(n: Node) -> bool {
    n.is_named()
        && !matches!(
            n.kind(),
            "keyword_argument"
                | "list_splat"
                | "dictionary_splat"
                | "list_splat_pattern"
                | "dictionary_splat_pattern"
                | "keyword_separator"
                | "positional_separator"
                | "block"
        )
}

impl<'a> Matcher<'a> {
    fn new(pattern: &'a Pattern, text: &'a str) -> Self {
        Self { pattern, text, steps: 0 }
    }

    fn bind<'t>(&self, hole: usize, nodes: Vec<Node<'t>>, mut binds: Binds<'t>) -> Option<Binds<'t>> {
        if let Some(before) = binds[hole].as_ref().filter(|_| self.pattern.code.holes[hole].name != "_") {
            return same(&before.nodes, &nodes, self.text).then_some(binds);
        }
        binds[hole] = Some(Bound { nodes });
        Some(binds)
    }

    /// Whether `t` is what `p` says. The depth is that of the pattern, which is short.
    fn node<'t>(&mut self, p: Node, t: Node<'t>, binds: Binds<'t>) -> Option<Binds<'t>> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return None;
        }
        let code = &self.pattern.code;
        if let Some(hole) = slot(p, &code.text) {
            let statement = p.kind() == "expression_statement";
            // A name of a module is one with its dots.
            let fits = if p.kind() == "dotted_name" { t.kind() == "dotted_name" } else { is_one(t) };
            return if fits || statement && t.is_named() { self.bind(hole, vec![t], binds) } else { None };
        }
        if p.kind_id() != t.kind_id() {
            // `sum(x for x in y)`: the generator stands where the arguments do.
            if p.kind() == "argument_list" && t.kind() == "generator_expression" {
                let args = kids(p);
                let [_, one, _] = args[..] else { return None };
                return self.bind(slot(one, &code.text)?, vec![t], binds);
            }
            return None;
        }
        let words = |n: Node, s: &'a str| s.get(n.byte_range()).unwrap_or("");
        match p.kind() {
            // Any quotes.
            "string_start" => return (prefix(code.text.get(p.byte_range())?) == prefix(words(t, self.text))).then_some(binds),
            "string_end" => return Some(binds),
            "string_content" => return (code.text.get(p.byte_range())? == words(t, self.text)).then_some(binds),
            _ => {}
        }
        if p.child_count() == 0 || t.child_count() == 0 {
            let same = p.child_count() == t.child_count() && code.text.get(p.byte_range())? == words(t, self.text);
            return same.then_some(binds);
        }
        let (ps, ts) = (kids(p), kids(t));
        let (binds, used) = self.list(&ps, &ts, binds, true)?;
        (used == ts.len()).then_some(binds)
    }

    /// The first statements of `ts` that match all of `ps`, and how many they are.
    fn prefix<'t>(&mut self, ps: &[Node], ts: &[Node<'t>], binds: Binds<'t>) -> Option<(Binds<'t>, usize)> {
        self.list(ps, ts, binds, false)
    }

    fn list<'t>(&mut self, ps: &[Node], ts: &[Node<'t>], mut binds: Binds<'t>, whole: bool) -> Option<(Binds<'t>, usize)> {
        let code = &self.pattern.code;
        for (i, p) in ps.iter().enumerate() {
            let many = slot(*p, &code.text).filter(|h| code.holes[*h].many != Many::One);
            let Some(hole) = many else {
                binds = self.node(*p, *ts.get(i)?, binds)?;
                continue;
            };
            let rest = &ts[i.min(ts.len())..];
            let most = rest.iter().take_while(|n| n.is_named()).count();
            let least = usize::from(code.holes[hole].many == Many::Some);
            // The last one takes all there is.
            let last = i + 1 == ps.len();
            let mut tries: Box<dyn Iterator<Item = usize>> = if last { Box::new((least <= most).then_some(most).into_iter()) } else { Box::new(least..=most) };
            return tries.find_map(|n| {
                self.steps += 1;
                if self.steps > MAX_STEPS {
                    return None;
                }
                let binds = self.bind(hole, rest[..n].to_vec(), binds.clone())?;
                let (binds, used) = self.list(&ps[i + 1..], &rest[n..], binds, whole)?;
                (!whole || i + n + used == ts.len()).then_some((binds, i + n + used))
            });
        }
        (!whole || ps.len() == ts.len()).then_some((binds, ps.len()))
    }
}

/// The letters before a string's quotes, `u` left out.
fn prefix(start: &str) -> String {
    let mut p: Vec<char> = start.chars().take_while(char::is_ascii_alphabetic).map(|c| c.to_ascii_lowercase()).filter(|c| *c != 'u').collect();
    p.sort_unstable();
    p.into_iter().collect()
}

/// Whether both are the same code, however it is laid out.
fn same(a: &[Node], b: &[Node], text: &str) -> bool {
    let leaves = |nodes: &[Node]| {
        let mut out: Vec<(u16, Range<usize>)> = Vec::new();
        for n in nodes {
            each(*n, |k| {
                if k.child_count() == 0 && !k.is_extra() {
                    out.push((k.kind_id(), k.byte_range()));
                }
            });
        }
        out
    };
    let (a, b) = (leaves(a), leaves(b));
    a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| a.0 == b.0 && text.get(a.1.clone()) == text.get(b.1.clone()))
}

#[cfg(test)]
#[path = "pattern/tests.rs"]
mod tests;
