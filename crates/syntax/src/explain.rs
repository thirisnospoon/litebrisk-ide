//! What a dense piece of Python does, in plain words with the names of the code: slices,
//! comprehensions, decorators, unpacking, lambdas, chained comparisons, f-string formats, `:=`,
//! `*args`, `yield from`. Told by rules from the syntax tree, in the order Python works, with
//! the longer code that does the same where there is one. What the rules do not know gets no
//! explanation: a wrong one is worse than none.

use i18n::{mark, tr};
use tree_sitter::{Node, Tree};

/// Longer pieces of code are cut in the text.
const MAX_CODE: usize = 60;
/// More steps than this explain nothing.
const MAX_STEPS: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explanation {
    pub title: &'static str,
    /// In the order Python takes them. Code is in backticks.
    pub steps: Vec<String>,
    /// Longer code that does the same.
    pub same_as: Option<String>,
}

impl Explanation {
    pub fn markdown(&self) -> String {
        let mut out = format!("**{}**\n\n", tr(self.title));
        for (i, s) in self.steps.iter().enumerate() {
            match self.steps.len() {
                1 => out.push_str(&format!("{s}\n")),
                // Two spaces at the end: a new line.
                _ => out.push_str(&format!("{}. {s}  \n", i + 1)),
            }
        }
        if let Some(code) = &self.same_as {
            out.push_str(&format!("\n{}\n\n```python\n{code}\n```\n", tr("The same in longer code:")));
        }
        out
    }
}

/// The innermost piece around the byte `at` that has something to explain.
pub fn explain(tree: &Tree, text: &str, at: usize) -> Option<Explanation> {
    let root = tree.root_node();
    let c = Code { text, at };
    // The caret after the last character of a piece is still on it.
    let on = |at: usize| root.descendant_for_byte_range(at, at).filter(|n| n.byte_range().len() < root.byte_range().len());
    [Some(at), at.checked_sub(1)].into_iter().flatten().filter_map(on).find_map(|n| {
        let mut next = Some(n);
        while let Some(n) = next {
            if matches!(n.kind(), "block" | "module" | "comment") {
                return None;
            }
            if let Some(e) = c.rule(n) {
                // Words about code that is not whole would be guesses.
                return (!n.has_error() && e.steps.len() <= MAX_STEPS).then_some(e);
            }
            next = n.parent();
        }
        None
    })
}

