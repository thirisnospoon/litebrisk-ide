//! Python definitions, signatures, calls and imports from the syntax tree, for the
//! refactorings that change more than one file: Safe Delete, Change Signature and Move.
//! Everything here is text in, byte ranges out; the caller finds the usages (ty) and applies
//! the edits.

use std::ops::Range;
use tree_sitter::{Node, Tree};

pub type Edit = (Range<usize>, String);

fn src<'a>(n: Node, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or("")
}

/// A `def` or `class`.
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub name: String,
    pub name_range: Range<usize>,
    /// Whole lines, decorators included, through the last line's newline.
    pub range: Range<usize>,
    pub class: bool,
    /// Directly in the module.
    pub top_level: bool,
    /// A function in a class body.
    pub method: bool,
    /// The text between the parentheses of a function's parameters.
    pub params_range: Option<Range<usize>>,
    pub params: Vec<Param>,
}

/// A parameter as written.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub text: String,
    pub kind: ParamKind,
    pub default: bool,
    pub range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParamKind {
    Plain,
    /// After `*` or `*args`.
    KeywordOnly,
    /// `*args`.
    Star,
    /// `**kwargs`.
    DoubleStar,
    /// The bare `*` or `/`.
    Separator,
}

// Byte-wise: `b` may fall inside a character (the last byte of a node ending in one).
fn line_start(text: &str, b: usize) -> usize {
    let b = b.min(text.len());
    text.as_bytes()[..b].iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1)
}

fn line_end(text: &str, b: usize) -> usize {
    let b = b.min(text.len());
    text.as_bytes()[b..].iter().position(|&c| c == b'\n').map_or(text.len(), |i| b + i + 1)
}

pub(crate) fn definition_of(n: Node, text: &str) -> Option<Definition> {
    let class = n.kind() == "class_definition";
    let name = n.child_by_field_name("name")?;
    let outer = n.parent().filter(|p| p.kind() == "decorated_definition").unwrap_or(n);
    let container = outer.parent();
    let top_level = container.is_some_and(|p| p.kind() == "module");
    let method = !class && container.and_then(|b| b.parent()).is_some_and(|c| c.kind() == "class_definition");
    let start = line_start(text, outer.start_byte());
    let end = line_end(text, outer.end_byte().saturating_sub(1).max(outer.start_byte()));
    let (params_range, params) = match n.child_by_field_name("parameters").filter(|_| !class) {
        Some(p) => (Some(p.start_byte() + 1..p.end_byte().saturating_sub(1).max(p.start_byte() + 1)), params_of(p, text)),
        None => (None, Vec::new()),
    };
    Some(Definition { name: src(name, text).to_string(), name_range: name.byte_range(), range: start..end, class, top_level, method, params_range, params })
}

/// The definition whose name is at `byte`, else the innermost `def` or `class` around it.
pub fn definition_at(tree: &Tree, text: &str, byte: usize) -> Option<Definition> {
    let root = tree.root_node();
    let mut n = root.descendant_for_byte_range(byte, byte)?;
    if n.kind() != "identifier" && byte > 0 {
        if let Some(m) = root.descendant_for_byte_range(byte - 1, byte - 1).filter(|m| m.kind() == "identifier") {
            n = m;
        }
    }
    let mut cur = Some(n);
    while let Some(c) = cur {
        if matches!(c.kind(), "function_definition" | "class_definition") {
            return definition_of(c, text);
        }
        cur = c.parent();
    }
    None
}

/// The top-level definition named `name`.
pub fn top_definition(tree: &Tree, text: &str, name: &str) -> Option<Definition> {
    let root = tree.root_node();
    let mut w = root.walk();
    let found = root.named_children(&mut w).find_map(|c| {
        let d = if c.kind() == "decorated_definition" { c.child_by_field_name("definition")? } else { c };
        (matches!(d.kind(), "function_definition" | "class_definition") && d.child_by_field_name("name").is_some_and(|n| src(n, text) == name)).then_some(d)
    });
    found.and_then(|d| definition_of(d, text))
}

pub(crate) fn params_of(p: Node, text: &str) -> Vec<Param> {
    let mut out = Vec::new();
    let mut keyword_only = false;
    let mut w = p.walk();
    for c in p.named_children(&mut w) {
        let t = src(c, text).to_string();
        let ident = |n: Node| -> String {
            match n.child_by_field_name("name") {
                Some(x) => src(x, text).to_string(),
                None => {
                    let mut w = n.walk();
                    let id = n.named_children(&mut w).find(|x| x.kind() == "identifier").map(|x| src(x, text).to_string());
                    id.unwrap_or_else(|| src(n, text).trim_start_matches('*').to_string())
                }
            }
        };
        let (name, kind, default) = match c.kind() {
            "identifier" => (t.clone(), if keyword_only { ParamKind::KeywordOnly } else { ParamKind::Plain }, false),
            "default_parameter" | "typed_default_parameter" => (ident(c), if keyword_only { ParamKind::KeywordOnly } else { ParamKind::Plain }, true),
            "typed_parameter" => {
                let inner = c.named_child(0);
                match inner.map(|i| i.kind()) {
                    Some("list_splat_pattern") => {
                        keyword_only = true;
                        (ident(inner.unwrap_or(c)), ParamKind::Star, false)
                    }
                    Some("dictionary_splat_pattern") => (ident(inner.unwrap_or(c)), ParamKind::DoubleStar, false),
                    _ => (ident(c), if keyword_only { ParamKind::KeywordOnly } else { ParamKind::Plain }, false),
                }
            }
            "list_splat_pattern" => {
                keyword_only = true;
                (ident(c), ParamKind::Star, false)
            }
            "dictionary_splat_pattern" => (ident(c), ParamKind::DoubleStar, false),
            "keyword_separator" => {
                keyword_only = true;
                ("*".into(), ParamKind::Separator, false)
            }
            "positional_separator" => ("/".into(), ParamKind::Separator, false),
            _ => continue,
        };
        out.push(Param { name, text: t, kind, default, range: c.byte_range() });
    }
    out
}

