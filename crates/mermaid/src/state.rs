//! `stateDiagram`: read by lines into the same graph as a flowchart.

use crate::graph::{Builder, Direction, Edge, End, Form, Graph, Line, Tip};
use crate::text::{Label, Lines, SMALL};
use crate::{Error, Measure};
use std::collections::HashMap;

pub fn parse(body: Lines, measure: Measure) -> Result<Graph, Error> {
    let mut b = Builder::new(Direction::Down, measure);
    let mut texts: HashMap<usize, String> = HashMap::new();
    let mut last = 1;
    let mut statements = body.statements();
    while let Some((n, s)) = statements.next() {
        last = n;
        let word = s.split_whitespace().next().unwrap_or(s);
        match word {
            "classDef" | "class" | "style" | "click" | "hide" | "scale" | "accTitle:" | "accDescr:" => {}
            "direction" => {
                let d = Direction::parse(s[word.len()..].trim()).ok_or(Error::Line(n))?;
                // A group's own direction is only a hint.
                if !b.in_group() {
                    b.set_direction(d);
                }
            }
            "}" if s == "}" => {
                if !b.close_group() {
                    return Err(Error::Line(n));
                }
            }
            "note" => {
                let (target, text) = note(s[word.len()..].trim()).ok_or(Error::Line(n))?;
                let text = match text {
                    Some(t) => t.to_string(),
                    // Lines up to `end note`.
                    None => {
                        let mut lines = Vec::new();
                        loop {
                            match statements.next().ok_or(Error::Line(n))? {
                                (_, "end note") => break lines.join("<br>"),
                                (_, l) => lines.push(l),
                            }
                        }
                    }
                };
                let to = state(&mut b, target, Form::Round).filter(|_| target != "[*]").ok_or(Error::Line(n))??;
                let from = b.node(&format!("note {n}"), Form::Note)?;
                b.set_text(from, &text)?;
                let line = Edge { from: End::Node(0), to: End::Node(0), label: None, line: Line::Dotted, tail: Tip::None, head: Tip::None, length: 1 };
                b.edge(to, from, line)?;
            }
            "state" => declare(&mut b, &mut texts, s[word.len()..].trim()).ok_or(Error::Line(n))??,
            _ if s.contains("-->") => {
                let (from, rest) = s.split_once("-->").ok_or(Error::Line(n))?;
                let (to, text) = match split_text(rest) {
                    Some((to, text)) => (to, Some(text)),
                    None => (rest, None),
                };
                let from = state(&mut b, from, Form::Start).ok_or(Error::Line(n))??;
                let to = state(&mut b, to, Form::End).ok_or(Error::Line(n))??;
                let label = text.map(|t| Label::of(t, SMALL, measure)).transpose()?.filter(|l| !l.is_empty());
                b.edge(from, to, Edge { from: End::Node(0), to: End::Node(0), label, line: Line::Solid, tail: Tip::None, head: Tip::Arrow, length: 1 })?;
            }
            _ => {
                let (id, text) = match split_text(s) {
                    Some((id, text)) => (id, Some(text)),
                    None => (s, None),
                };
                if id.contains("[*]") {
                    return Err(Error::Line(n));
                }
                let node = state(&mut b, id, Form::Round).ok_or(Error::Line(n))??;
                if let Some(t) = text {
                    describe(&mut b, &mut texts, node, t)?;
                }
            }
        }
    }
    if b.in_group() {
        return Err(Error::Line(last));
    }
    b.finish().ok_or(Error::Line(last))
}

/// After `note`: `right of id : text`, or `left of id` with the text in the next lines. The
/// layout puts a note after its state, whatever the side.
fn note(s: &str) -> Option<(&str, Option<&str>)> {
    let rest = s.strip_prefix("right of ").or(s.strip_prefix("left of "))?;
    Some(match split_text(rest) {
        Some((id, text)) => (id.trim(), Some(text)),
        None => (rest.trim(), None),
    })
}

/// `id : text`, not taking `:::class` for one.
fn split_text(s: &str) -> Option<(&str, &str)> {
    let at = s.char_indices().find(|&(i, c)| c == ':' && !s[i..].starts_with("::") && !s[..i].ends_with(':'))?.0;
    Some((&s[..at], &s[at + 1..]))
}

/// The state a statement names; `[*]` is the start or the end of its group, as `star` says.
/// None when it is not a name.
fn state(b: &mut Builder, raw: &str, star: Form) -> Option<Result<usize, Error>> {
    let id = raw.trim();
    let id = id.split_once(":::").map_or(id, |(id, _)| id);
    if id == "[*]" {
        let name = format!("[*] {} {}", b.scope(), star == Form::Start);
        return Some(b.node(&name, star).inspect(|&n| b.set_form(n, star)));
    }
    let name = !id.is_empty() && id != "note" && id.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
    // A lone `--` separates concurrent regions, which are not drawn.
    (name && id.contains(char::is_alphanumeric)).then(|| b.node(id, Form::Round))
}

/// Several descriptions of a state are its lines.
fn describe(b: &mut Builder, texts: &mut HashMap<usize, String>, node: usize, text: &str) -> Result<(), Error> {
    let t = texts.entry(node).or_default();
    if !t.is_empty() {
        t.push_str("<br>");
    }
    t.push_str(text.trim());
    b.set_text(node, t)
}

/// After `state`: `id`, `id {`, `"text" as id`, `"text" as id {`, `id <<choice>>`.
fn declare(b: &mut Builder, texts: &mut HashMap<usize, String>, s: &str) -> Option<Result<(), Error>> {
    let (s, group) = match s.strip_suffix('{') {
        Some(s) => (s.trim(), true),
        None => (s, false),
    };
    let (id, text) = match s.strip_prefix('"') {
        Some(rest) => {
            let (text, id) = rest.split_once('"')?;
            (id.trim().strip_prefix("as ")?.trim(), Some(text))
        }
        None => (s, None),
    };
    if group {
        let ok = !id.is_empty() && !id.contains(char::is_whitespace);
        return ok.then(|| b.open_group(id, text.unwrap_or(id)));
    }
    let (id, form) = match id.split_once("<<") {
        Some((id, kind)) => {
            let form = match kind.strip_suffix(">>")?.trim() {
                "choice" => Form::Rhombus,
                "fork" | "join" => Form::Bar,
                _ => return None,
            };
            (id, Some(form))
        }
        None => (id, None),
    };
    let node = match state(b, id, Form::Start)? {
        Ok(n) => n,
        Err(e) => return Some(Err(e)),
    };
    if let Some(f) = form {
        b.set_form(node, f);
        // A choice is an empty diamond.
        return Some(b.set_text(node, ""));
    }
    Some(text.map_or(Ok(()), |t| describe(b, texts, node, t)))
}
