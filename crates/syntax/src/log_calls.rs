//! From a line of a log or a console to the code that wrote it: the messages of the logging and
//! print calls of a Python file, with a gap for each value, and whether a line fits one.

use crate::embedded_sql::escape;
use crate::intentions::src;
use tree_sitter::{Node, Tree};

/// A call that writes a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogCall {
    /// 0-based.
    pub line: usize,
    /// `error` of `log.error`, `print`.
    pub how: String,
    /// One for each line of the message.
    messages: Vec<Vec<Part>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Value,
}

/// Letters and digits a message must have for its place in a line to say anything.
const MIN_LETTERS: usize = 4;
const LEVELS: [&str; 11] = ["debug", "info", "warning", "warn", "error", "critical", "exception", "fatal", "success", "trace", "log"];

/// The calls of the file with a message that can be recognized.
pub fn find(tree: &Tree, text: &str) -> Vec<LogCall> {
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        out.extend((n.kind() == "call").then(|| read(n, text)).flatten());
        let mut w = n.walk();
        stack.extend(n.named_children(&mut w));
    }
    out.sort_by_key(|c| c.line);
    out
}

fn read(call: Node, text: &str) -> Option<LogCall> {
    let function = call.child_by_field_name("function")?;
    let list = call.child_by_field_name("arguments").filter(|a| a.kind() == "argument_list")?;
    let mut w = list.walk();
    let args: Vec<Node> = list.named_children(&mut w).filter(|a| !matches!(a.kind(), "keyword_argument" | "comment" | "dictionary_splat")).collect();
    let mut parts = Vec::new();
    let how = match function.kind() {
        "identifier" if src(function, text) == "print" => {
            for (i, a) in args.iter().enumerate() {
                if i > 0 {
                    parts.push(Part::Text(" ".into()));
                }
                message(*a, text, Format::None, &mut parts);
            }
            "print"
        }
        "attribute" => {
            let method = src(function.child_by_field_name("attribute")?, text);
            let object = src(function.child_by_field_name("object")?, text);
            // `self.logger`, `logging.getLogger(__name__)`, `LOG`.
            let object = object.split('(').next().unwrap_or(object).rsplit('.').next().unwrap_or(object).to_lowercase();
            let first = match method {
                "write" if object == "stdout" || object == "stderr" => 0,
                "warn" if object == "warnings" => 0,
                "log" if is_logger(&object) => 1,
                m if LEVELS.contains(&m) && is_logger(&object) => 0,
                _ => return None,
            };
            let m = args.get(first)?;
            let format = match args.len() > first + 1 {
                false => Format::None,
                // loguru's way; the standard library takes `%s`.
                true if src(*m, text).contains('{') && !src(*m, text).contains('%') => Format::Braces,
                true => Format::Percent,
            };
            message(*m, text, format, &mut parts);
            method
        }
        _ => return None,
    };
    let mut messages: Vec<Vec<Part>> = vec![Vec::new()];
    for p in parts {
        let Part::Text(t) = p else {
            messages.last_mut()?.push(p);
            continue;
        };
        for (i, line) in t.split('\n').enumerate() {
            if i > 0 {
                messages.push(Vec::new());
            }
            let m = messages.last_mut()?;
            match m.last_mut() {
                _ if line.is_empty() => {}
                Some(Part::Text(before)) => before.push_str(line),
                _ => m.push(Part::Text(line.into())),
            }
        }
    }
    messages.retain(|m| letters(m) >= MIN_LETTERS);
    (!messages.is_empty()).then(|| LogCall { line: call.start_position().row, how: how.into(), messages })
}

/// `log`, `logger`, `access_log`; not `dialog` or `catalog`.
fn is_logger(name: &str) -> bool {
    name.starts_with("log") || name.contains("logg") || name.ends_with("_log")
}

fn letters(m: &[Part]) -> usize {
    m.iter().map(|p| if let Part::Text(t) = p { t.chars().filter(|c| c.is_alphanumeric()).count() } else { 0 }).sum()
}

/// What stands for a value in the text of a string.
#[derive(Clone, Copy, PartialEq)]
enum Format {
    None,
    Percent,
    Braces,
}