/// A parameter list as the user typed it (`self, b, a, c=1`), parsed as Python.
pub fn parse_params(list: &str) -> Result<Vec<Param>, String> {
    let code = format!("def f({list}):\n    pass\n");
    let tree = crate::parse_full(crate::Lang::Python, &code, None).ok_or("cannot parse")?;
    if tree.root_node().has_error() {
        return Err("not a valid parameter list".into());
    }
    let f = tree.root_node().named_child(0).ok_or("not a valid parameter list")?;
    let p = f.child_by_field_name("parameters").ok_or("not a valid parameter list")?;
    Ok(params_of(p, &code))
}

/// A call's argument.
#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    pub keyword: Option<String>,
    /// The value (for a keyword argument, after `=`).
    pub value: String,
    /// `*x` or `**x`.
    pub splat: bool,
    /// The comment after it.
    pub comment: Option<String>,
}

/// A call of the name at a usage.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// Between the parentheses.
    pub args_range: Range<usize>,
    pub args: Vec<Arg>,
    /// Called through an attribute (`obj.method(…)`): the receiver fills `self`.
    pub through_attribute: bool,
    /// The arguments are on lines of their own, indented by this.
    pub lines: Option<String>,
}

impl Param {
    /// The text of the default value.
    pub fn default_text(&self) -> Option<&str> {
        let mut depth = 0i32;
        let mut quote = None;
        for (i, c) in self.text.char_indices() {
            match (quote, c) {
                (Some(q), c) if q == c => quote = None,
                (Some(_), _) => {}
                (None, '"' | '\'') => quote = Some(c),
                (None, '(' | '[' | '{') => depth += 1,
                (None, ')' | ']' | '}') => depth -= 1,
                (None, '=') if depth == 0 => return Some(self.text[i + 1..].trim()),
                _ => {}
            }
        }
        None
    }
}

/// The call whose callee is the name at `byte` (`f(…)`, `obj.f(…)`), if it is one.
pub fn call_at(tree: &Tree, text: &str, byte: usize) -> Option<Call> {
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte)?;
    if n.kind() != "identifier" {
        return None;
    }
    let mut through_attribute = false;
    if let Some(p) = n.parent().filter(|p| p.kind() == "attribute" && p.child_by_field_name("attribute") == Some(n)) {
        n = p;
        through_attribute = true;
    }
    let call = n.parent().filter(|p| p.kind() == "call" && p.child_by_field_name("function") == Some(n))?;
    call_of(call, text, through_attribute)
}

/// A call by its node.
pub fn call_of(call: Node, text: &str, through_attribute: bool) -> Option<Call> {
    let list = call.child_by_field_name("arguments").filter(|a| a.kind() == "argument_list")?;
    let mut args: Vec<Arg> = Vec::new();
    let mut w = list.walk();
    for a in list.named_children(&mut w) {
        let arg = |keyword, value: &str, splat| Arg { keyword, value: value.to_string(), splat, comment: None };
        match a.kind() {
            "comment" => {
                // One before the first argument stays with it.
                if let Some(last) = args.last_mut() {
                    let c = last.comment.get_or_insert_default();
                    c.push_str(if c.is_empty() { "" } else { " " });
                    c.push_str(src(a, text));
                }
            }
            "keyword_argument" => args.push(arg(
                a.child_by_field_name("name").map(|k| src(k, text).to_string()),
                a.child_by_field_name("value").map_or("", |v| src(v, text)),
                false,
            )),
            "list_splat" | "dictionary_splat" => args.push(arg(None, src(a, text), true)),
            _ => args.push(arg(None, src(a, text), false)),
        }
    }
    let lines = list.named_child(0).filter(|f| f.start_position().row > list.start_position().row).map(|f| {
        let from = line_start(text, f.start_byte());
        text[from..f.start_byte()].to_string()
    });
    Some(Call { args_range: list.start_byte() + 1..list.end_byte().saturating_sub(1).max(list.start_byte() + 1), args, through_attribute, lines })
}