/// `{name}`s of a translated text filled in, in one pass: the code put in may have braces.
fn say(text: &'static str, args: &[(&str, &str)]) -> String {
    let mut rest = tr(text);
    let mut out = String::new();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let hit = args.iter().find_map(|(k, v)| Some((*v, rest[1..].strip_prefix(k)?.strip_prefix('}')?)));
        match hit {
            Some((v, after)) => {
                out.push_str(v);
                rest = after;
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

fn named(n: Node) -> Vec<Node> {
    n.named_children(&mut n.walk()).filter(|c| c.kind() != "comment").collect()
}

struct Code<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Code<'a> {
    fn src(&self, n: Node) -> &'a str {
        self.text.get(n.byte_range()).unwrap_or("")
    }

    fn holds(&self, n: Node) -> bool {
        n.start_byte() <= self.at && self.at <= n.end_byte()
    }

    /// Code in backticks, on one line, cut when it is long.
    fn code(&self, n: Node) -> String {
        let one = self.src(n).split_whitespace().collect::<Vec<_>>().join(" ");
        match one.char_indices().nth(MAX_CODE) {
            Some((i, _)) => format!("`{}…`", &one[..i]),
            None => format!("`{one}`"),
        }
    }

    /// Code for the longer version: only what is on one line keeps its meaning in another place.
    fn line(&self, n: Node) -> Option<&'a str> {
        Some(self.src(n)).filter(|s| !s.contains(['\n', '#']))
    }

    fn rule(&self, n: Node) -> Option<Explanation> {
        match n.kind() {
            "subscript" => self.slice(n),
            "list_comprehension" | "set_comprehension" | "dictionary_comprehension" | "generator_expression" => self.comprehension(n),
            "decorated_definition" => self.decorators(n),
            "assignment" => self.unpacking(n.child_by_field_name("left")?, n.child_by_field_name("right")?),
            "for_statement" => {
                let left = n.child_by_field_name("left")?;
                self.holds(left).then(|| self.unpacking_items(left, n.child_by_field_name("right")?)).flatten()
            }
            "lambda" => self.lambda(n),
            "comparison_operator" => self.chain(n),
            "string" => self.format(n),
            "named_expression" => self.walrus(n),
            "parameters" | "lambda_parameters" => self.parameters(n),
            "call" => self.call(n),
            "list" | "tuple" | "set" | "dictionary" => self.display(n),
            "yield" => self.yield_from(n),
            _ => None,
        }
    }

    fn slice(&self, n: Node) -> Option<Explanation> {
        let value = n.child_by_field_name("value")?;
        let subscripts: Vec<Node> = n.children_by_field_name("subscript", &mut n.walk()).collect();
        let [s] = subscripts[..] else { return None };
        if s.kind() != "slice" {
            return None;
        }
        // The parts by the colons around them.
        let mut parts: [Option<Node>; 3] = [None; 3];
        let mut i = 0;
        for c in s.children(&mut s.walk()) {
            match c.kind() {
                ":" => i += 1,
                _ if c.is_named() && i < 3 => parts[i] = Some(c),
                _ => return None,
            }
        }
        let number = |n: Node| self.src(n).replace([' ', '_'], "").parse::<i64>().ok();
        let step = parts[2].map(number);
        if step == Some(Some(0)) {
            return None;
        }
        let back = matches!(step, Some(Some(s)) if s < 0);
        let of = self.code(value);
        let mut steps = Vec::new();
        let parent = n.parent()?;
        let target = parent.child_by_field_name("left").is_some_and(|l| l.id() == n.id());
        steps.push(match parent.kind() {
            "assignment" if target => say(mark("Replaces a part of {items} with the items of what is on the right"), &[("items", &of)]),
            "augmented_assignment" if target => return None,
            "delete_statement" => say(mark("Deletes a part of {items}"), &[("items", &of)]),
            _ if parts.iter().all(Option::is_none) => say(mark("Takes all of {items}: a list gives a new list with the same items"), &[("items", &of)]),
            _ => say(mark("Takes a part of {items}; the first item has the index 0"), &[("items", &of)]),
        });
        if let Some(p) = parts[0] {
            let c = self.code(p);
            steps.push(match number(p) {
                Some(i) if i < 0 => say(mark("Starts at item {n} from the end"), &[("n", &i.unsigned_abs().to_string())]),
                Some(i) => say(mark("Starts at the index {n}"), &[("n", &i.to_string())]),
                None => say(mark("Starts at the index {i}; a negative one counts from the end"), &[("i", &c)]),
            });
        } else if back {
            steps.push(tr("Starts at the last item").into());
        }
        if let Some(p) = parts[1] {
            let c = self.code(p);
            steps.push(match number(p) {
                Some(i) if i < 0 && !back => say(mark("Stops before item {n} from the end"), &[("n", &i.unsigned_abs().to_string())]),
                Some(i) if i < 0 => say(mark("Stops before it comes to item {n} from the end"), &[("n", &i.unsigned_abs().to_string())]),
                Some(i) => say(mark("Stops before the index {n}: that item is not taken"), &[("n", &i.to_string())]),
                None => say(mark("Stops before the index {i}: that item is not taken; a negative one counts from the end"), &[("i", &c)]),
            });
        } else if parts[0].is_some() || parts[2].is_some() {
            steps.push(if back { tr("Goes to the first item") } else { tr("Goes to the end") }.into());
        }
        if let Some(p) = parts[2] {
            steps.push(match number(p) {
                Some(1) => tr("Takes every item").into(),
                Some(-1) => tr("Goes backwards: the items come in the reverse order").into(),
                Some(i) if i < 0 => say(mark("Goes backwards and takes every item number {n}"), &[("n", &i.unsigned_abs().to_string())]),
                Some(i) => say(mark("Takes only every item number {n}, beginning with the first"), &[("n", &i.to_string())]),
                None => say(mark("Moves by {step} items each time; a negative step goes backwards"), &[("step", &self.code(p))]),
            });
        }
        Some(Explanation { title: mark("Slice"), steps, same_as: None })
    }

    fn comprehension(&self, n: Node) -> Option<Explanation> {
        let kind = n.kind();
        let body = n.child_by_field_name("body")?;
        let mut steps = Vec::new();
        let mut long = Vec::new();
        let mut whole = true;
        for c in named(n).into_iter().filter(|c| c.id() != body.id()) {
            let pad = "    ".repeat(long.len());
            match c.kind() {
                "for_in_clause" => {
                    let (left, right) = (c.child_by_field_name("left")?, c.child_by_field_name("right")?);
                    // `for x in a, b` has several; Python 3 has no such code.
                    if c.children_by_field_name("right", &mut c.walk()).count() != 1 {
                        return None;
                    }
                    let waits = c.child(0).is_some_and(|k| k.kind() == "async");
                    let args = [("x", self.code(left)), ("items", self.code(right))];
                    let args = args.each_ref().map(|(k, v)| (*k, v.as_str()));
                    steps.push(match (steps.is_empty(), waits) {
                        (true, false) => say(mark("Takes {x} from {items}, one after another"), &args),
                        (false, false) => say(mark("For each of those takes {x} from {items}, one after another"), &args),
                        (_, true) => say(mark("Waits for each {x} that {items} gives"), &args),
                    });
                    match (self.line(left), self.line(right)) {
                        (Some(l), Some(r)) => long.push(format!("{pad}{}for {l} in {r}:", if waits { "async " } else { "" })),
                        _ => whole = false,
                    }
                }
                "if_clause" => {
                    let test = c.named_child(0)?;
                    steps.push(say(mark("Goes on only when {test} is true"), &[("test", &self.code(test))]));
                    match self.line(test) {
                        Some(t) => long.push(format!("{pad}if {t}:")),
                        None => whole = false,
                    }
                }
                _ => return None,
            }
        }
        let value = self.code(body);
        let pad = "    ".repeat(long.len());
        let (title, first, last) = match kind {
            "list_comprehension" => (mark("List comprehension"), "result = []", self.line(body).map(|b| format!("{pad}result.append({b})"))),
            "set_comprehension" => (mark("Set comprehension"), "result = set()", self.line(body).map(|b| format!("{pad}result.add({b})"))),
            "dictionary_comprehension" => {
                let (key, value) = (body.child_by_field_name("key")?, body.child_by_field_name("value")?);
                let last = self.line(key).zip(self.line(value)).map(|(k, v)| format!("{pad}result[{k}] = {v}"));
                (mark("Dict comprehension"), "result = {}", last)
            }
            _ => (mark("Generator expression"), "", None),
        };
        steps.push(match kind {
            "list_comprehension" => say(mark("Adds {value} to a new list"), &[("value", &value)]),
            "set_comprehension" => say(mark("Adds {value} to a new set, which keeps equal values once"), &[("value", &value)]),
            "dictionary_comprehension" => {
                let (k, v) = (self.code(body.child_by_field_name("key")?), self.code(body.child_by_field_name("value")?));
                say(mark("Stores {value} under the key {key} in a new dict; the last one wins when a key repeats"), &[("key", &k), ("value", &v)])
            }
            _ => say(mark("Gives {value}. Nothing is worked out until somebody asks for the next value, and it can be gone through only once"), &[("value", &value)]),
        });
        let same_as = last.filter(|_| whole && !first.is_empty()).map(|l| format!("{first}\n{}\n{l}", long.join("\n")));
        Some(Explanation { title, steps, same_as })
    }

    fn decorators(&self, n: Node) -> Option<Explanation> {
        let of = n.child_by_field_name("definition")?;
        let all: Vec<Node> = named(n).into_iter().filter(|c| c.kind() == "decorator").collect();
        if !all.iter().any(|d| self.holds(*d)) {
            return None;
        }
        let name = self.src(of.child_by_field_name("name")?);
        let quoted = format!("`{name}`");
        let made: Vec<Node> = all.iter().filter_map(|d| d.named_child(0)).collect();
        let mut steps = Vec::new();
        for m in made.iter().filter(|m| m.kind() == "call") {
            steps.push(say(mark("Calls {call}: what it returns is the decorator"), &[("call", &self.code(*m))]));
        }
        steps.push(match of.kind() {
            "class_definition" => say(mark("Makes the class {name}"), &[("name", &quoted)]),
            _ => say(mark("Makes the function {name}; its body does not run yet"), &[("name", &quoted)]),
        });
        for (i, m) in made.iter().rev().enumerate() {
            let args = [("name", quoted.as_str()), ("decorator", &self.code(*m))];
            steps.push(match i {
                0 => say(mark("Passes it to {decorator}; what comes back is {name} from now on"), &args),
                _ => say(mark("Passes that to {decorator}, and again what comes back is {name}"), &args),
            });
        }
        let lines: Option<Vec<&str>> = made.iter().map(|m| self.line(*m)).collect();
        let same_as = lines.map(|l| {
            let open: String = l.iter().map(|d| format!("{d}(")).collect();
            let head = if of.kind() == "class_definition" { format!("class {name}:") } else { format!("def {name}(...):") };
            format!("{head}\n    ...\n\n{name} = {open}{name}{}", ")".repeat(l.len()))
        });
        Some(Explanation { title: if all.len() > 1 { mark("Decorators") } else { mark("Decorator") }, steps, same_as })
    }

    /// The names on the left of `=`, with what each gets.
    fn targets(&self, left: Node) -> Option<Vec<String>> {
        let items = named(left);
        let star = items.iter().position(|i| i.kind() == "list_splat_pattern");
        if items.is_empty() || items.iter().filter(|i| i.kind() == "list_splat_pattern").count() > 1 {
            return None;
        }
        let mut out = Vec::new();
        out.push(match star {
            None => say(mark("There have to be exactly {n} items, else it is a ValueError"), &[("n", &items.len().to_string())]),
            Some(_) => say(mark("There have to be {n} items at least, else it is a ValueError"), &[("n", &(items.len() - 1).to_string())]),
        });
        for (i, t) in items.iter().enumerate() {
            let name = self.code(*t);
            let nth = (i + 1).to_string();
            let from_end = (items.len() - i).to_string();
            out.push(match (t.kind(), star) {
                ("list_splat_pattern", _) => {
                    let name = self.code(t.named_child(0)?);
                    let args = [("name", name.as_str())];
                    match (i == 0, i + 1 == items.len()) {
                        (_, true) => say(mark("{name} gets a list of all the rest, empty when nothing is left"), &args),
                        (true, _) => say(mark("{name} gets a list of all that come before them, empty when there are none"), &args),
                        _ => say(mark("{name} gets a list of all between them, empty when there are none"), &args),
                    }
                }
                ("tuple_pattern" | "list_pattern" | "pattern_list", None) => say(mark("Item {n} is itself unpacked into {name}"), &[("n", &nth), ("name", &name)]),
                ("tuple_pattern" | "list_pattern" | "pattern_list", Some(_)) => return None,
                (_, Some(s)) if i > s && i + 1 == items.len() => say(mark("{name} gets the last item"), &[("name", &name)]),
                (_, Some(s)) if i > s => say(mark("{name} gets item {n} from the end"), &[("n", &from_end), ("name", &name)]),
                _ => say(mark("{name} gets item {n}"), &[("n", &nth), ("name", &name)]),
            });
        }
        Some(out)
    }

    fn unpacking(&self, left: Node, right: Node) -> Option<Explanation> {
        if !matches!(left.kind(), "pattern_list" | "tuple_pattern" | "list_pattern") || matches!(right.kind(), "assignment" | "augmented_assignment") {
            return None;
        }
        let mut steps = vec![match right.kind() {
            // `a, b = b, a`
            "expression_list" | "tuple" => say(mark("Works out all of {right} first, so names on both sides can change places"), &[("right", &self.code(right))]),
            _ => say(mark("Works out {right} and goes through its items"), &[("right", &self.code(right))]),
        }];
        steps.extend(self.targets(left)?);
        Some(Explanation { title: mark("Unpacking"), steps, same_as: None })
    }

    fn unpacking_items(&self, left: Node, right: Node) -> Option<Explanation> {
        if !matches!(left.kind(), "pattern_list" | "tuple_pattern" | "list_pattern") {
            return None;
        }
        let mut steps = vec![say(mark("Takes the next item from {items} each time and unpacks it"), &[("items", &self.code(right))])];
        steps.extend(self.targets(left)?);
        Some(Explanation { title: mark("Unpacking"), steps, same_as: None })
    }

    fn lambda(&self, n: Node) -> Option<Explanation> {
        let body = n.child_by_field_name("body")?;
        let params = n.child_by_field_name("parameters");
        let value = self.code(body);
        let first = match params {
            Some(p) => say(mark("Makes a function without a name that takes {parameters}"), &[("parameters", &self.code(p))]),
            None => tr("Makes a function without a name that takes nothing").into(),
        };
        let later = say(mark("Each call works out {value} and returns it; until then nothing of it runs"), &[("value", &value)]);
        let args = params.map_or(Some(""), |p| self.line(p));
        let same_as = args.zip(self.line(body)).map(|(a, b)| format!("def function({a}):\n    return {b}"));
        Some(Explanation { title: mark("Lambda"), steps: vec![first, later], same_as })
    }

    fn chain(&self, n: Node) -> Option<Explanation> {
        let operands = named(n);
        let signs: Vec<&str> = n.children(&mut n.walk()).filter(|c| !c.is_named() || matches!(c.kind(), "is not" | "not in")).filter(|c| c.kind() != "comment").map(|c| self.src(c)).collect();
        let operands: Vec<Node> = operands.into_iter().filter(|c| !matches!(c.kind(), "is not" | "not in")).collect();
        if signs.len() < 2 || operands.len() != signs.len() + 1 {
            return None;
        }
        let mut steps = Vec::new();
        for (i, sign) in signs.iter().enumerate() {
            let sign = sign.split_whitespace().collect::<Vec<_>>().join(" ");
            let pair = format!("`{} {sign} {}`", self.code(operands[i]).trim_matches('`'), self.code(operands[i + 1]).trim_matches('`'));
            steps.push(match i {
                0 => say(mark("Checks {pair}"), &[("pair", &pair)]),
                _ => say(mark("Only when that is true, checks {pair}"), &[("pair", &pair)]),
            });
        }
        let simple = |n: &Node| matches!(n.kind(), "identifier" | "integer" | "float" | "string" | "none" | "true" | "false");
        let middle = &operands[1..operands.len() - 1];
        steps.push(match middle.iter().find(|m| !simple(m)) {
            Some(m) => say(mark("The result is true when all are. {middle} is worked out once"), &[("middle", &self.code(*m))]),
            None => tr("The result is true when all are").into(),
        });
        let lines: Option<Vec<&str>> = operands.iter().map(|o| self.line(*o)).collect();
        let same_as = lines.filter(|_| middle.iter().all(simple)).map(|l| signs.iter().enumerate().map(|(i, s)| format!("{} {s} {}", l[i], l[i + 1])).collect::<Vec<_>>().join(" and "));
        Some(Explanation { title: mark("Chained comparison"), steps, same_as })
    }

    fn format(&self, n: Node) -> Option<Explanation> {
        let part = |i: &Node| i.child_by_field_name("format_specifier").is_some() || i.child_by_field_name("type_conversion").is_some() || self.shows_name(*i);
        let mut fields: Vec<Node> = named(n).into_iter().filter(|c| c.kind() == "interpolation" && part(c)).collect();
        if let Some(one) = fields.iter().copied().find(|f| self.holds(*f)) {
            fields = vec![one];
        }
        let steps: Option<Vec<String>> = fields.iter().map(|f| self.field(*f)).collect();
        let steps = steps.filter(|s| !s.is_empty())?;
        Some(Explanation { title: mark("Format of a value in a string"), steps, same_as: None })
    }

    /// `{x=}`
    fn shows_name(&self, field: Node) -> bool {
        field.children(&mut field.walk()).any(|c| c.kind() == "=")
    }

    fn field(&self, f: Node) -> Option<String> {
        let value = self.code(f.child_by_field_name("expression")?);
        let mut parts = Vec::new();
        if self.shows_name(f) {
            parts.push(say(mark("the code {value} itself and = before it"), &[("value", &value)]));
        }
        match f.child_by_field_name("type_conversion").map(|c| self.src(c)) {
            Some("!r") => parts.push(tr("as repr() writes it, a text in quotes").into()),
            Some("!s") => parts.push(tr("as str() writes it").into()),
            Some("!a") => parts.push(tr("as ascii() writes it: other letters become codes").into()),
            Some(_) => return None,
            None => {}
        }
        if let Some(s) = f.child_by_field_name("format_specifier") {
            let spec = self.src(s).strip_prefix(':')?;
            match spec_words(spec) {
                Some(words) => parts.extend(words),
                None if spec.is_empty() => {}
                // A date reads its own, and a nested `{width}` is known when the program runs.
                None => parts.push(say(mark("in the format `{spec}`, which the value reads itself"), &[("spec", spec)])),
            }
        }
        (!parts.is_empty()).then(|| format!("{value}: {}", parts.join(", ")))
    }

    fn walrus(&self, n: Node) -> Option<Explanation> {
        let (name, value) = (n.child_by_field_name("name")?, n.child_by_field_name("value")?);
        let args = [("name", self.code(name)), ("value", self.code(value))];
        let args = args.each_ref().map(|(k, v)| (*k, v.as_str()));
        let steps = vec![say(mark("Works out {value} and stores it as {name}"), &args), say(mark("The same value takes the place of the brackets, so {name} can be used right after"), &args)];
        // Only where the assignment is the first thing the condition does.
        let mut top = n;
        while let Some(p) = top.parent().filter(|p| p.kind() == "parenthesized_expression" || p.kind() == "comparison_operator" && p.named_child(0).is_some_and(|f| f.id() == top.id())) {
            top = p;
        }
        let test = top.parent().filter(|p| p.kind() == "if_statement" && p.child_by_field_name("condition").is_some_and(|c| c.id() == top.id()));
        let same_as = test.and_then(|_| {
            let (n1, v) = (self.line(name)?, self.line(value)?);
            let all = self.line(top)?;
            let inner = self.src(n);
            let rest = all.replacen(&format!("({inner})"), n1, 1);
            (rest != all).then(|| format!("{n1} = {v}\nif {rest}:\n    ..."))
        });
        Some(Explanation { title: mark("Assignment inside an expression"), steps, same_as })
    }

    fn parameters(&self, n: Node) -> Option<Explanation> {
        let mut steps = Vec::new();
        let items = named(n);
        for (i, p) in items.iter().enumerate() {
            let inner = if p.kind() == "typed_parameter" { p.named_child(0)? } else { *p };
            let name = || inner.named_child(0).map(|n| self.code(n));
            match inner.kind() {
                "list_splat_pattern" => steps.push(say(mark("{name} collects the positional arguments that are left over, as a tuple"), &[("name", &name()?)])),
                "dictionary_splat_pattern" => steps.push(say(mark("{name} collects the keyword arguments that no other parameter takes, as a dict"), &[("name", &name()?)])),
                "keyword_separator" => steps.push(tr("What comes after `*` can be given only by name").into()),
                "positional_separator" => steps.push(tr("What comes before `/` can be given only by position").into()),
                _ => {}
            }
            // `*args, key`: like after a bare `*`.
            if inner.kind() == "list_splat_pattern" && items[i + 1..].iter().any(|p| !p.kind().contains("splat") && !(p.kind() == "typed_parameter" && p.named_child(0).is_some_and(|k| k.kind().contains("splat")))) {
                steps.push(say(mark("What comes after {name} can be given only by name"), &[("name", &name()?)]));
            }
        }
        (!steps.is_empty()).then(|| Explanation { title: mark("Parameters"), steps, same_as: None })
    }

    fn call(&self, n: Node) -> Option<Explanation> {
        let args = n.child_by_field_name("arguments").filter(|a| a.kind() == "argument_list")?;
        let mut steps = Vec::new();
        for a in named(args) {
            let value = || a.named_child(0).map(|v| self.code(v));
            match a.kind() {
                "list_splat" => steps.push(say(mark("The items of {items} become separate positional arguments"), &[("items", &value()?)])),
                "dictionary_splat" => steps.push(say(mark("The keys of {items} become the names of arguments, with their values"), &[("items", &value()?)])),
                _ => {}
            }
        }
        if steps.is_empty() {
            return None;
        }
        steps.push(say(mark("Calls {function} with all of them"), &[("function", &self.code(n.child_by_field_name("function")?))]));
        Some(Explanation { title: mark("Arguments from a collection"), steps, same_as: None })
    }

    fn display(&self, n: Node) -> Option<Explanation> {
        let items = named(n);
        if !items.iter().any(|i| matches!(i.kind(), "list_splat" | "dictionary_splat")) {
            return None;
        }
        let mut steps = Vec::new();
        for i in &items {
            steps.push(match i.kind() {
                "list_splat" => say(mark("Puts in all items of {items}"), &[("items", &self.code(i.named_child(0)?))]),
                "dictionary_splat" => say(mark("Puts in all keys and values of {items}"), &[("items", &self.code(i.named_child(0)?))]),
                _ => say(mark("Puts in {item}"), &[("item", &self.code(*i))]),
            });
        }
        let title = match n.kind() {
            "list" => mark("New list"),
            "tuple" => mark("New tuple"),
            "set" => mark("New set"),
            _ => {
                steps.push(tr("When a key repeats, the last value wins").into());
                mark("New dict")
            }
        };
        Some(Explanation { title, steps, same_as: None })
    }

    fn yield_from(&self, n: Node) -> Option<Explanation> {
        n.children(&mut n.walk()).find(|c| c.kind() == "from")?;
        let of = n.named_child(0)?;
        let value = self.code(of);
        let args = [("items", value.as_str())];
        let steps = vec![
            say(mark("Gives each item of {items} to whoever goes through this generator, one after another"), &args),
            say(mark("What is sent into this generator goes to {items}"), &args),
            say(mark("Goes on when {items} ends; when that is a generator, the expression has the value it returned"), &args),
        ];
        let alone = n.parent().is_some_and(|p| p.kind() == "expression_statement");
        let same_as = self.line(of).filter(|_| alone).map(|v| format!("for item in {v}:\n    yield item"));
        Some(Explanation { title: mark("yield from"), steps, same_as })
    }
}

