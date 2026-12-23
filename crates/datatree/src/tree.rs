//! The tree over a text: the large containers from one reading of it, the rest on demand.

use crate::reader::Event;
use crate::{json, xml, Format, Job, Kind, Node, Source};
use configs::tree as parsed;
use std::ops::Range;

/// Children are given by so many at once.
pub const PAGE: usize = 64;
/// Containers from this size on are in the index.
const BIG: usize = 64 << 10;
/// The outline of the document has so many parts.
pub const SLICES: usize = 240;
/// YAML and TOML are parsed whole up to this size.
pub const MAX_PARSED: usize = 8 << 20;
/// Their parser goes down as deep as the text is nested.
const MAX_PARSED_DEPTH: usize = 200;

/// Something wrong with the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub at: usize,
    pub message: &'static str,
}

/// The first problems, and how many there are.
#[derive(Clone, Debug, Default)]
pub struct Problems {
    pub first: Vec<Problem>,
    pub count: usize,
}

impl Problems {
    pub(crate) fn add(&mut self, at: usize, message: &'static str) {
        self.count += 1;
        if self.first.len() < 20 {
            self.first.push(Problem { at, message });
        }
    }
}

/// What one reading of the text counted.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// Values, the containers among them too.
    pub values: usize,
    pub depth: usize,
    /// The deepest nesting in each part of the text.
    pub outline: Vec<u32>,
    /// Comments of JSON, which are no values.
    pub comments: usize,
}

/// A large container: where its pages of children begin.
#[derive(Debug)]
struct Big {
    start: usize,
    end: usize,
    count: usize,
    pages: Vec<usize>,
}

pub struct Tree {
    pub format: Format,
    pub(crate) src: Source,
    root: Node,
    /// By their starts. That of the root is the first.
    bigs: Vec<Big>,
    pub stats: Stats,
    pub problems: Problems,
    /// YAML and TOML: every node with its children.
    whole: Option<Vec<(Node, Vec<u32>)>>,
}

/// One of the readers.
pub(crate) enum Scan<'a> {
    Json(json::Scan<'a>),
    Xml(xml::Scan<'a>),
}

impl Scan<'_> {
    pub fn next(&mut self) -> Option<Event> {
        match self {
            Scan::Json(s) => s.next(),
            Scan::Xml(s) => s.next(),
        }
    }

    pub fn skip(&mut self, end: usize) {
        match self {
            Scan::Json(s) => s.skip(end),
            Scan::Xml(s) => s.skip(end),
        }
    }

    pub fn slice(&self, range: Range<usize>) -> std::borrow::Cow<'_, [u8]> {
        match self {
            Scan::Json(s) => s.r.slice(range),
            Scan::Xml(s) => s.r.slice(range),
        }
    }

    fn problems(self) -> Problems {
        match self {
            Scan::Json(s) => s.problems,
            Scan::Xml(s) => s.problems,
        }
    }
}

/// A container being read.
struct Frame {
    start: usize,
    count: usize,
    pages: Vec<usize>,
}

impl Frame {
    fn child(&mut self, at: usize) {
        if self.count.is_multiple_of(PAGE) {
            self.pages.push(at);
        }
        self.count += 1;
    }
}

/// Looks at the children of a container that has just been opened, up to its end.
#[derive(Default)]
struct Inside {
    count: usize,
    others: usize,
    text: Option<Range<usize>>,
}

impl Inside {
    fn child(&mut self, kind: Kind, span: Range<usize>) {
        self.count += 1;
        if kind != Kind::Attribute {
            self.others += 1;
            self.text = Some(span).filter(|_| self.others == 1 && matches!(kind, Kind::Text | Kind::CData));
        }
    }

    fn end(self, n: &mut Node, end: usize) {
        (n.end, n.count) = (end, self.count);
        n.text = self.text.filter(|_| n.kind == Kind::Element);
    }
}

fn key_start(key: &Option<Range<usize>>, start: usize) -> usize {
    key.as_ref().map_or(start, |k| k.start.min(start))
}