/// Values that are the same wherever they are written.
fn is_literal(value: &str) -> bool {
    let v = value.trim_start_matches('-');
    matches!(v, "None" | "True" | "False" | "..." | "()" | "[]" | "{}")
        || v.starts_with(|c: char| c.is_ascii_digit()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-'))
        || ['"', '\''].iter().any(|q| v.len() > 1 && v.strip_prefix(*q).and_then(|r| r.strip_suffix(*q)).is_some_and(|i| !i.contains(*q)))
}

/// Change Signature for one call: the arguments for the `new` parameters, given the `old`
/// ones. Arguments follow their parameters (matched by name); one that can no longer go by
/// position goes by keyword. A dropped parameter's argument is dropped. A new parameter with
/// a default is left out, except where later arguments go by position. The error says why a call cannot be changed safely.
pub fn rewrite_args(old: &[Param], new: &[Param], call: &Call, skip_self: bool) -> Result<String, String> {
    let list = |p: &[Param]| -> Vec<(Param, bool)> {
        let slash = p.iter().position(|p| p.kind == ParamKind::Separator && p.name == "/");
        let own = p.iter().enumerate().filter(|(_, p)| p.kind != ParamKind::Separator);
        let mut first = skip_self;
        own.filter(|(_, p)| !(p.kind == ParamKind::Plain && std::mem::take(&mut first))).map(|(i, p)| (p.clone(), slash.is_some_and(|s| i < s))).collect()
    };
    let (old, new) = (list(old), list(new));
    let plain = |l: &[(Param, bool)]| l.iter().filter(|p| p.0.kind == ParamKind::Plain).map(|p| p.0.name.clone()).collect::<Vec<_>>();
    let (slots, new_slots) = (plain(&old), plain(&new));
    let has = |l: &[(Param, bool)], k: ParamKind| l.iter().any(|p| p.0.kind == k);
    let mapping = call.args.iter().any(|a| a.splat && a.value.starts_with("**"));
    // Names it may have: a parameter that is gone, or, where `**kwargs` took the rest, one
    // that is new.
    let known = |l: &[(Param, bool)], p: &Param| l.iter().any(|o| o.0.name == p.name || p.kind == ParamKind::Star || p.kind == o.0.kind && p.kind == ParamKind::DoubleStar);
    let open = has(&old, ParamKind::DoubleStar);
    if mapping && !(old.iter().all(|p| known(&new, &p.0)) && (!open || new.iter().all(|p| known(&old, &p.0)))) {
        return Err("passes a **mapping that can have the old names".into());
    }
    // Parameter name → its argument, and whether it was given by position.
    let mut given: Vec<(&str, &Arg, bool)> = Vec::new();
    // What goes to `*args`, and to `**kwargs`.
    let (mut rest, mut extra): (Vec<&Arg>, Vec<&Arg>) = (Vec::new(), Vec::new());
    let mut pos = 0;
    for a in &call.args {
        match &a.keyword {
            _ if a.splat && a.value.starts_with("**") => extra.push(a),
            Some(k) if old.iter().any(|p| p.0.name == *k && !p.1 && matches!(p.0.kind, ParamKind::Plain | ParamKind::KeywordOnly)) => given.push((k, a, false)),
            Some(k) if has(&old, ParamKind::DoubleStar) => {
                if new.iter().any(|p| p.0.name == *k) {
                    given.push((k, a, false));
                } else {
                    extra.push(a);
                }
            }
            Some(k) => return Err(format!("passes '{k}', which the function does not take")),
            None if a.splat || !rest.is_empty() => {
                // What the sequence holds goes on from here: the parameters it fills stay.
                let (left, now) = (slots.get(pos..).unwrap_or(&[]), new_slots.get(pos..).unwrap_or(&[]));
                let fits = now == left || now.starts_with(left) && !has(&old, ParamKind::Star);
                if rest.is_empty() && !fits {
                    return Err("passes *args where the parameters change".into());
                }
                rest.push(a);
            }
            None => match slots.get(pos) {
                Some(p) => {
                    given.push((p, a, true));
                    pos += 1;
                }
                None if has(&old, ParamKind::Star) => rest.push(a),
                None => return Err("passes more arguments than the function takes".into()),
            },
        }
    }
    let spread = rest.iter().any(|a| a.splat);
    if !rest.is_empty() && !spread && !has(&new, ParamKind::Star) {
        return Err("passes more arguments than the function takes".into());
    }
    if !extra.iter().all(|a| a.splat) && !has(&new, ParamKind::DoubleStar) {
        return Err("passes names that go to **kwargs".into());
    }
    let mut out: Vec<(String, Option<&str>)> = Vec::new();
    let mut by_position = true;
    for (i, (p, position_only)) in new.iter().enumerate() {
        let arg = given.iter().find(|g| g.0 == p.name);
        match p.kind {
            ParamKind::Separator | ParamKind::DoubleStar => {}
            ParamKind::Star => {
                if !rest.is_empty() && !by_position {
                    return Err("passes values to *args after a parameter that is left out".into());
                }
                out.extend(rest.iter().map(|a| (a.value.clone(), a.comment.as_deref())));
                by_position = false;
            }
            ParamKind::Plain | ParamKind::KeywordOnly => {
                // The values for `*args` follow: nothing before them can be left out.
                let before_rest = !rest.is_empty() && p.kind == ParamKind::Plain;
                match arg {
                    Some((_, a, was_position)) => {
                        let can = by_position && p.kind == ParamKind::Plain;
                        if can && (*was_position || *position_only || before_rest && !spread) {
                            out.push((a.value.clone(), a.comment.as_deref()));
                        } else if *position_only {
                            return Err(format!("'{}' can only go by position", p.name));
                        } else {
                            by_position = false;
                            out.push((format!("{}={}", p.name, a.value), a.comment.as_deref()));
                        }
                    }
                    // `*values` may fill it.
                    None if spread && p.kind == ParamKind::Plain => {
                        let last = new[i + 1..].iter().all(|n| n.0.kind != ParamKind::Plain);
                        let first = new[..i].iter().filter(|n| n.0.kind == ParamKind::Plain).count() == pos;
                        if first && by_position {
                            out.extend(rest.drain(..).map(|a| (a.value.clone(), a.comment.as_deref())));
                        }
                        by_position &= !last;
                    }
                    None => {
                        let was = old.iter().find(|o| o.0.name == p.name).and_then(|o| o.0.default_text());
                        match (p.default_text(), was) {
                            (Some(d), _) if before_rest && by_position => {
                                if !is_literal(d) {
                                    return Err(format!("passes values to *args, and '{}' before them has no simple default", p.name));
                                }
                                out.push((d.to_string(), None));
                            }
                            (Some(_), _) => by_position = false,
                            // It could be left out and has to be given now.
                            (None, Some(d)) if is_literal(d) => {
                                if by_position && p.kind == ParamKind::Plain {
                                    out.push((d.to_string(), None));
                                } else if *position_only {
                                    return Err(format!("'{}' can only go by position", p.name));
                                } else {
                                    out.push((format!("{}={d}", p.name), None));
                                }
                            }
                            (None, Some(_)) => return Err(format!("does not pass '{}', which has no default any more", p.name)),
                            (None, None) if !old.iter().any(|o| o.0.name == p.name) => return Err(format!("needs a value for '{}'", p.name)),
                            (None, None) => by_position = false,
                        }
                    }
                }
            }
        }
    }
    out.extend(rest.iter().filter(|_| spread && !has(&new, ParamKind::Star)).map(|a| (a.value.clone(), a.comment.as_deref())));
    // Names by keyword after a sequence are fine; a value by position after a name is not.
    out.extend(extra.iter().map(|a| (a.keyword.as_ref().map_or(a.value.clone(), |k| format!("{k}={}", a.value)), a.comment.as_deref())));
    let commented = out.iter().any(|o| o.1.is_some());
    Ok(match (&call.lines, commented) {
        (Some(indent), _) if !out.is_empty() => {
            let close = indent.strip_suffix("    ").or_else(|| indent.strip_suffix('\t')).unwrap_or("");
            let lines: String = out.iter().map(|(a, c)| format!("\n{indent}{a},{}", c.map(|c| format!("  {c}")).unwrap_or_default())).collect();
            format!("{lines}\n{close}")
        }
        (_, true) => return Err("has comments between its arguments".into()),
        _ => out.into_iter().map(|o| o.0).collect::<Vec<_>>().join(", "),
    })
}

/// The names given by keyword or position that the `new` parameters no longer take, for a
/// warning; and the new parameters without defaults the calls cannot fill.
pub fn signature_problems(old: &[Param], new: &[Param]) -> Option<String> {
    let real = |p: &&Param| p.kind != ParamKind::Separator;
    for p in new.iter().filter(real) {
        if !old.iter().any(|o| o.name == p.name) && !p.default && !matches!(p.kind, ParamKind::Star | ParamKind::DoubleStar) {
            return Some(format!("new parameter '{}' needs a default value ({}=…)", p.name, p.name));
        }
    }
    let mut seen = std::collections::HashSet::new();
    for p in new.iter().filter(real) {
        if !seen.insert(&p.name) {
            return Some(format!("duplicate parameter '{}'", p.name));
        }
    }
    None
}

/// A parameter list as the user typed it in Change Signature, where `old as new` renames a
/// parameter (`self, value as amount, k=1`).
#[derive(Clone, Debug, PartialEq)]
pub struct NewSignature {
    /// The list with the renames applied: what goes between the parentheses.
    pub text: String,
    pub params: Vec<Param>,
    /// (old name, new name).
    pub renames: Vec<(String, String)>,
}

/// The pieces of a parameter list between top-level commas.
fn split_params(list: &str) -> Vec<&str> {
    let (mut out, mut depth, mut quote, mut start) = (Vec::new(), 0i32, None::<char>, 0);
    let mut chars = list.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match (quote, c) {
            (Some(_), '\\') => {
                chars.next();
            }
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')' | ']' | '}') => depth -= 1,
            (None, ',') if depth == 0 => {
                out.push(&list[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&list[start..]);
    out
}

pub fn parse_signature(list: &str) -> Result<NewSignature, String> {
    let ident = |w: &str| !w.is_empty() && !w.starts_with(|c: char| c.is_ascii_digit()) && w.chars().all(|c| c.is_alphanumeric() || c == '_');
    let mut renames = Vec::new();
    let mut pieces = Vec::new();
    for piece in split_params(list) {
        let lead = &piece[..piece.len() - piece.trim_start().len()];
        let body = piece.trim_start();
        let stars = &body[..body.len() - body.trim_start_matches('*').len()];
        let rest = &body[stars.len()..];
        let word = |t: &str| t.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>();
        let old = word(rest);
        let after_old = &rest[old.len()..];
        let tail = after_old.trim_start();
        let renaming = ident(&old) && after_old.len() > tail.len() && tail.starts_with("as") && tail[2..].starts_with(char::is_whitespace);
        if !renaming {
            pieces.push(piece.to_string());
            continue;
        }
        let after = tail[2..].trim_start();
        let new = word(after);
        if !ident(&new) {
            return Err(format!("'{old} as …' needs a new name"));
        }
        if old != new {
            renames.push((old.clone(), new.clone()));
        }
        pieces.push(format!("{lead}{stars}{new}{}", &after[new.len()..]));
    }
    let text = pieces.join(",");
    let params = parse_params(&text)?;
    Ok(NewSignature { text, params, renames })
}

/// What was done to a parameter list by hand, for bringing the calls after it. `None` when
/// every call that fitted the old one fits the new one too, or one of them does not parse.
pub fn hand_edited(old: &str, new: &str) -> Option<NewSignature> {
    let (o, n) = (parse_params(old).ok()?, parse_params(new).ok()?);
    let named = |l: &[Param]| l.iter().filter(|p| p.kind != ParamKind::Separator).cloned().collect::<Vec<_>>();
    let (on, nn) = (named(&o), named(&n));
    // Another name in the same place, and nothing else came or went: a rename.
    let renames: Vec<(String, String)> = if on.len() == nn.len() {
        let fresh = |a: &Param, b: &Param| a.kind == b.kind && a.name != b.name && !nn.iter().any(|x| x.name == a.name) && !on.iter().any(|x| x.name == b.name);
        on.iter().zip(&nn).filter(|(a, b)| fresh(a, b)).map(|(a, b)| (a.name.clone(), b.name.clone())).collect()
    } else {
        Vec::new()
    };
    // `*args` and `**kwargs` have no name at the calls.
    let starred = |name: &String| nn.iter().any(|p| p.name == *name && matches!(p.kind, ParamKind::Star | ParamKind::DoubleStar));
    if renames.iter().all(|r| starred(&r.1)) && still_fits(&renamed(&o, &renames), &n) {
        return None;
    }
    Some(NewSignature { text: new.to_string(), params: n, renames })
}

/// Every call of a function with the parameters `old` means the same with `new`.
pub fn still_fits(old: &[Param], new: &[Param]) -> bool {
    let of = |l: &[Param], k: ParamKind| l.iter().filter(|p| p.kind == k).cloned().collect::<Vec<_>>();
    let optional = |before: &Param, after: &Param| after.default || !before.default;
    let (op, np) = (of(old, ParamKind::Plain), of(new, ParamKind::Plain));
    let (ok, nk) = (of(old, ParamKind::KeywordOnly), of(new, ParamKind::KeywordOnly));
    let plain = op.len() <= np.len()
        && op.iter().zip(&np).all(|(a, b)| a.name == b.name && optional(a, b))
        && np[op.len()..].iter().all(|p| p.default || ok.iter().any(|o| o.name == p.name))
        && (np.len() == op.len() || of(old, ParamKind::Star).is_empty() && of(old, ParamKind::DoubleStar).is_empty());
    let keywords = ok.iter().all(|a| new.iter().any(|b| a.name == b.name && matches!(b.kind, ParamKind::KeywordOnly | ParamKind::Plain) && optional(a, b)))
        && nk.iter().all(|p| p.default || ok.iter().any(|o| o.name == p.name));
    let slash = |l: &[Param]| l.iter().position(|p| p.kind == ParamKind::Separator && p.name == "/");
    let stars = |k: ParamKind| of(old, k).is_empty() || !of(new, k).is_empty();
    // A name before `/` cannot be given as a keyword any more.
    plain && keywords && stars(ParamKind::Star) && stars(ParamKind::DoubleStar) && slash(new).is_none_or(|n| slash(old).is_some_and(|o| n <= o))
}

/// The old parameters under their new names, for matching the call arguments.
pub fn renamed(old: &[Param], renames: &[(String, String)]) -> Vec<Param> {
    old.iter()
        .map(|p| match renames.iter().find(|(o, _)| *o == p.name) {
            Some((_, n)) => Param { name: n.clone(), ..p.clone() },
            None => p.clone(),
        })
        .collect()
}

/// The call with its keyword arguments under the new parameter names.
pub fn call_renamed(call: &Call, renames: &[(String, String)]) -> Call {
    let mut c = call.clone();
    for a in &mut c.args {
        if let Some(k) = a.keyword.as_mut() {
            if let Some((_, n)) = renames.iter().find(|(o, _)| o == k) {
                *k = n.clone();
            }
        }
    }
    c
}

/// Why the renames cannot be done: a name the function does not take, or a new name that is
/// another parameter.
pub fn rename_problems(old: &[Param], renames: &[(String, String)]) -> Option<String> {
    for (o, n) in renames {
        if !old.iter().any(|p| p.name == *o && p.kind != ParamKind::Separator) {
            return Some(format!("there is no parameter '{o}' to rename"));
        }
        if old.iter().any(|p| p.name == *n) {
            return Some(format!("'{n}' is a parameter already"));
        }
    }
    None
}

/// The edits renaming parameters in the body of the function whose name starts at `name_at`
/// (the parameter list itself is rewritten by the caller). Refused when a new name is
/// already used in the function.
pub fn rename_in_body(tree: &Tree, text: &str, name_at: usize, renames: &[(String, String)]) -> Result<Vec<Edit>, String> {
    let f = tree.root_node().descendant_for_byte_range(name_at, name_at).and_then(|n| n.parent()).filter(|f| f.kind() == "function_definition");
    let f = f.ok_or("the function is not where it was")?;
    let (Some(params), Some(body)) = (f.child_by_field_name("parameters"), f.child_by_field_name("body")) else { return Ok(Vec::new()) };
    let used = names_in(tree, text, body.byte_range());
    let mut edits = Vec::new();
    for (o, n) in renames {
        if used.contains(n) {
            return Err(format!("'{n}' is already used in the function"));
        }
        let Some(p) = params_of(params, text).into_iter().find(|p| p.name == *o) else { continue };
        let at = p.range.start + p.text.find(o.as_str()).unwrap_or(0);
        let refs = crate::name_refs_of(crate::Lang::Python, tree, text, at).ok_or(format!("cannot resolve '{o}'"))?;
        edits.extend(refs.ranges.into_iter().filter(|r| r.start >= body.start_byte()).map(|r| (r, n.clone())));
    }
    Ok(edits)
}

/// An import statement at the top of a module.
#[derive(Clone, Debug, PartialEq)]
pub struct Import {
    /// Whole lines.
    pub range: Range<usize>,
    pub text: String,
    /// `from` this module (`None` for `import x`).
    pub from: Option<String>,
    /// The names it binds (`import a.b` binds `a`; `as y` binds `y`), with what is imported.
    pub names: Vec<(String, String)>,
}

/// The module's import statements (top level only).
pub fn imports(tree: &Tree, text: &str) -> Vec<Import> {
    let root = tree.root_node();
    let mut out = Vec::new();
    let mut w = root.walk();
    for c in root.named_children(&mut w) {
        let from = match c.kind() {
            "import_statement" => None,
            "import_from_statement" => Some(c.child_by_field_name("module_name").map(|m| src(m, text).to_string()).unwrap_or_default()),
            _ => continue,
        };
        let mut names = Vec::new();
        let mut w2 = c.walk();
        for n in c.children_by_field_name("name", &mut w2) {
            let (what, bound) = match n.kind() {
                "aliased_import" => (
                    n.child_by_field_name("name").map(|x| src(x, text).to_string()).unwrap_or_default(),
                    n.child_by_field_name("alias").map(|x| src(x, text).to_string()).unwrap_or_default(),
                ),
                _ => {
                    let w = src(n, text).to_string();
                    let b = if from.is_some() { w.clone() } else { w.split('.').next().unwrap_or("").to_string() };
                    (w, b)
                }
            };
            names.push((bound, what));
        }
        let range = line_start(text, c.start_byte())..line_end(text, c.end_byte().saturating_sub(1).max(c.start_byte()));
        out.push(Import { text: text[range.clone()].to_string(), range, from, names });
    }
    out
}

/// The identifiers used in `range`.
pub fn names_in(tree: &Tree, text: &str, range: Range<usize>) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.end_byte() <= range.start || n.start_byte() >= range.end {
            continue;
        }
        if n.kind() == "identifier" {
            out.insert(src(n, text).to_string());
        }
        let mut w = n.walk();
        stack.extend(n.children(&mut w));
    }
    out
}

/// The names the module defines at the top level: functions, classes and assigned names.
pub fn top_names(tree: &Tree, text: &str) -> Vec<String> {
    let root = tree.root_node();
    let mut out = Vec::new();
    let mut w = root.walk();
    for c in root.named_children(&mut w) {
        let d = if c.kind() == "decorated_definition" { c.child_by_field_name("definition").unwrap_or(c) } else { c };
        match d.kind() {
            "function_definition" | "class_definition" => out.extend(d.child_by_field_name("name").map(|n| src(n, text).to_string())),
            "expression_statement" => {
                if let Some(a) = d.named_child(0).filter(|a| a.kind() == "assignment") {
                    out.extend(a.child_by_field_name("left").filter(|l| l.kind() == "identifier").map(|l| src(l, text).to_string()));
                }
            }
            _ => {}
        }
    }
    out
}

/// The names local to the function around `byte`: its parameters and what its body assigns.
pub fn local_names(tree: &Tree, text: &str, byte: usize) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte);
    while let Some(c) = n {
        if c.kind() == "function_definition" {
            break;
        }
        n = c.parent();
    }
    let Some(f) = n else { return out };
    if let Some(p) = f.child_by_field_name("parameters") {
        out.extend(params_of(p, text).into_iter().filter(|p| p.kind != ParamKind::Separator).map(|p| p.name));
    }
    let mut stack: Vec<Node> = f.child_by_field_name("body").into_iter().collect();
    while let Some(c) = stack.pop() {
        if matches!(c.kind(), "function_definition" | "class_definition") {
            continue;
        }
        let target = match c.kind() {
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => c.child_by_field_name("left"),
            "named_expression" => c.child_by_field_name("name"),
            "as_pattern" => c.child_by_field_name("alias"),
            _ => None,
        };
        if let Some(t) = target {
            let mut ids = vec![t];
            while let Some(i) = ids.pop() {
                if i.kind() == "identifier" {
                    out.insert(src(i, text).to_string());
                } else if matches!(i.kind(), "pattern_list" | "tuple_pattern" | "list_pattern" | "as_pattern_target") {
                    let mut w = i.walk();
                    ids.extend(i.named_children(&mut w));
                }
            }
        }
        let mut w = c.walk();
        stack.extend(c.named_children(&mut w));
    }
    out
}

