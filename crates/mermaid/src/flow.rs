//! `graph` / `flowchart`: read with a cursor, because a quoted text may go over several lines
//! and a statement ends at a line break or a `;`.

use crate::graph::{Builder, Direction, Edge, End, Form, Graph, Line, Tip};
use crate::text::{line_of, Label, Lines, SMALL};
use crate::{Error, Measure, MAX_EDGES};

pub fn parse(body: Lines, direction: Direction, measure: Measure) -> Result<Graph, Error> {
    let mut p = Parser { s: body.text, at: body.at, b: Builder::new(direction, measure), measure };
    p.statements()?;
    let last = line_of(p.s, p.s.trim_end().len());
    if p.b.in_group() {
        return Err(Error::Line(last));
    }
    p.b.finish().ok_or(Error::Line(last))
}

struct Parser<'a> {
    s: &'a str,
    at: usize,
    b: Builder<'a>,
    measure: Measure<'a>,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bad<T>(&self) -> Result<T, Error> {
        Err(Error::Line(line_of(self.s, self.at)))
    }

    fn eat(&mut self, token: &str) -> bool {
        let found = self.rest().starts_with(token);
        if found {
            self.at += token.len();
        }
        found
    }

    /// Skips characters while `f` holds and returns them.
    fn take(&mut self, f: impl Fn(char) -> bool) -> &'a str {
        let rest = self.rest();
        let end = rest.find(|c| !f(c)).unwrap_or(rest.len());
        self.at += end;
        &rest[..end]
    }

    fn spaces(&mut self) {
        self.take(|c| c.is_whitespace() && c != '\n');
    }

    /// The rest of the statement, quoted parts whole.
    fn line(&mut self) -> &'a str {
        let mut quoted = false;
        let rest = self.rest();
        let end = rest
            .char_indices()
            .find(|(_, c)| {
                quoted ^= *c == '"';
                *c == '\n' || (*c == ';' && !quoted)
            })
            .map_or(rest.len(), |(i, _)| i);
        self.at += end;
        rest[..end].trim()
    }

    fn statements(&mut self) -> Result<(), Error> {
        loop {
            self.take(|c| c.is_whitespace() || c == ';');
            if self.rest().is_empty() {
                return Ok(());
            }
            let rest = self.rest();
            let word = &rest[..rest.find(|c: char| c.is_whitespace() || matches!(c, ';' | ':')).unwrap_or(rest.len())];
            match word {
                "subgraph" => {
                    self.at += word.len();
                    self.subgraph()?;
                }
                "end" => {
                    self.at += word.len();
                    if !self.b.close_group() {
                        return self.bad();
                    }
                }
                // Looks, links and descriptions; a group's own direction is only a hint.
                "classDef" | "class" | "style" | "linkStyle" | "click" | "direction" | "accTitle" => {
                    self.line();
                }
                "accDescr" => {
                    if self.line().ends_with('{') {
                        self.take(|c| c != '}');
                        self.eat("}");
                    }
                }
                _ => self.edges()?,
            }
            // Nothing else on the statement's line.
            self.spaces();
            if !matches!(self.peek(), None | Some('\n' | ';')) {
                return self.bad();
            }
        }
    }

    /// `subgraph id [Title]`, `subgraph Title`, `subgraph "Title"` or no name at all.
    fn subgraph(&mut self) -> Result<(), Error> {
        let line = self.line();
        let (id, title) = match line.find('[') {
            Some(i) if line.ends_with(']') => (line[..i].trim(), line[i + 1..line.len() - 1].trim()),
            _ => (line, line),
        };
        self.b.open_group(id.trim_matches('"'), title.trim_matches('"'))
    }

    /// `A & B --> C -- text --> D`.
    fn edges(&mut self) -> Result<(), Error> {
        let mut from = self.nodes()?;
        loop {
            self.spaces();
            if matches!(self.peek(), None | Some('\n' | ';')) {
                return Ok(());
            }
            let edge = self.link()?;
            self.spaces();
            let to = self.nodes()?;
            if from.len() * to.len() > MAX_EDGES {
                return Err(Error::TooBig);
            }
            for &a in &from {
                for &b in &to {
                    self.b.edge(a, b, edge.clone())?;
                }
            }
            from = to;
        }
    }

    fn nodes(&mut self) -> Result<Vec<usize>, Error> {
        let mut out = vec![self.node()?];
        loop {
            let before = self.at;
            self.spaces();
            if !self.eat("&") {
                self.at = before;
                return Ok(out);
            }
            self.spaces();
            out.push(self.node()?);
        }
    }

    /// Letters, digits and `_`; `-` and `.` only between those, or they start a link.
    fn id(&mut self) -> &'a str {
        let rest = self.rest();
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let mut chars = rest.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            let inside = matches!(c, '-' | '.') && i > 0 && chars.peek().is_some_and(|(_, n)| word(*n)) && !rest[..i].ends_with(['-', '.']);
            if !word(c) && !inside {
                self.at += i;
                return &rest[..i];
            }
        }
        self.at = self.s.len();
        rest
    }

    fn node(&mut self) -> Result<usize, Error> {
        let start = self.at;
        let id = self.id();
        if id.is_empty() || id == "end" {
            self.at = start;
            return self.bad();
        }
        let n = self.b.node(id, Form::Rect)?;
        // An opening mark, and the closing ones with the form each gives. Longer marks first.
        const FORMS: &[(&str, &[(&str, Form)])] = &[
            ("(((", &[(")))", Form::DoubleCircle)]),
            ("((", &[("))", Form::Circle)]),
            ("([", &[("])", Form::Stadium)]),
            ("(", &[(")", Form::Round)]),
            ("[[", &[("]]", Form::Subroutine)]),
            ("[(", &[(")]", Form::Cylinder)]),
            ("[/", &[("/]", Form::LeanRight), ("\\]", Form::Trapezoid)]),
            ("[\\", &[("\\]", Form::LeanLeft), ("/]", Form::TrapezoidDown)]),
            ("[", &[("]", Form::Rect)]),
            ("{{", &[("}}", Form::Hexagon)]),
            ("{", &[("}", Form::Rhombus)]),
            (">", &[("]", Form::Flag)]),
        ];
        if let Some((open, closes)) = FORMS.iter().find(|(open, _)| self.rest().starts_with(open)) {
            self.at += open.len();
            let text = self.text(|rest| closes.iter().any(|(c, _)| rest.starts_with(c)))?;
            let Some((close, form)) = closes.iter().find(|(c, _)| self.rest().starts_with(c)) else { return self.bad() };
            self.at += close.len();
            self.b.set_text(n, text)?;
            self.b.set_form(n, *form);
        }
        if self.eat(":::") {
            self.take(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ','));
        }
        Ok(n)
    }

    /// A text up to where `closed` says: quoted (then over any lines), or on one line without
    /// brackets.
    fn text(&mut self, closed: impl Fn(&str) -> bool) -> Result<&'a str, Error> {
        let start = self.at;
        self.take(char::is_whitespace);
        if self.eat("\"") {
            let text = self.take(|c| c != '"');
            if !self.eat("\"") {
                self.at = start;
                return self.bad();
            }
            self.take(char::is_whitespace);
            return if closed(self.rest()) { Ok(text) } else { self.bad() };
        }
        while !closed(self.rest()) {
            match self.peek() {
                None | Some('\n' | '"' | '[' | ']' | '(' | ')' | '{' | '}') => return self.bad(),
                Some(c) => self.at += c.len_utf8(),
            }
        }
        Ok(&self.s[start..self.at])
    }

    fn link(&mut self) -> Result<Edge, Error> {
        let tail = self.tip("<");
        let Some(mark) = self.peek().filter(|c| matches!(c, '-' | '=' | '~')) else { return self.bad() };
        let (line, head, length, text) = if self.eat("~~~") {
            let more = self.take(|c| c == '~').len();
            (Line::Hidden, Tip::None, 1 + more, None)
        } else if self.eat("-.") {
            let (dots, text) = match self.dots_end() {
                Some(n) => (n, None),
                None => {
                    let text = self.text(|r| r.starts_with(".-"))?;
                    (self.dots_end().unwrap_or(1), Some(text))
                }
            };
            (Line::Dotted, self.tip(">"), dots, text)
        } else {
            let line = if mark == '=' { Line::Thick } else { Line::Solid };
            let run = self.take(|c| c == mark).len();
            if run < 2 || mark == '~' {
                return self.bad();
            }
            let head = self.tip(">");
            if head != Tip::None || run > 2 {
                (line, head, if head == Tip::None { run - 2 } else { run - 1 }, None)
            } else {
                let double = if mark == '=' { "==" } else { "--" };
                let text = self.text(|r| r.starts_with(double))?;
                let run = self.take(|c| c == mark).len();
                let head = self.tip(">");
                if head == Tip::None && run < 3 {
                    return self.bad();
                }
                (line, head, if head == Tip::None { run - 2 } else { run - 1 }, Some(text))
            }
        };
        self.spaces();
        let mut text = text;
        if self.eat("|") {
            text = Some(self.text(|r| r.starts_with('|'))?);
            self.eat("|");
        }
        let label = text.map(|t| Label::of(t, SMALL, self.measure)).transpose()?.filter(|l| !l.is_empty());
        // The ends are set by the builder.
        Ok(Edge { from: End::Node(0), to: End::Node(0), label, line, tail, head, length })
    }

    /// After `-.`: more dots and the closing `-`. How many dots there were, the first included.
    fn dots_end(&mut self) -> Option<usize> {
        let rest = self.rest();
        let dots = rest.len() - rest.trim_start_matches('.').len();
        rest[dots..].starts_with('-').then(|| {
            self.at += dots + 1;
            dots.max(1)
        })
    }

    /// An arrow head (`arrow`), `o` or `x` at the cursor; the last two only next to the line.
    fn tip(&mut self, arrow: &str) -> Tip {
        if self.eat(arrow) {
            return Tip::Arrow;
        }
        let next_is_line = arrow == ">" || matches!(self.rest().as_bytes().get(1), Some(b'-' | b'='));
        match self.peek() {
            Some('o') if next_is_line && self.eat("o") => Tip::Circle,
            Some('x') if next_is_line && self.eat("x") => Tip::Cross,
            _ => Tip::None,
        }
    }
}