impl Tree {
    /// Reads the text through. For a background thread; `None` when the job was cancelled.
    pub fn read(src: Source, format: Format, job: &Job) -> Option<Result<Tree, String>> {
        if src.unit() != 1 {
            return Some(Err("The file is in UTF-16. Convert it to UTF-8 to see it as a tree".into()));
        }
        if !format.any_size() {
            return Some(Self::parse(src, format));
        }
        let len = src.len();
        let mut tree = Tree { format, root: Node::new(None, 0..len, Kind::Root), src, bigs: Vec::new(), stats: Stats::default(), problems: Problems::default(), whole: None };
        let mut stats = Stats { outline: vec![0; SLICES], ..Stats::default() };
        let mut bigs = Vec::new();
        let mut open = vec![Frame { start: 0, count: 0, pages: Vec::new() }];
        let mut scan = tree.scan_all();
        let mut n = 0usize;
        while let Some(e) = scan.next() {
            n += 1;
            let (key, start) = match e {
                Event::Close { end } => {
                    let Some(f) = open.pop() else { break };
                    if end - f.start >= BIG || open.is_empty() {
                        bigs.push(Big { start: f.start, end, count: f.count, pages: f.pages });
                    }
                    continue;
                }
                Event::Open { ref key, start, .. } => (key, start),
                Event::Leaf { ref key, ref span, .. } => (key, span.start),
            };
            if n.is_multiple_of(4096) {
                if job.cancelled() {
                    return None;
                }
                job.set_done(start);
            }
            if let Some(f) = open.last_mut() {
                f.child(key_start(key, start));
            }
            stats.values += 1;
            stats.depth = stats.depth.max(open.len());
            let slice = &mut stats.outline[(start as u128 * SLICES as u128 / len.max(1) as u128) as usize % SLICES];
            *slice = (*slice).max(open.len() as u32);
            if let Event::Open { start, .. } = e {
                open.push(Frame { start, count: 0, pages: Vec::new() });
            }
        }
        if let Scan::Json(s) = &scan {
            stats.comments = s.comments;
        }
        tree.problems = scan.problems();
        // The root closes last, and it goes before a value at the same place.
        bigs.reverse();
        if let Some((root, rest)) = bigs.split_first_mut() {
            tree.root.count = root.count;
            rest.sort_unstable_by_key(|b| b.start);
        }
        (tree.bigs, tree.stats) = (bigs, stats);
        Some(Ok(tree))
    }

    fn parse(src: Source, format: Format) -> Result<Tree, String> {
        if src.len() > MAX_PARSED {
            return Err(format!("{} files are shown as a tree up to {} MB", format.name(), MAX_PARSED >> 20));
        }
        let text = src.text(0..src.len());
        if text.len() != src.len() {
            return Err("The text is not UTF-8".into());
        }
        if nesting(&text) > MAX_PARSED_DEPTH {
            return Err(format!("Nested deeper than {MAX_PARSED_DEPTH} levels"));
        }
        let kind = if format == Format::Yaml { parsed::Format::Yaml } else { parsed::Format::Toml };
        let value = parsed::parse(kind, &text);
        if value.is_none() && !text.lines().all(|l| l.trim().is_empty() || l.trim_start().starts_with('#')) {
            return Err(match format {
                Format::Yaml => "The YAML has an error, or several documents".into(),
                _ => "The TOML has an error".into(),
            });
        }
        let mut stats = Stats { outline: vec![0; SLICES], ..Stats::default() };
        let mut all = vec![(Node::new(None, 0..text.len(), Kind::Root), Vec::new())];
        // (value, its key, the parent's id, depth)
        let mut left: Vec<(parsed::Node, Option<Range<usize>>, u32, usize)> = value.into_iter().map(|v| (v, None, 0, 1)).collect();
        while let Some((v, key, parent, depth)) = left.pop() {
            let id = all.len() as u32;
            stats.values += 1;
            stats.depth = stats.depth.max(depth);
            let slice = &mut stats.outline[(v.range.start * SLICES / text.len().max(1)).min(SLICES - 1)];
            *slice = (*slice).max(depth as u32);
            let mut n = Node::new(key, v.range.clone(), Kind::Other);
            (n.id, n.index) = (id, all[parent as usize].1.len());
            all[parent as usize].1.push(id);
            all[parent as usize].0.count += 1;
            let mut children = Vec::new();
            n.kind = match v.value {
                parsed::Value::Null if v.range.is_empty() => Kind::Missing,
                parsed::Value::Null => Kind::Null,
                parsed::Value::Bool(_) => Kind::Bool,
                parsed::Value::Number(_) => Kind::Number,
                parsed::Value::Text(_) => Kind::String,
                parsed::Value::Unknown => Kind::Other,
                parsed::Value::Seq(s) => {
                    children.extend(s.into_iter().map(|v| (v, None, id, depth + 1)));
                    Kind::Array
                }
                parsed::Value::Map(m) => {
                    children.extend(m.into_iter().map(|p| (p.value, Some(p.key_range), id, depth + 1)));
                    Kind::Object
                }
            };
            // The first child is taken next.
            left.extend(children.into_iter().rev());
            all.push((n, Vec::new()));
        }
        let root = all[0].0.clone();
        Ok(Tree { format, src, root, bigs: Vec::new(), stats, problems: Problems::default(), whole: Some(all) })
    }