fn message(n: Node, text: &str, format: Format, out: &mut Vec<Part>) {
    match n.kind() {
        "string" => string(n, text, format, out),
        "concatenated_string" | "parenthesized_expression" => {
            let mut w = n.walk();
            n.named_children(&mut w).filter(|c| c.kind() != "comment").for_each(|c| message(c, text, format, out));
        }
        "binary_operator" => {
            // A long chain of `+` is nested to the left.
            let mut right = Vec::new();
            let mut left = n;
            while left.kind() == "binary_operator" && left.child_by_field_name("operator").is_some_and(|o| src(o, text) == "+") {
                let (Some(l), Some(r)) = (left.child_by_field_name("left"), left.child_by_field_name("right")) else { return out.push(Part::Value) };
                right.push(r);
                left = l;
            }
            if left.kind() == "binary_operator" {
                let percent = left.child_by_field_name("operator").is_some_and(|o| src(o, text) == "%");
                match left.child_by_field_name("left").filter(|l| percent && matches!(l.kind(), "string" | "concatenated_string" | "parenthesized_expression")) {
                    Some(l) => message(l, text, Format::Percent, out),
                    None => out.push(Part::Value),
                }
            } else {
                message(left, text, format, out);
            }
            right.into_iter().rev().for_each(|r| message(r, text, format, out));
        }
        "call" => {
            let f = n.child_by_field_name("function").filter(|f| f.child_by_field_name("attribute").is_some_and(|a| src(a, text) == "format"));
            match f.and_then(|f| f.child_by_field_name("object")).filter(|o| matches!(o.kind(), "string" | "concatenated_string" | "parenthesized_expression")) {
                Some(o) => message(o, text, Format::Braces, out),
                None => out.push(Part::Value),
            }
        }
        _ => out.push(Part::Value),
    }
}

fn string(n: Node, text: &str, format: Format, out: &mut Vec<Part>) {
    let mut w = n.walk();
    let children: Vec<Node> = n.children(&mut w).collect();
    let (Some(start), Some(end)) = (children.first().filter(|c| c.kind() == "string_start"), children.last().filter(|c| c.kind() == "string_end")) else {
        return out.push(Part::Value);
    };
    let prefix = src(*start, text).to_ascii_lowercase();
    let f = prefix.contains('f');
    let (raw, braces) = (prefix.contains('r'), f || format == Format::Braces);
    let mut at = start.end_byte();
    for i in children.iter().filter(|c| c.kind() == "interpolation") {
        literal(text.get(at..i.start_byte()).unwrap_or_default(), raw, braces, f, format, out);
        out.push(Part::Value);
        at = i.end_byte();
    }
    literal(text.get(at..end.start_byte()).unwrap_or_default(), raw, braces, f, format, out);
}