/// Introduce Field: where `self.x = …` goes in the class around `byte`. Some((byte, indent,
/// false)) for the end of `__init__`'s body; (byte, class body indent, true) when the class
/// has no `__init__` and one must be written there (after the class docstring).
pub fn init_insertion(tree: &Tree, text: &str, byte: usize) -> Option<(usize, String, bool)> {
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte);
    while let Some(c) = n {
        if c.kind() == "class_definition" {
            break;
        }
        n = c.parent();
    }
    let body = n?.child_by_field_name("body")?;
    let indent_at = |b: usize| text[line_start(text, b)..b].to_string();
    let mut w = body.walk();
    let kids: Vec<Node> = body.named_children(&mut w).collect();
    for k in &kids {
        let d = if k.kind() == "decorated_definition" { k.child_by_field_name("definition").unwrap_or(*k) } else { *k };
        if d.kind() == "function_definition" && d.child_by_field_name("name").is_some_and(|x| src(x, text) == "__init__") {
            let b = d.child_by_field_name("body")?;
            let first = b.named_child(0)?;
            return Some((line_end(text, b.end_byte().saturating_sub(1)), indent_at(first.start_byte()), false));
        }
    }
    let first = kids.first()?;
    let indent = indent_at(first.start_byte());
    let doc = first.kind() == "expression_statement" && first.named_child(0).is_some_and(|s| s.kind() == "string");
    let at = if doc { line_end(text, first.end_byte().saturating_sub(1)) } else { line_start(text, first.start_byte()) };
    Some((at, indent, true))
}