    pub fn source(&self) -> &Source {
        &self.src
    }

    /// The whole text as a node.
    pub fn root(&self) -> &Node {
        &self.root
    }

    /// What the view begins with: the only value of the text, or the text with its values.
    pub fn top(&self) -> Node {
        if self.root.count == 1 && self.format != Format::JsonLines {
            if let Some(n) = self.page(&self.root, 0).pop() {
                return n;
            }
        }
        self.root.clone()
    }

    /// The nodes of a text that was parsed whole, the root left out.
    pub(crate) fn parsed(&self) -> Option<impl Iterator<Item = &Node>> {
        self.whole.as_ref().map(|all| all.iter().skip(1).map(|n| &n.0))
    }

    pub(crate) fn scan_all(&self) -> Scan<'_> {
        let range = 0..self.src.len();
        match self.format {
            Format::Xml => Scan::Xml(xml::Scan::new(&self.src, range, None)),
            _ => Scan::Json(json::Scan::new(&self.src, range, Kind::Root)),
        }
    }

    /// From a child of `n` that begins at `from`; or from the first child.
    fn scan_in(&self, n: &Node, from: Option<usize>) -> Scan<'_> {
        let range = from.unwrap_or(n.start)..n.end;
        let mut scan = match self.format {
            Format::Xml => Scan::Xml(xml::Scan::new(&self.src, range, n.key.clone().filter(|_| from.is_some()))),
            _ => Scan::Json(json::Scan::new(&self.src, range, if from.is_some() { n.kind } else { Kind::Root })),
        };
        if from.is_none() && n.kind != Kind::Root {
            scan.next();
        }
        scan
    }

    fn big(&self, n: &Node) -> Option<&Big> {
        if n.kind == Kind::Root {
            return self.bigs.first();
        }
        self.big_at(n.start).filter(|_| n.kind.is_container())
    }

    fn big_at(&self, start: usize) -> Option<&Big> {
        let rest = self.bigs.get(1..)?;
        rest.binary_search_by_key(&start, |b| b.start).ok().map(|i| &rest[i])
    }

    /// Children `p * PAGE ..` of a container, [`PAGE`] of them at most.
    pub fn page(&self, n: &Node, p: usize) -> Vec<Node> {
        if let Some(all) = &self.whole {
            let kids = &all[n.id as usize].1;
            return kids.iter().skip(p * PAGE).take(PAGE).map(|k| all[*k as usize].0.clone()).collect();
        }
        if !n.kind.is_container() || p * PAGE >= n.count {
            return Vec::new();
        }
        let from = self.big(n).and_then(|b| b.pages.get(p)).copied();
        // A page may begin among the attributes, inside the tag: from the start then.
        let from = from.filter(|&f| p > 0 && (self.format != Format::Xml || self.src.bytes(f..f + 1) == b"<" || self.after_tag(n, f)));
        let mut scan = self.scan_in(n, from);
        let mut index = if from.is_some() { p * PAGE } else { 0 };
        let mut out: Vec<Node> = Vec::new();
        while let Some(e) = scan.next() {
            let mut c = match e {
                Event::Close { .. } => break,
                Event::Leaf { key, span, kind } => Node::new(key, span, kind),
                Event::Open { key, start, kind } => {
                    let mut c = Node::new(key, start..start, kind);
                    self.finish(&mut scan, &mut c);
                    c
                }
            };
            if index >= p * PAGE {
                c.index = index;
                out.push(c);
            }
            index += 1;
            if out.len() == PAGE {
                break;
            }
        }
        out
    }

    /// Whether `at` is in the content of the element, not in its tag.
    fn after_tag(&self, n: &Node, at: usize) -> bool {
        let mut scan = self.scan_in(n, None);
        while let Some(Event::Leaf { kind: Kind::Attribute, span, .. }) = scan.next() {
            if span.end > at {
                return false;
            }
        }
        true
    }

    /// The text of an element that has nothing else but attributes. Reads no further than that
    /// takes: what is inside its children does not matter.
    fn only_text(&self, n: &Node) -> Option<Range<usize>> {
        if n.kind != Kind::Element {
            return None;
        }
        let mut scan = self.scan_in(n, None);
        let mut text = None;
        loop {
            match scan.next()? {
                Event::Leaf { kind: Kind::Attribute, .. } => {}
                Event::Leaf { kind: Kind::Text | Kind::CData, span, .. } if text.is_none() => text = Some(span),
                Event::Close { .. } => return text,
                _ => return None,
            }
        }
    }

    /// Finds the end of the container that was just opened, and what it has.
    fn finish(&self, scan: &mut Scan, n: &mut Node) {
        if let Some(b) = self.big_at(n.start) {
            (n.end, n.count) = (b.end, b.count);
            scan.skip(b.end);
            n.text = self.only_text(n);
            return;
        }
        let (mut inside, mut depth) = (Inside::default(), 0usize);
        while let Some(e) = scan.next() {
            match e {
                Event::Close { end } if depth == 0 => return inside.end(n, end),
                Event::Close { .. } => depth -= 1,
                Event::Leaf { kind, span, .. } => {
                    if depth == 0 {
                        inside.child(kind, span);
                    }
                }
                Event::Open { start, kind, .. } => {
                    if depth == 0 {
                        inside.child(kind, start..start);
                    }
                    depth += 1;
                }
            }
        }
    }

    /// The nodes from the top of the text down to the innermost one at `at`.
    pub fn locate(&self, at: usize) -> Vec<Node> {
        if self.whole.is_some() {
            return self.locate_parsed(at);
        }
        let mut chain: Vec<Node> = Vec::new();
        let mut inside = self.root.clone();
        loop {
            let Some(b) = self.big(&inside) else { return chain };
            let p = b.pages.partition_point(|s| *s <= at).saturating_sub(1);
            let Some(c) = self.page(&inside, p).into_iter().take_while(|c| c.extent().start <= at).last() else { return chain };
            if !self.holds(&c, at) {
                return chain;
            }
            if self.big(&c).is_none() {
                self.locate_small(c, at, &mut chain);
                return chain;
            }
            chain.push(c.clone());
            inside = c;
        }
    }

    /// Whether a caret at `at` is in the node; right behind a value of JSON counts.
    fn holds(&self, n: &Node, at: usize) -> bool {
        at < n.end || (at == n.end && self.format != Format::Xml)
    }

    /// Goes on inside a container that is not in the index: one reading of it.
    fn locate_small(&self, c: Node, at: usize, chain: &mut Vec<Node>) {
        if !c.kind.is_container() || c.count == 0 {
            return chain.push(c);
        }
        let mut scan = self.scan_in(&c, None);
        let mut open = vec![(Node { count: 0, text: None, ..c }, Inside::default())];
        // The chain with how much of it is still open.
        let mut found: Option<Vec<Node>> = None;
        let nodes = |open: &[(Node, Inside)]| -> Vec<Node> { open.iter().map(|o| o.0.clone()).collect() };
        while let Some(e) = scan.next() {
            let mut child = match e {
                Event::Close { end } => {
                    let Some((mut n, inside)) = open.pop() else { break };
                    inside.end(&mut n, end);
                    match &mut found {
                        Some(f) => {
                            if let Some(x) = f.get_mut(open.len()).filter(|x| x.start == n.start) {
                                *x = n;
                            }
                        }
                        None if self.holds(&n, at) => {
                            let mut f = nodes(&open);
                            f.push(n);
                            found = Some(f);
                        }
                        None => {}
                    }
                    if open.is_empty() {
                        break;
                    }
                    continue;
                }
                Event::Leaf { key, span, kind } => Node::new(key, span, kind),
                Event::Open { key, start, kind } => Node::new(key, start..start, kind),
            };
            if found.is_none() && child.extent().start > at {
                found = Some(nodes(&open));
            }
            if let Some((_, inside)) = open.last_mut() {
                child.index = inside.count;
                inside.child(child.kind, child.start..child.end);
            }
            if child.kind.is_container() {
                open.push((child, Inside::default()));
            } else if found.is_none() && self.holds(&child, at) {
                let mut f = nodes(&open);
                f.push(child);
                found = Some(f);
            }
        }
        chain.extend(found.unwrap_or_default());
    }

    fn locate_parsed(&self, at: usize) -> Vec<Node> {
        let Some(all) = &self.whole else { return Vec::new() };
        let mut chain = Vec::new();
        let mut inside = 0u32;
        loop {
            let kids = all[inside as usize].1.iter().map(|k| &all[*k as usize].0);
            // The parts of a table of TOML may stand anywhere: the closest one that has it.
            let Some(c) = kids.filter(|c| c.extent().start <= at && at <= c.end).max_by_key(|c| c.extent().start) else { return chain };
            chain.push(c.clone());
            inside = c.id;
        }
    }

    // --- Text ------------------------------------------------------------------------------

    /// The bytes of a range as text, cut after `max` bytes. True: there is more.
    pub fn raw(&self, range: Range<usize>, max: usize) -> (String, bool) {
        let cut = range.len() > max;
        let end = if cut { self.src.floor(range.start + max) } else { range.end };
        (self.src.text(range.start..end.max(range.start)), cut)
    }

    /// The key as a reader of the format sees it.
    pub fn key(&self, n: &Node) -> Option<String> {
        let raw = self.raw(n.key.clone()?, 4096).0;
        Some(self.key_text(&raw))
    }

    pub(crate) fn key_text(&self, raw: &str) -> String {
        match self.format {
            Format::Xml => raw.to_string(),
            _ if raw.starts_with(['"', '\'']) => self.string_text(raw),
            _ => raw.to_string(),
        }
    }

    fn string_text(&self, raw: &str) -> String {
        match self.format {
            Format::Yaml => crate::convert::yaml_scalar(raw),
            Format::Toml => crate::convert::toml_string(raw),
            _ => json::decode(raw),
        }
    }

    /// The value as a reader of the format sees it: a string without its quotes and escapes.
    /// True: it is longer than `max` bytes and was cut.
    pub fn value(&self, n: &Node, max: usize) -> (String, bool) {
        let (raw, cut) = self.raw(n.text.clone().unwrap_or(n.start..n.end), max);
        (self.value_text(if n.text.is_some() { Kind::Text } else { n.kind }, &raw), cut)
    }

    pub(crate) fn value_text(&self, kind: Kind, raw: &str) -> String {
        match kind {
            Kind::String => self.string_text(raw),
            Kind::Attribute => {
                let quote = raw.chars().next().filter(|c| matches!(c, '"' | '\''));
                xml::unescape(quote.map_or(raw, |q| raw[1..].strip_suffix(q).unwrap_or(&raw[1..])))
            }
            Kind::Text if raw.starts_with("<![CDATA[") => raw["<![CDATA[".len()..].trim_end_matches("]]>").to_string(),
            Kind::Text => xml::unescape(raw),
            Kind::CData => raw.strip_prefix("<![CDATA[").unwrap_or(raw).trim_end_matches("]]>").to_string(),
            Kind::Comment => raw.trim_start_matches("<!--").trim_end_matches("-->").trim().to_string(),
            _ => raw.to_string(),
        }
    }
}

/// How deep a text of YAML or TOML may be nested, looking at brackets and `- - -` only.
pub(crate) fn nesting(text: &str) -> usize {
    let (mut depth, mut most) = (0usize, 0);
    for line in text.lines() {
        let marks = line.trim_start().split(' ').take_while(|w| matches!(*w, "-" | "?" | "")).filter(|w| !w.is_empty()).count();
        // A level of a block takes a space at least.
        let indent = line.len() - line.trim_start().len();
        most = most.max(marks + indent / 2);
        for c in line.bytes() {
            match c {
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            most = most.max(depth);
        }
    }
    most
}
