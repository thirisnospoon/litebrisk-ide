//! Paths of nodes: `$.users[3].name`, JSON Pointer, a Python expression, XPath; written, read
//! and followed.

use crate::{Format, Kind, Node, Tree, PAGE};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    Key(String),
    Index(usize),
    /// The n-th (from 1) element of this name; `None` when it is the only one.
    Element(String, Option<usize>),
    /// The n-th (from 1) element of any name.
    AnyElement(usize),
    Attribute(String),
    /// The n-th (from 1) piece of text.
    Text(usize),
    /// A comment or an instruction: the child of this index.
    Other(usize),
    /// Of a JSON Pointer: a key or an index.
    Token(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Path,
    Pointer,
    Python,
    XPath,
}

/// Children looked through to number an element among those of its name.
const NEAR: usize = 64 * PAGE;

/// The step from the parent to `n`, as far as `n` alone tells it: enough to find it again.
pub fn step(tree: &Tree, n: &Node) -> Step {
    match (n.kind, &n.key) {
        (Kind::Attribute, _) => Step::Attribute(tree.key(n).unwrap_or_default()),
        (Kind::Element | Kind::Text | Kind::CData | Kind::Comment | Kind::Instruction, _) => Step::Other(n.index),
        (_, Some(_)) => Step::Key(tree.key(n).unwrap_or_default()),
        _ => Step::Index(n.index),
    }
}

/// The steps of a chain from [`Tree::locate`]. For XML each is numbered among its neighbors.
pub fn steps(tree: &Tree, chain: &[Node]) -> Vec<Step> {
    let mut inside = tree.root().clone();
    let mut out = Vec::with_capacity(chain.len());
    // The only value of a JSON file is the file: no step leads to it.
    let skip = tree.format != Format::Xml && tree.format != Format::JsonLines && tree.root().count == 1;
    for (i, n) in chain.iter().enumerate() {
        match tree.format {
            Format::Xml => out.push(xml_step(tree, &inside, n)),
            _ if i == 0 && skip => {}
            _ => out.push(step(tree, n)),
        }
        inside = n.clone();
    }
    out
}

fn xml_step(tree: &Tree, parent: &Node, n: &Node) -> Step {
    let before = |want: &dyn Fn(&Node) -> bool, upto: usize| -> usize {
        let pages = (0..upto.div_ceil(PAGE)).flat_map(|p| tree.page(parent, p));
        pages.take_while(|c| c.index < upto).filter(|c| want(c)).count()
    };
    let is_text = |c: &Node| matches!(c.kind, Kind::Text | Kind::CData);
    match n.kind {
        Kind::Attribute => Step::Attribute(tree.key(n).unwrap_or_default()),
        Kind::Text | Kind::CData => Step::Text(before(&is_text, n.index) + 1),
        Kind::Element => {
            let name = tree.key(n).unwrap_or_default();
            if n.index > NEAR {
                return Step::AnyElement(before(&|c| c.kind == Kind::Element, n.index) + 1);
            }
            let same = |c: &Node| c.kind == Kind::Element && tree.key(c).as_deref() == Some(&name);
            let at = before(&same, n.index) + 1;
            // The only one of its name has no number: is there another one after it?
            let more = at > 1 || (n.index / PAGE..parent.count.min(NEAR).div_ceil(PAGE)).flat_map(|p| tree.page(parent, p)).any(|c| c.index > n.index && same(&c)) || parent.count > NEAR;
            Step::Element(name, more.then_some(at))
        }
        _ => Step::Other(n.index),
    }
}

fn is_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '$') && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '-'))
}

fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

pub fn write(steps: &[Step], style: Style) -> String {
    let mut out = String::from(match style {
        Style::Path => "$",
        Style::Python => "data",
        Style::Pointer | Style::XPath => "",
    });
    for s in steps {
        match (style, s) {
            (Style::Path, Step::Key(k) | Step::Token(k) | Step::Element(k, None)) if is_name(k) => {
                out.push('.');
                out.push_str(k);
            }
            (Style::Path | Style::Python, Step::Index(i) | Step::Other(i)) => out.push_str(&format!("[{i}]")),
            (Style::Path | Style::Python, Step::Key(k) | Step::Token(k) | Step::Attribute(k) | Step::Element(k, _)) => out.push_str(&format!("[{}]", quoted(k))),
            (Style::Pointer, Step::Key(k) | Step::Token(k)) => {
                out.push('/');
                out.push_str(&k.replace('~', "~0").replace('/', "~1"));
            }
            (Style::Pointer, Step::Index(i)) => out.push_str(&format!("/{i}")),
            (_, Step::Element(n, None)) => out.push_str(&format!("/{n}")),
            (_, Step::Element(n, Some(i))) => out.push_str(&format!("/{n}[{i}]")),
            (_, Step::AnyElement(i)) => out.push_str(&format!("/*[{i}]")),
            (_, Step::Attribute(n)) => out.push_str(&format!("/@{n}")),
            (_, Step::Text(i)) => out.push_str(&format!("/text()[{i}]")),
            (_, Step::Other(i) | Step::Index(i)) => out.push_str(&format!("/node()[{}]", i + 1)),
            (_, Step::Key(k) | Step::Token(k)) => out.push_str(&format!("/{k}")),
        }
    }
    out
}