/// The edit adding `new` (`x=1`) to the parameters of `d`: before `*args`, a bare `*` or the
/// keyword-only ones, else last.
pub fn add_param(d: &Definition, new: &str) -> Option<Edit> {
    let pr = d.params_range.clone()?;
    let before = d
        .params
        .iter()
        .find(|p| matches!(p.kind, ParamKind::Star | ParamKind::DoubleStar | ParamKind::KeywordOnly) || (p.kind == ParamKind::Separator && p.name == "*"));
    Some(match (before, d.params.last()) {
        (Some(p), _) => (p.range.start..p.range.start, format!("{new}, ")),
        (None, Some(last)) => (last.range.end..last.range.end, format!(", {new}")),
        (None, None) => (pr.start..pr.start, new.to_string()),
    })
}

/// The edit putting `set` (`self.x = 1`) at the end of `__init__` of the class around `byte`,
/// writing an `__init__` when the class has none. `None` outside a class, or when `byte` is in
/// `__init__` itself (the caller sets it where it is used).
pub fn init_set(tree: &Tree, text: &str, byte: usize, set: &str) -> Option<Edit> {
    let (at, ind, create) = init_insertion(tree, text, byte)?;
    if !create {
        let in_init = definition_at(tree, text, byte).is_some_and(|d| d.name == "__init__");
        return (!in_init).then(|| (at..at, format!("{ind}{set}\n")));
    }
    let unit = if ind.contains('\t') { "\t" } else { "    " };
    let def = format!("{ind}def __init__(self):\n{ind}{unit}{set}\n");
    let after_doc = text[..at].ends_with('\n') && !text[at..].starts_with(ind.as_str());
    Some((at..at, if after_doc { format!("\n{def}") } else { format!("{def}\n") }))
}