/// The standard format of numbers and texts in words: `>10,.2f`. None when it is not one.
fn spec_words(spec: &str) -> Option<Vec<String>> {
    let mut c: Vec<char> = spec.chars().collect();
    let is_align = |c: &char| matches!(c, '<' | '>' | '^' | '=');
    let (mut fill, mut align) = (None, None);
    if c.len() > 1 && is_align(&c[1]) {
        (fill, align) = (Some(c[0]), Some(c[1]));
        c.drain(..2);
    } else if c.first().is_some_and(is_align) {
        align = Some(c.remove(0));
    }
    let mut take = |all: &[char]| c.first().copied().filter(|x| all.contains(x)).inspect(|_| {
        c.remove(0);
    });
    let sign = take(&['+', '-', ' ']);
    let no_minus_zero = take(&['z']).is_some();
    let prefix = take(&['#']).is_some();
    let zeros = take(&['0']).is_some();
    let digits = |c: &mut Vec<char>| {
        let n = c.iter().take_while(|x| x.is_ascii_digit()).count();
        c.drain(..n).collect::<String>()
    };
    let width = digits(&mut c);
    let group = c.first().copied().filter(|x| matches!(x, ',' | '_'));
    if group.is_some() {
        c.remove(0);
    }
    let mut precision = String::new();
    if c.first() == Some(&'.') {
        c.remove(0);
        precision = digits(&mut c);
        if precision.is_empty() {
            return None;
        }
    }
    let kind = match c[..] {
        [] => None,
        [k] if "bcdeEfFgGnosxX%".contains(k) => Some(k),
        _ => return None,
    };
    if no_minus_zero || width.is_empty() && (align.is_some() || zeros) {
        return None;
    }
    let mut out = Vec::new();
    let after = |default: &str| if precision.is_empty() { default.to_string() } else { precision.clone() };
    let digits_after = |n: String| say(mark("{n} digits after the point"), &[("n", &n)]);
    match kind {
        Some('f' | 'F') => out.push(digits_after(after("6"))),
        Some('e' | 'E') => out.push(say(mark("in the form 1.5e+03 with {n} digits after the point"), &[("n", &after("6"))])),
        Some('g' | 'G') => out.push(say(mark("{n} significant digits"), &[("n", &after("6"))])),
        Some('%') => {
            out.push(tr("times 100 and with a percent sign").into());
            out.push(digits_after(after("6")));
        }
        Some('d') if precision.is_empty() => out.push(tr("a whole number").into()),
        Some('x' | 'X') if precision.is_empty() => out.push(tr("in the hexadecimal system").into()),
        Some('o') if precision.is_empty() => out.push(tr("in the octal system").into()),
        Some('b') if precision.is_empty() => out.push(tr("in the binary system").into()),
        Some('c') if precision.is_empty() => out.push(tr("the character with this number").into()),
        Some('n') => out.push(tr("a number the way the system's language writes it").into()),
        Some('s') if precision.is_empty() => out.push(tr("a text").into()),
        Some('s') => out.push(say(mark("{n} characters of the text at most"), &[("n", &precision)])),
        None if !precision.is_empty() => out.push(say(mark("{n} characters at most of a text, or {n} significant digits of a number"), &[("n", &precision)])),
        None => {}
        _ => return None,
    }
    if prefix {
        match kind {
            Some('x' | 'X' | 'o' | 'b') => out.push(tr("with its prefix, like 0x").into()),
            _ => return None,
        }
    }
    match group {
        Some(',') => out.push(tr("a comma between the thousands").into()),
        Some(_) => out.push(tr("an underscore between groups of digits").into()),
        None => {}
    }
    match sign {
        Some('+') => out.push(tr("a plus before a number that is not negative").into()),
        Some(' ') => out.push(tr("a space before a number that is not negative").into()),
        _ => {}
    }
    if !width.is_empty() {
        let args = [("n", width.as_str())];
        out.push(match align {
            Some('<') => say(mark("at the left of a field of {n} characters"), &args),
            Some('>') => say(mark("at the right of a field of {n} characters"), &args),
            Some('^') => say(mark("in the middle of a field of {n} characters"), &args),
            _ => say(mark("{n} characters wide at least"), &args),
        });
        match fill {
            Some(f) if f != ' ' => out.push(say(mark("filled up with `{fill}`"), &[("fill", &f.to_string())])),
            None if zeros => out.push(tr("filled up with zeros").into()),
            _ => {}
        }
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_full, Lang};

    /// The explanation at `|`.
    fn at(code: &str) -> Option<Explanation> {
        let at = code.find('|').unwrap();
        let text = code.replacen('|', "", 1);
        explain(&parse_full(Lang::Python, &text, None).unwrap(), &text, at)
    }

    fn steps(code: &str) -> Vec<String> {
        at(code).unwrap_or_else(|| panic!("{code}")).steps
    }

    fn long(code: &str) -> String {
        at(code).unwrap().same_as.unwrap()
    }

    #[test]
    fn slices() {
        assert_eq!(steps("rows[1:|-2]"), ["Takes a part of `rows`; the first item has the index 0", "Starts at the index 1", "Stops before item 2 from the end"]);
        assert_eq!(steps("a.b[::|-1]")[1..], ["Starts at the last item", "Goes to the first item", "Goes backwards: the items come in the reverse order"]);
        assert_eq!(steps("a[:n|]")[1..], ["Stops before the index `n`: that item is not taken; a negative one counts from the end"]);
        assert_eq!(steps("a[|::2]")[1..], ["Goes to the end", "Takes only every item number 2, beginning with the first"]);
        assert_eq!(steps("a[|:]"), ["Takes all of `a`: a list gives a new list with the same items"]);
        assert!(steps("a[1|:3] = b")[0].starts_with("Replaces a part of `a`"));
        assert!(steps("del a[1|:3]")[0].starts_with("Deletes"));
        for nothing in ["a[|1]", "a[1:|2, 3]", "a[::|0]", "a[1:|2] += b"] {
            assert_eq!(at(nothing), None, "{nothing}");
        }
    }

    #[test]
    fn comprehensions() {
        let c = "[x * 2 |for row in rows if row for x in row if x > 1]";
        assert_eq!(
            steps(c),
            ["Takes `row` from `rows`, one after another", "Goes on only when `row` is true", "For each of those takes `x` from `row`, one after another", "Goes on only when `x > 1` is true", "Adds `x * 2` to a new list"]
        );
        assert_eq!(long(c), "result = []\nfor row in rows:\n    if row:\n        for x in row:\n            if x > 1:\n                result.append(x * 2)");
        assert_eq!(long("{k: len(v) |for k, v in d.items()}"), "result = {}\nfor k, v in d.items():\n    result[k] = len(v)");
        let g = at("sum(x.y |for x in xs)").unwrap();
        assert!(g.same_as.is_none() && g.steps[1].contains("only once"));
        assert!(long("[a |async for a in b]").contains("async for a in b:"));
        // The inner one, where the caret is.
        assert_eq!(steps("[[y for y in |x] for x in z]").last().unwrap(), "Adds `y` to a new list");
        assert_eq!(at("[x |for x in a\n  # why\n  if x]").unwrap().steps.len(), 3);
    }

    #[test]
    fn decorators() {
        let t = "@app.get('/')\n@|cached\ndef view(a):\n    return a\n";
        assert_eq!(
            steps(t),
            [
                "Calls `app.get('/')`: what it returns is the decorator",
                "Makes the function `view`; its body does not run yet",
                "Passes it to `cached`; what comes back is `view` from now on",
                "Passes that to `app.get('/')`, and again what comes back is `view`",
            ]
        );
        assert_eq!(long(t), "def view(...):\n    ...\n\nview = app.get('/')(cached(view))");
        assert_eq!(at("@cached\ndef view(a):\n    |return a\n"), None);
        assert_eq!(at("@cached\ndef vi|ew(a):\n    return a\n"), None);
    }

    #[test]
    fn unpacking() {
        assert_eq!(steps("a, *b, c, d |= f()")[1..], ["There have to be 3 items at least, else it is a ValueError", "`a` gets item 1", "`b` gets a list of all between them, empty when there are none", "`c` gets item 2 from the end", "`d` gets the last item"]);
        assert_eq!(steps("a, b |= b, a")[0], "Works out all of `b, a` first, so names on both sides can change places");
        assert_eq!(steps("for i, (k, |v) in enumerate(d):\n    pass\n")[1..], ["There have to be exactly 2 items, else it is a ValueError", "`i` gets item 1", "Item 2 is itself unpacked into `(k, v)`"]);
        assert_eq!(at("for i, k in |d:\n    pass\n"), None);
        assert_eq!(at("a |= 1"), None);
    }

    #[test]
    fn lambdas_chains_and_walrus() {
        assert_eq!(long("sorted(a, key=lambda x, n=1: |x[n])"), "def function(x, n=1):\n    return x[n]");
        assert_eq!(steps("0 <= |f(x) < n"), ["Checks `0 <= f(x)`", "Only when that is true, checks `f(x) < n`", "The result is true when all are. `f(x)` is worked out once"]);
        assert_eq!(at("0 <= |f(x) < n").unwrap().same_as, None);
        assert_eq!(long("a is not |b not in c"), "a is not b and b not in c");
        assert_eq!(at("a |< b"), None);
        assert_eq!(long("if (n := |len(a)) > 10:\n    pass\n"), "n = len(a)\nif n > 10:\n    ...");
        // The check before it may keep it from running.
        assert_eq!(at("if a and (n := |len(a)) > 10:\n    pass\n").unwrap().same_as, None);
        assert_eq!(at("while (n := |f()):\n    pass\n").unwrap().same_as, None);
    }

    #[test]
    fn formats() {
        assert_eq!(steps("f'{total:|>10,.2f}'"), ["`total`: 2 digits after the point, a comma between the thousands, at the right of a field of 10 characters"]);
        assert_eq!(steps("f'{a!r} {b} {c=} |'"), ["`a`: as repr() writes it, a text in quotes", "`c`: the code `c` itself and = before it"]);
        assert_eq!(steps("f'{n:|08b}'"), ["`n`: in the binary system, 8 characters wide at least, filled up with zeros"]);
        assert_eq!(steps("f'{day:|%Y-%m}'"), ["`day`: in the format `%Y-%m`, which the value reads itself"]);
        assert_eq!(steps("f'{x:*^|9}'"), ["`x`: in the middle of a field of 9 characters, filled up with `*`"]);
        assert!(steps("f'{x:|{width}}'")[0].contains("`{width}`"));
        assert_eq!(at("f'{x} |'"), None);
        assert_eq!(at("'{x:>1|0}'"), None);
    }

    #[test]
    fn stars_and_generators() {
        assert_eq!(steps("def f(a, /, *ar|gs, k=1, **kw): pass").len(), 4);
        assert_eq!(steps("def f(*args: |int, **kw): pass").len(), 2);
        assert_eq!(steps("f(1, *|a, **b)"), ["The items of `a` become separate positional arguments", "The keys of `b` become the names of arguments, with their values", "Calls `f` with all of them"]);
        assert_eq!(steps("{**a, |'x': 1}").last().unwrap(), "When a key repeats, the last value wins");
        assert_eq!(long("def g():\n    yield |from a.b()\n"), "for item in a.b():\n    yield item");
        assert_eq!(at("def g():\n    x = yield |from a\n").unwrap().same_as, None);
        assert_eq!(at("def g():\n    yield |a\n"), None);
        assert_eq!(at("f(|a, b)"), None);
    }

    #[test]
    fn unusual_places() {
        for t in ["|", "x|", "|\n\n", "# [a for| a in b]\n", "[a for |a in", "'''|", "x = [ї[1:|2] for ї in 'є']\n"] {
            let _ = at(t);
        }
        assert_eq!(steps("ціни[1|:]")[0], "Takes a part of `ціни`; the first item has the index 0");
        // Braces in the code are not the words' own.
        assert_eq!(steps("[{'items': x} |for x in {x}]")[0], "Takes `x` from `{x}`, one after another");
        assert_eq!(at("x = [a for |a in b"), None);
        // Long code is cut at a character.
        assert!(steps(&format!("[a |for a in {}]", "ї".repeat(200)))[0].contains('…'));
        let deep = format!("{}a[1:|2]{}", "(".repeat(3000), ")".repeat(3000));
        assert!(at(&deep).is_some());
        assert!(at("[x |for x in y]").unwrap().markdown().contains("1. Takes `x`"));
    }
}