/// A step in short, for breadcrumbs.
pub fn label(s: &Step) -> String {
    match s {
        Step::Key(k) | Step::Token(k) => k.clone(),
        Step::Index(i) => format!("[{i}]"),
        s => write(std::slice::from_ref(s), Style::XPath).trim_start_matches('/').to_string(),
    }
}

/// Reads a path in any of the styles. `None`: it is not one.
pub fn read(text: &str, format: Format) -> Option<Vec<Step>> {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix('/') {
        return if format == Format::Xml { read_xpath(rest) } else { Some(rest.split('/').map(|s| Step::Token(s.replace("~1", "/").replace("~0", "~"))).collect()) };
    }
    if format == Format::Xml {
        return None;
    }
    let mut rest = match t.strip_prefix('$') {
        Some(r) => r,
        // `.a.b`, `[0].x`, `data["a"]`, `a.b[0]`.
        None if t.starts_with(['.', '[']) => t,
        None => {
            let end = t.find(['.', '['])?;
            if !is_name(&t[..end]) {
                return None;
            }
            // A name before `["…"]` is a variable; before `.b` or `[0]` a key.
            if t[end..].starts_with("[\"") || t[end..].starts_with("['") {
                &t[end..]
            } else {
                return read(&format!("$.{t}"), format);
            }
        }
    };
    let mut out = Vec::new();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('.') {
            let end = r.find(['.', '[']).unwrap_or(r.len());
            if end == 0 {
                return None;
            }
            out.push(Step::Key(r[..end].to_string()));
            rest = &r[end..];
            continue;
        }
        let r = rest.strip_prefix('[')?;
        let quote = r.chars().next().filter(|c| matches!(c, '"' | '\''));
        let end = match quote {
            None => r.find(']')?,
            Some(q) => {
                let mut escaped = false;
                let close = r.char_indices().skip(1).find(|(_, c)| {
                    let end = *c == q && !escaped;
                    escaped = *c == '\\' && !escaped;
                    end
                });
                close?.0 + 1
            }
        };
        let inner = &r[..end];
        out.push(match quote {
            Some(_) => Step::Key(crate::json::decode(inner)),
            None => Step::Index(inner.trim().parse().ok()?),
        });
        rest = r[end..].strip_prefix(']')?;
    }
    (!out.is_empty() || t == "$").then_some(out)
}

fn read_xpath(rest: &str) -> Option<Vec<Step>> {
    let mut out = Vec::new();
    for part in rest.split('/').filter(|p| !p.is_empty()) {
        if let Some(a) = part.strip_prefix('@') {
            out.push(Step::Attribute(a.to_string()));
            continue;
        }
        let (name, n) = match part.split_once('[') {
            Some((name, n)) => (name, Some(n.strip_suffix(']')?.trim().parse::<usize>().ok().filter(|n| *n > 0)?)),
            None => (part, None),
        };
        out.push(match name {
            "*" => Step::AnyElement(n.unwrap_or(1)),
            "text()" => Step::Text(n.unwrap_or(1)),
            "node()" => Step::Other(n.unwrap_or(1) - 1),
            _ => Step::Element(name.to_string(), n),
        });
    }
    Some(out)
}

/// The child a step leads to. Goes through the children: for a background thread when there
/// may be very many.
pub fn child(tree: &Tree, parent: &Node, step: &Step) -> Option<Node> {
    let at = |i: usize| (i < parent.count).then(|| tree.page(parent, i / PAGE).into_iter().nth(i % PAGE)).flatten();
    let all = || (0..parent.count.div_ceil(PAGE)).flat_map(|p| tree.page(parent, p));
    // Of a repeated key the last one counts, as for a reader of the file.
    let keyed = |k: &str| all().filter(|c| c.key.is_some() && tree.key(c).as_deref() == Some(k)).last();
    match step {
        Step::Key(k) => keyed(k),
        Step::Index(i) | Step::Other(i) => at(*i),
        Step::Token(t) if parent.kind == Kind::Object => keyed(t),
        Step::Token(t) => at(t.parse().ok()?),
        Step::Element(name, n) => all().filter(|c| c.kind == Kind::Element && tree.key(c).as_deref() == Some(name)).nth(n.unwrap_or(1) - 1),
        Step::AnyElement(n) => all().filter(|c| c.kind == Kind::Element).nth(n - 1),
        Step::Attribute(name) => all().take_while(|c| c.kind == Kind::Attribute).find(|c| tree.key(c).as_deref() == Some(name)),
        Step::Text(n) => all().filter(|c| matches!(c.kind, Kind::Text | Kind::CData)).nth(n - 1),
    }
}

/// The nodes a path goes through. `Err`: how many of its steps could be followed.
pub fn follow(tree: &Tree, steps: &[Step]) -> Result<Vec<Node>, usize> {
    let mut inside = tree.root().clone();
    let mut chain = Vec::new();
    if tree.format != Format::Xml && tree.format != Format::JsonLines && tree.root().count == 1 {
        inside = tree.top();
        chain.push(inside.clone());
    }
    for (i, s) in steps.iter().enumerate() {
        inside = child(tree, &inside, s).ok_or(i)?;
        chain.push(inside.clone());
    }
    Ok(chain)
}