/// `self.name` around `range` in a method (the object being the method's first parameter):
/// the object, the attribute and where the statement using it starts (its line).
pub fn self_attribute(tree: &Tree, text: &str, range: Range<usize>) -> Option<(String, String, usize)> {
    let mut n = tree.root_node().descendant_for_byte_range(range.start, range.end.max(range.start));
    while let Some(c) = n {
        if c.kind() == "attribute" {
            break;
        }
        n = c.parent();
    }
    let attr = n?;
    let obj = attr.child_by_field_name("object").filter(|o| o.kind() == "identifier")?;
    let name = attr.child_by_field_name("attribute")?;
    let d = definition_at(tree, text, attr.start_byte()).filter(|d| d.method)?;
    if d.params.first().map(|p| p.name.as_str()) != Some(src(obj, text)) {
        return None;
    }
    let mut stmt = attr;
    while let Some(p) = stmt.parent() {
        if matches!(p.kind(), "block" | "module") {
            break;
        }
        stmt = p;
    }
    Some((src(obj, text).to_string(), src(name, text).to_string(), line_start(text, stmt.start_byte())))
}

/// Where a new import line goes: after the module's last top-level import, else after its
/// docstring, else at the start.
pub fn import_row_byte(tree: &Tree, text: &str) -> usize {
    if let Some(last) = imports(tree, text).last() {
        return last.range.end;
    }
    let root = tree.root_node();
    let first = root.named_child(0);
    match first {
        Some(f) if f.kind() == "expression_statement" && f.named_child(0).is_some_and(|s| s.kind() == "string") => {
            line_end(text, f.end_byte().saturating_sub(1))
        }
        _ => 0,
    }
}