/// The text of a string between two values of an f-string.
fn literal(s: &str, raw: bool, braces: bool, f: bool, format: Format, out: &mut Vec<Part>) {
    let mut now = String::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let field = match c {
            '\\' if !raw => {
                let (len, c) = escape(rest);
                if len > 0 {
                    now.extend(c);
                    rest = &rest[len..];
                    continue;
                }
                None
            }
            '{' | '}' if braces && rest[1..].starts_with(c) => {
                now.push(c);
                rest = &rest[2..];
                continue;
            }
            '{' if format == Format::Braces && !f => rest.find('}').map(|i| i + 1),
            '%' if format == Format::Percent && rest[1..].starts_with('%') => {
                now.push('%');
                rest = &rest[2..];
                continue;
            }
            '%' if format == Format::Percent => percent(rest),
            _ => None,
        };
        match field {
            Some(len) => {
                out.push(Part::Text(std::mem::take(&mut now)));
                out.push(Part::Value);
                rest = &rest[len..];
            }
            None => {
                now.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out.push(Part::Text(now));
}

/// The length of `%s`, `%-10.2f` or `%(name)s` at the start of `s`.
fn percent(s: &str) -> Option<usize> {
    let after = match s[1..].starts_with('(') {
        true => s.find(')')? + 1,
        false => 1,
    };
    let flags = s[after..].find(|c: char| !matches!(c, '-' | '+' | ' ' | '#' | '.' | '*' | '0'..='9'))?;
    let end = after + flags;
    s[end..].starts_with(|c: char| c.is_ascii_alphabetic()).then_some(end + 1)
}

/// The words of a line that a message in the code can have: a file without any of them needs no
/// reading. Values can stand anywhere, so one is enough.
pub fn words(line: &str) -> Vec<&str> {
    line.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() >= MIN_LETTERS && !w.chars().all(|c| c.is_ascii_digit())).collect()
}

/// How well `line` fits the call: more is better, `None` not at all. `names`: what a logger
/// calls the file of the call (`shop.cart`, `cart.py`).
pub fn fits(call: &LogCall, line: &str, names: &[&str]) -> Option<usize> {
    let line = line.trim_end();
    let best = call.messages.iter().filter_map(|m| fits_one(m, line, call.how == "print")).max()?;
    let level = match call.how.as_str() {
        "exception" => "error",
        "warn" => "warning",
        "fatal" => "critical",
        h => h,
    };
    // The level's name in capitals is one of a log line, not a word of the message.
    let level = line.split(|c: char| !c.is_alphanumeric()).any(|w| w == level.to_uppercase() || level == "warning" && w == "WARN");
    let named = names.iter().any(|n| !n.is_empty() && line.contains(n));
    let place = names.iter().any(|n| n.ends_with(".py") && line.contains(&format!("{n}:{}", call.line + 1)));
    Some(best * 4 + usize::from(level) * 6 + usize::from(named) * 6 + usize::from(place) * 40)
}

fn fits_one(m: &[Part], line: &str, whole: bool) -> Option<usize> {
    let mut at = 0;
    let mut first = None;
    for (i, p) in m.iter().enumerate() {
        let Part::Text(t) = p else { continue };
        let last = i + 1 == m.len();
        let t = if last { t.trim_end() } else { t.as_str() };
        // The last text ends the line when it can: an earlier one like it is in a value.
        let from = match last && line.ends_with(t) && line.len() - t.len() >= at {
            true => line.len() - t.len(),
            false => at + line.get(at..)?.find(t)?,
        };
        first.get_or_insert(from);
        at = from + t.len();
    }
    let ends = matches!(m.last(), Some(Part::Value)) || at == line.len();
    let starts = matches!(m.first(), Some(Part::Value)) || first == Some(0);
    // What `print` writes is all of the line.
    if whole && !(starts && ends) {
        return None;
    }
    Some(letters(m) + usize::from(ends) * 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_full, Lang};

    const CODE: &str = r#"
import logging, sys, warnings
log = logging.getLogger(__name__)

def f(self, order, name):
    log.info("order %s paid %-8.2f, %d%% off", order.id, 1.5, 20)
    log.error(f"cannot {name!r} the {order.id:>5}: {{x}}")
    self.logger.warning("Замовлення {} of {who}".format(order, who=name))
    print("total", order.total, "for", name, flush=True)
    logging.getLogger("x").debug("connected to " + name + " at port " + str(1))
    log.log(logging.INFO, "started\tin %(where)s" % {"where": 1})
    log.exception("first line\n"
                  "second line of %s", name)
    logger.info("Loaded {} rows", 5)
    print(order)
    self.dialog.info("not checked by a name")
    math.log(5, "looks like one")
    sys.stderr.write("bad: 100% wrong\n")
    warnings.warn("old name " r"\d of it")
    log.info(message)
    log.info("ok")
"#;

    fn best(line: &str) -> Vec<usize> {
        let tree = parse_full(Lang::Python, CODE, None).unwrap();
        let mut found: Vec<(usize, usize)> = find(&tree, CODE).iter().filter_map(|c| Some((fits(c, line, &["shop.cart", "cart.py"])?, c.line + 1))).collect();
        found.sort_by_key(|f| std::cmp::Reverse(f.0));
        found.into_iter().map(|f| f.1).collect()
    }

    #[test]
    fn lines_lead_to_their_calls() {
        for (line, at) in [
            ("2024-01-02 10:00:00,123 INFO shop.cart: order 17 paid 1.50    , 20% off", 6),
            ("ERROR:shop.cart:cannot 'send ї' the    17: {x}", 7),
            ("[WARN] Замовлення <Order 5> of Олена", 8),
            ("total 12.5 for Ann", 9),
            ("DEBUG connected to db at port 1", 10),
            ("INFO started\tin 1", 11),
            ("ERROR first line", 12),
            ("second line of Ann", 12),
            ("INFO     | Loaded 5 rows", 14),
            ("bad: 100% wrong", 18),
            (r"cart.py:9: UserWarning: old name \d of it", 19),
            (r#"{"level": "info", "message": "order 17 paid 1.50, 20% off"}"#, 6),
        ] {
            assert_eq!(best(line).first(), Some(&at), "{line}: {:?}", best(line));
        }
        // `print` writes whole lines; a value alone and two letters say nothing.
        for line in ["the total 12.5 for Ann", "ok", "", "2024 INFO something else", "17", "INFO not checked by a name"] {
            assert_eq!(best(line), [0; 0], "{line}");
        }
    }

    #[test]
    fn the_better_of_several_comes_first() {
        let code = "log.info('done with %s', x)\nlog.error('done with %s', x)\nlog.info('done with %s in %d ms', x, t)\nprint(f'done with {x}')\n";
        let tree = parse_full(Lang::Python, code, None).unwrap();
        let calls = find(&tree, code);
        let score = |line: &str| calls.iter().map(|c| fits(c, line, &["a.py"])).collect::<Vec<_>>();
        let s = score("ERROR done with it");
        assert!(s[1] > s[0] && s[0].is_some() && s[2].is_none() && s[3].is_none(), "{s:?}");
        let s = score("INFO done with it in 5 ms");
        assert!(s[2] > s[0] && s[2] > s[1], "{s:?}");
        let s = score("a.py:2 done with it");
        assert!(s[1] > s[0], "{s:?}");
    }

    #[test]
    fn words_of_a_line() {
        assert_eq!(words("2024-01-02 INFO замовлення 17 is paid"), ["INFO", "замовлення", "paid"]);
        assert!(words("a b 12345").is_empty());
    }

    #[test]
    fn broken_code_and_long_chains() {
        let long = format!("log.info({})\nlog.info('unfinished %s\nlog.info(f'{{', '%', 1)\nprint('%', '{{')", vec!["'abc'"; 5000].join(" + "));
        let tree = parse_full(Lang::Python, &long, None).unwrap();
        let calls = find(&tree, &long);
        assert!(calls.iter().any(|c| fits(c, &"abc".repeat(5000), &[]).is_some()));
    }
}