/// The range to delete for a definition: its lines and the blank lines after it (before
/// it as well when it is the last thing in the file).
pub fn removal_range(text: &str, range: Range<usize>) -> Range<usize> {
    let mut end = range.end;
    while end < text.len() {
        let next = line_end(text, end);
        if !text[end..next].trim().is_empty() {
            break;
        }
        end = next;
    }
    let mut start = range.start;
    if end >= text.len() {
        while start > 0 {
            let prev = line_start(text, start - 1);
            if !text[prev..start].trim().is_empty() {
                break;
            }
            start = prev;
        }
    }
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_edited_by_hand() {
        let edited = |a: &str, b: &str| hand_edited(a, b).map(|n| n.renames);
        for (a, b) in [
            ("a, b", "a: int, b: str"),
            ("a", "a, b=1"),
            ("a", "a=1"),
            ("a, *, k", "a, *, k, m=1"),
            ("a, *, k", "a, k"),
            ("a, *args", "a, *rest"),
            ("a, b", "a, b, **kw"),
            ("a", "a, *, b=("),
            ("a, /", "a"),
        ] {
            assert_eq!(edited(a, b), None, "{a} -> {b}");
        }
        for (a, b) in [("a", "a, b"), ("a, b", "b, a"), ("a=1", "a"), ("a, *args", "a, b=1, *args"), ("a", "a, *, k"), ("a", "a, /"), ("a, b", "a"), ("a, k", "a, *, k")] {
            assert_eq!(edited(a, b), Some(Vec::new()), "{a} -> {b}");
        }
        assert_eq!(edited("a, b", "a, c"), Some(vec![("b".into(), "c".into())]));
        assert_eq!(edited("a, b=1", "a, ім_я=1"), Some(vec![("b".into(), "ім_я".into())]));
    }

    fn tree(s: &str) -> Tree {
        crate::parse_full(crate::Lang::Python, s, None).unwrap()
    }

    #[test]
    fn a_definition_ending_in_a_wide_character() {
        let s = "def f():\n    \u{ff57}\u{ff48}\n";
        let d = definition_at(&tree(s), s, s.find('f').unwrap() + 1).unwrap();
        assert_eq!(&s[d.range], s);
    }

    #[test]
    fn finds_definitions() {
        let s = "import os\n\n\n@dec\ndef area(self, w, h=2, *a, k, **kw):\n    return w\n\n\nclass C:\n    def m(self, x):\n        pass\n";
        let t = tree(s);
        let d = definition_at(&t, s, s.find("area").unwrap() + 1).unwrap();
        assert_eq!((d.name.as_str(), d.top_level, d.method, d.class), ("area", true, false, false));
        assert_eq!(&s[d.range.clone()], "@dec\ndef area(self, w, h=2, *a, k, **kw):\n    return w\n");
        let kinds: Vec<(&str, ParamKind, bool)> = d.params.iter().map(|p| (p.name.as_str(), p.kind, p.default)).collect();
        assert_eq!(
            kinds,
            vec![
                ("self", ParamKind::Plain, false),
                ("w", ParamKind::Plain, false),
                ("h", ParamKind::Plain, true),
                ("a", ParamKind::Star, false),
                ("k", ParamKind::KeywordOnly, false),
                ("kw", ParamKind::DoubleStar, false)
            ]
        );
        let m = definition_at(&t, s, s.find("pass").unwrap()).unwrap();
        assert_eq!((m.name.as_str(), m.method, m.top_level), ("m", true, false));
        assert_eq!(top_definition(&t, s, "C").map(|d| d.class), Some(true));
        assert_eq!(&s[removal_range(s, d.range.clone())], "@dec\ndef area(self, w, h=2, *a, k, **kw):\n    return w\n\n\n");
    }

    #[test]
    fn renames_parameters() {
        let n = parse_signature("self, value as amount, k = 1").unwrap();
        assert_eq!((n.text.as_str(), n.renames.clone()), ("self, amount, k = 1", vec![("value".to_string(), "amount".to_string())]));
        let n = parse_signature("*items as rest, **kw").unwrap();
        assert_eq!((n.text.as_str(), n.renames[0].1.as_str()), ("*rest, **kw", "rest"));
        assert_eq!(parse_signature("a, b='x, y'").unwrap().params.len(), 2);
        let s = "def f(a, b=2):\n    c = a + b\n    return c\n\n\nf(1, b=3)\nf(a=4)\n";
        let t = tree(s);
        let d = definition_at(&t, s, 4).unwrap();
        let n = parse_signature("x as first, b as second=2").unwrap();
        assert_eq!(n.text, "first, second=2");
        assert_eq!(rename_problems(&d.params, &n.renames).as_deref(), Some("there is no parameter 'x' to rename"));
        let n = parse_signature("a as first, b as second=2").unwrap();
        let old = renamed(&d.params, &n.renames);
        let c = call_renamed(&call_at(&t, s, s.find("f(1, b=3)").unwrap()).unwrap(), &n.renames);
        assert_eq!(rewrite_args(&old, &n.params, &c, false).unwrap(), "1, second=3");
        let c = call_renamed(&call_at(&t, s, s.find("f(a=4)").unwrap()).unwrap(), &n.renames);
        assert_eq!(rewrite_args(&old, &n.params, &c, false).unwrap(), "first=4");
        let mut e = rename_in_body(&t, s, 4, &n.renames).unwrap();
        e.sort_by_key(|x| std::cmp::Reverse(x.0.start));
        let mut out = s.to_string();
        for (r, v) in e {
            out.replace_range(r, &v);
        }
        assert!(out.contains("    c = first + second\n"));
        assert_eq!(rename_problems(&d.params, &[("zz".into(), "q".into())]).as_deref(), Some("there is no parameter 'zz' to rename"));
        assert!(rename_in_body(&t, s, 4, &[("a".into(), "c".into())]).unwrap_err().contains("'c' is already used"));
    }

    #[test]
    fn rewrites_unusual_calls() {
        let go = |old: &str, new: &str, call: &str| {
            let s = format!("f({call})\n");
            let t = tree(&s);
            rewrite_args(&parse_params(old).unwrap(), &parse_params(new).unwrap(), &call_at(&t, &s, 0).unwrap(), false)
        };
        let ok = |old: &str, new: &str, call: &str| go(old, new, call).unwrap();
        // `*args` keep their place behind a new parameter.
        assert_eq!(ok("a, *args", "a, b=0, *args", "1, 2, 3"), "1, 0, 2, 3");
        assert_eq!(ok("a, *args", "a, b=0, *args", "1"), "1");
        assert!(go("a, *args", "a", "1, 2").is_err());
        assert!(go("a", "a, b", "1").unwrap_err().contains("'b'"));
        assert!(go("a, *args", "a, b=g(), *args", "1, 2").is_err());
        // Keyword-only and back, positional-only.
        assert_eq!(ok("a, b", "a, *, b", "1, 2"), "1, b=2");
        assert_eq!(ok("a, *, b", "b, a", "1, b=2"), "b=2, a=1");
        assert_eq!(ok("a, b", "a, b, /", "a=1, b=2"), "1, 2");
        assert!(go("a, b=1, c=2", "b=1, c=2, a=0, /", "1").is_err());
        // `**kwargs`: names that belong to them stay.
        assert_eq!(ok("a, b=1, **kw", "a, **kw", "1, b=3, z=4"), "1, z=4");
        assert_eq!(ok("a, **kw", "a, z=0, **kw", "1, y=3, z=4"), "1, z=4, y=3");
        assert!(go("a", "a, b=1", "1, q=2").is_err());
        // Sequences and mappings.
        assert_eq!(ok("a, b, c", "b, a, c", "1, 2, *x"), "2, 1, *x");
        assert_eq!(ok("a, b, c=1", "a, b, c=1, d=2", "*x"), "*x");
        assert_eq!(ok("a, *r, k=1", "a, *r, k=1, m=2", "*x, k=3, **y").as_str(), "*x, k=3, **y");
        assert!(go("a, b, c", "a, c, b", "1, *x").is_err() && go("a, b", "a", "**x").is_err());
        // A default that is gone is written out.
        assert_eq!(ok("a, b=2", "a, b", "1"), "1, 2");
        assert!(go("a, b=g()", "a, b", "1").is_err());
        // Lines and comments stay.
        assert_eq!(ok("a, b", "b, a", "\n    1,  # one\n    b=2,\n"), "\n    b=2,\n    a=1,  # one\n");
        assert!(go("a, b", "b, a", "1,  # one\n 2").is_err());
    }

    #[test]
    fn rewrites_calls() {
        let s = "def f(a, b, c=1):\n    pass\n\nf(1, 2, c=3)\nobj.g(5, b=6)\n";
        let t = tree(s);
        let old = definition_at(&t, s, 4).unwrap().params;
        let call = call_at(&t, s, s.find("f(1").unwrap()).unwrap();
        assert_eq!(&s[call.args_range.clone()], "1, 2, c=3");
        // Swap a and b, drop c, add d with a default.
        let new = parse_params("b, a, d=0").unwrap();
        assert_eq!(rewrite_args(&old, &new, &call, false).unwrap(), "2, 1");
        // Drop a: b can still go first by position.
        assert_eq!(rewrite_args(&old, &parse_params("b, c=1").unwrap(), &call, false).unwrap(), "2, c=3");
        // A gap: c goes by keyword after a missing new parameter.
        assert_eq!(rewrite_args(&old, &parse_params("a, d=0, c=1").unwrap(), &call, false).unwrap(), "1, c=3");
        let m = call_at(&t, s, s.find("g(").unwrap()).unwrap();
        assert!(m.through_attribute);
        let mold = parse_params("self, a, b").unwrap();
        assert_eq!(rewrite_args(&mold, &parse_params("self, b, a").unwrap(), &m, true).unwrap(), "b=6, a=5");
        assert!(call_at(&t, s, 4).is_none());
        assert_eq!(signature_problems(&old, &parse_params("a, b, x").unwrap()).as_deref(), Some("new parameter 'x' needs a default value (x=…)"));
        assert!(parse_params("a, (").is_err());
    }

    #[test]
    fn moves_imports() {
        let s = "\"\"\"Doc.\"\"\"\nimport os.path\nfrom shapes import Square, Circle as C\nfrom x import y\n\nprint(Square)\n";
        let t = tree(s);
        let im = imports(&t, s);
        assert_eq!(im[0].names, vec![("os".to_string(), "os.path".to_string())]);
        assert_eq!(im[1].names[1], ("C".to_string(), "Circle".to_string()));
        assert_eq!(&s[..import_row_byte(&t, s)], "\"\"\"Doc.\"\"\"\nimport os.path\nfrom shapes import Square, Circle as C\nfrom x import y\n");
        let names = names_in(&t, s, s.find("print").unwrap()..s.len());
        assert!(names.contains("Square") && !names.contains("os"));
    }

    #[test]
    fn new_params_and_fields() {
        let ap = |t: &str, new: &str| {
            let tr = tree(t);
            let d = definition_at(&tr, t, t.find("pass").unwrap()).unwrap();
            let (r, s) = add_param(&d, new).unwrap();
            format!("{}{s}{}", &t[..r.start], &t[r.end..])
        };
        assert_eq!(ap("def f(a, *args):\n    pass\n", "x=None"), "def f(a, x=None, *args):\n    pass\n");
        assert_eq!(ap("def f(a):\n    pass\n", "x=None"), "def f(a, x=None):\n    pass\n");
        assert_eq!(ap("def f():\n    pass\n", "x=None"), "def f(x=None):\n    pass\n");
        let set = |t: &str, at: &str| {
            let tr = tree(t);
            init_set(&tr, t, t.find(at).unwrap(), "self.v = None").map(|(r, s)| format!("{}{s}{}", &t[..r.start], &t[r.end..]))
        };
        let t = "class A:\n    def __init__(self):\n        self.a = 1\n\n    def g(self):\n        return self.v\n";
        assert_eq!(
            set(t, "return").unwrap(),
            "class A:\n    def __init__(self):\n        self.a = 1\n        self.v = None\n\n    def g(self):\n        return self.v\n"
        );
        assert_eq!(set(t, "self.a"), None);
        let t = "class A:\n    def g(self):\n        return self.v\n";
        assert_eq!(set(t, "return").unwrap(), "class A:\n    def __init__(self):\n        self.v = None\n\n    def g(self):\n        return self.v\n");
    }

    #[test]
    fn locals_and_fields() {
        let s = "LIMIT = 3


class A:
    \"\"\"Doc.\"\"\"

    def m(self, x):
        y = x + 1
        for i, j in z:
            pass
        return y


class B:
    def __init__(self):
        self.a = 1

    def n(self):
        return 2
";
        let t = tree(s);
        assert_eq!(top_names(&t, s), vec!["LIMIT", "A", "B"]);
        let l = local_names(&t, s, s.find("return y").unwrap());
        let mut v: Vec<&String> = l.iter().collect();
        v.sort();
        assert_eq!(v, vec!["i", "j", "self", "x", "y"]);
        let (at, ind, new) = init_insertion(&t, s, s.find("return y").unwrap()).unwrap();
        assert_eq!((&s[at - 11..at], ind.as_str(), new), ("\"\"\"Doc.\"\"\"\n", "    ", true));
        let (at, ind, new) = init_insertion(&t, s, s.find("return 2").unwrap()).unwrap();
        assert_eq!((&s[at - 11..at], ind.as_str(), new), ("self.a = 1\n", "        ", false));
    }
}
