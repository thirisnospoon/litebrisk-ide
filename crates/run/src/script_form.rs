//! The form for a script's command line ([`syntax::cli_args`]): what was typed into its
//! fields as a Parameters text, what is wrong with it, and a Parameters text back in fields.

use crate::split_args;
use syntax::cli_args::{Arg, Command, Kind, Many, Program};

/// A flag field: given, or given as its opposite (`--no-color`). Empty leaves it out.
pub const ON: &str = "on";
pub const OFF: &str = "off";

/// The fields of a form, one text for each argument. Several values are written as in
/// Parameters: separated by spaces, with quotes around those that have some.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values {
    pub command: usize,
    pub common: Vec<String>,
    /// Of the chosen command.
    pub args: Vec<String>,
    /// What the form has no field for; it goes to the end as it is.
    pub extra: String,
}

impl Values {
    pub fn empty(p: &Program, command: usize) -> Values {
        let n = p.commands.get(command).map_or(0, |c| c.args.len());
        Values { command, common: vec![String::new(); p.common.len()], args: vec![String::new(); n], extra: String::new() }
    }
}

/// What is wrong with a field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    Missing,
    NotInteger,
    NotNumber,
    NotAChoice,
    /// Exactly this many values.
    Count(usize),
}

/// `s` as one argument of [`split_args`].
pub fn quoted(s: &str) -> String {
    let escaped = s.replace('"', "\\\"");
    if s.is_empty() {
        "\"\"".into()
    } else if !s.contains(char::is_whitespace) {
        escaped
    } else if s.ends_with('\\') {
        // `"C:\my files\"` would end in an escaped quote: only the spaces are quoted.
        let mut out = String::new();
        for c in escaped.chars() {
            if c.is_whitespace() {
                out.extend(['"', c, '"']);
            } else {
                out.push(c);
            }
        }
        out
    } else {
        format!("\"{escaped}\"")
    }
}

/// The values of a field.
fn values(a: &Arg, text: &str) -> Vec<String> {
    match a.many {
        Many::One if text.trim().is_empty() => Vec::new(),
        // One value may have spaces in it as it is.
        Many::One => vec![if matches!(a.kind, Kind::Text) { text.to_string() } else { text.trim().trim_matches('"').to_string() }],
        _ => split_args(text),
    }
}

/// How often a [`Kind::Count`] flag is written.
fn count(text: &str) -> usize {
    text.trim().parse().unwrap_or(0).min(20)
}

pub fn problem(a: &Arg, text: &str) -> Option<Problem> {
    if matches!(a.kind, Kind::Flag { .. } | Kind::Count) {
        return (a.required && text.trim().is_empty()).then_some(Problem::Missing);
    }
    let v = values(a, text);
    if v.is_empty() {
        return a.required.then_some(Problem::Missing);
    }
    if let Many::Exactly(n) = a.many {
        if v.len() != n {
            return Some(Problem::Count(n));
        }
    }
    match &a.kind {
        // As Python reads them: `1_000`, ` 5 `.
        Kind::Integer if v.iter().any(|v| v.trim().replace('_', "").parse::<i128>().is_err()) => Some(Problem::NotInteger),
        Kind::Float if v.iter().any(|v| v.trim().replace('_', "").parse::<f64>().is_err()) => Some(Problem::NotNumber),
        Kind::Choice(c) if !c.is_empty() && v.iter().any(|v| !c.iter().any(|c| c.eq_ignore_ascii_case(v))) => Some(Problem::NotAChoice),
        _ => None,
    }
}

/// The arguments with values as the words of a command line.
fn words(args: &[Arg], texts: &[String]) -> Vec<String> {
    let (mut options, mut places) = (Vec::new(), Vec::new());
    // An option that takes any number of values would take the ones after it too.
    let mut greedy = Vec::new();
    for (a, text) in args.iter().zip(texts) {
        let Some(flag) = a.flag() else {
            places.extend(values(a, text));
            continue;
        };
        match &a.kind {
            Kind::Flag { off } => match (text.as_str(), off) {
                (ON, _) => options.push(flag.to_string()),
                (OFF, Some(off)) => options.push(off.clone()),
                _ => {}
            },
            Kind::Count => {
                let n = count(text);
                match a.flags.iter().find(|f| f.len() == 2 && f.starts_with('-')) {
                    Some(short) if n > 0 => options.push(format!("-{}", short[1..].repeat(n))),
                    _ => options.extend(std::iter::repeat_n(flag.to_string(), n)),
                }
            }
            _ => {
                let v = values(a, text);
                match a.many {
                    _ if v.is_empty() => {}
                    Many::One | Many::Repeat => {
                        for v in v {
                            // `--name -5` could be read as another option.
                            if v.starts_with('-') && flag.starts_with("--") {
                                options.push(format!("{flag}={v}"));
                            } else {
                                options.extend([flag.to_string(), v]);
                            }
                        }
                    }
                    Many::Exactly(_) => options.extend(std::iter::once(flag.to_string()).chain(v)),
                    Many::Several => greedy.extend(std::iter::once(flag.to_string()).chain(v)),
                }
            }
        }
    }
    if places.iter().any(|p| p.starts_with('-')) {
        options.extend(greedy);
        options.push("--".into());
        options.extend(places);
    } else {
        options.extend(places);
        options.extend(greedy);
    }
    options
}

/// The Parameters text of a form.
pub fn parameters(p: &Program, v: &Values) -> String {
    let mut out = words(&p.common, &v.common);
    if let Some(c) = p.commands.get(v.command) {
        out.extend(c.name.split(' ').filter(|w| !w.is_empty()).map(str::to_string));
        out.extend(words(&c.args, &v.args));
    }
    let mut parts: Vec<String> = out.iter().map(|a| quoted(a)).collect();
    parts.extend(Some(v.extra.trim().to_string()).filter(|e| !e.is_empty()));
    parts.join(" ")
}

/// A Parameters text in the fields of the form. What it has no field for goes to
/// [`Values::extra`].
pub fn read(p: &Program, text: &str) -> Values {
    let all = split_args(text);
    let named = |c: &Command, at: usize| {
        let name: Vec<&str> = c.name.split(' ').filter(|w| !w.is_empty()).collect();
        (!name.is_empty() && all[at..].len() >= name.len() && all[at..].iter().zip(&name).all(|(a, b)| a == b)).then_some(name.len())
    };
    // The command is the first word that names one and is not the value of an option before it.
    let (mut found, mut i) = (None, 0);
    while i < all.len() && found.is_none() {
        found = p.commands.iter().enumerate().filter_map(|(k, c)| Some((k, named(c, i)?))).max_by_key(|(_, n)| *n).map(|(k, n)| (k, i, i + n));
        let takes = option(&p.common, &all[i]).filter(|(_, value)| value.is_none()).map_or(0, |(k, _)| match (&p.common[k].kind, p.common[k].many) {
            (Kind::Flag { .. } | Kind::Count, _) => 0,
            (_, Many::Exactly(n)) => n,
            _ => 1,
        });
        i += 1 + takes;
    }
    let mut extra = Vec::new();
    let (command, common, args) = match found {
        Some((k, start, end)) => (k, fill(&p.common, &all[..start], &mut extra), fill(&p.commands[k].args, &all[end..], &mut extra)),
        None => {
            // The one that runs without a name.
            let k = p.commands.iter().position(|c| c.name.is_empty()).unwrap_or(0);
            let own = p.commands.get(k).map_or(&[][..], |c| &c.args);
            if p.common.is_empty() && p.commands.get(k).is_some_and(|c| c.name.is_empty()) {
                (k, Vec::new(), fill(own, &all, &mut extra))
            } else {
                (k, fill(&p.common, &all, &mut extra), vec![String::new(); own.len()])
            }
        }
    };
    Values { command, common, args, extra: extra.iter().map(|e| quoted(e)).collect::<Vec<_>>().join(" ") }
}

/// The argument a word names, with the value written into it (`--name=x`, `-nx`).
fn option<'a>(args: &[Arg], word: &'a str) -> Option<(usize, Option<&'a str>)> {
    let has = |a: &Arg, name: &str| a.flags.iter().any(|f| f == name);
    if let Some(i) = args.iter().position(|a| has(a, word) || matches!(&a.kind, Kind::Flag { off: Some(o) } if o == word)) {
        return Some((i, None));
    }
    if let Some((name, value)) = word.split_once('=').filter(|_| word.starts_with("--")) {
        return args.iter().position(|a| has(a, name)).map(|i| (i, Some(value)));
    }
    let short = word.get(..2).filter(|s| s.starts_with('-') && *s != "--")?;
    let i = args.iter().position(|a| has(a, short))?;
    let rest = &word[2..];
    match args[i].kind {
        // `-vvv`; other flags written together are left as they are.
        Kind::Count if rest.chars().all(|c| short.ends_with(c)) => Some((i, Some(rest))),
        Kind::Count | Kind::Flag { .. } => None,
        _ => Some((i, Some(rest.strip_prefix('=').unwrap_or(rest)))),
    }
}

/// Words into the fields of `args`.
fn fill(args: &[Arg], all: &[String], extra: &mut Vec<String>) -> Vec<String> {
    let mut out = vec![String::new(); args.len()];
    let mut places: Vec<String> = Vec::new();
    let dash = |w: &String| w.starts_with('-') && w.len() > 1 && w.parse::<f64>().is_err();
    let put = |out: &mut Vec<String>, i: usize, values: Vec<String>| {
        if args[i].many == Many::One {
            out[i] = values.into_iter().next().unwrap_or_default();
            return;
        }
        for v in values {
            if !out[i].is_empty() {
                out[i].push(' ');
            }
            out[i].push_str(&quoted(&v));
        }
    };
    let mut i = 0;
    while i < all.len() {
        let w = &all[i];
        i += 1;
        if w == "--" {
            places.extend(all[i..].iter().cloned());
            break;
        }
        if !dash(w) {
            places.push(w.clone());
            continue;
        }
        let Some((k, value)) = option(args, w) else {
            extra.push(w.clone());
            // The words after it are its values when the script takes none by their place.
            while i < all.len() && !dash(&all[i]) && args.iter().all(|a| a.flag().is_some()) {
                extra.push(all[i].clone());
                i += 1;
            }
            continue;
        };
        match (&args[k].kind, args[k].many) {
            (Kind::Flag { off }, _) => out[k] = if off.as_deref() == Some(w.as_str()) { OFF } else { ON }.into(),
            (Kind::Count, _) => out[k] = (count(&out[k]) + 1 + value.map_or(0, str::len)).to_string(),
            (_, many) => {
                let mut v: Vec<String> = value.map(str::to_string).into_iter().collect();
                let most = match many {
                    Many::Exactly(n) => n,
                    Many::Several => usize::MAX,
                    _ => 1,
                };
                while v.len() < most && i < all.len() && !dash(&all[i]) {
                    v.push(all[i].clone());
                    i += 1;
                }
                put(&mut out, k, v);
            }
        }
    }
    // Values by their place: one that takes any number leaves enough for those after it.
    let at: Vec<usize> = (0..args.len()).filter(|i| args[*i].flag().is_none()).collect();
    let needs = |k: usize| match args[k].many {
        Many::Exactly(n) => n,
        Many::Several => 0,
        _ => 1,
    };
    let mut rest = places.into_iter();
    for (n, &k) in at.iter().enumerate() {
        let after: usize = at[n + 1..].iter().map(|k| needs(*k)).sum();
        let take = if args[k].many == Many::Several { rest.len().saturating_sub(after) } else { needs(k) };
        let v: Vec<String> = rest.by_ref().take(take).collect();
        put(&mut out, k, v);
    }
    extra.extend(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use syntax::cli_args::program;

    fn sample() -> Program {
        let src = r#"
import argparse
p = argparse.ArgumentParser()
p.add_argument('source')
p.add_argument('more', nargs='*')
p.add_argument('-o', '--out')
p.add_argument('--n', type=int)
p.add_argument('-v', '--verbose', action='count')
p.add_argument('--fast', action=argparse.BooleanOptionalAction)
p.add_argument('--tag', action='append')
p.add_argument('--files', nargs='+')
p.add_argument('--size', nargs=2, type=int)
p.add_argument('--mode', choices=['a', 'b'], required=True)
"#;
        program(src).unwrap()
    }

    fn filled(p: &Program, set: &[(&str, &str)]) -> Values {
        let mut v = Values::empty(p, 0);
        for (label, text) in set {
            let i = p.commands[0].args.iter().position(|a| a.label() == *label).unwrap();
            v.args[i] = text.to_string();
        }
        v
    }

    #[test]
    fn quoting_survives_the_split() {
        for s in ["a", "", "a b", r#"say "hi""#, r"C:\my files\", r"C:\x\", r#"a\"b"#, "é ю", " lead"] {
            assert_eq!(split_args(&quoted(s)), [s], "{s:?} as {}", quoted(s));
        }
    }

    #[test]
    fn a_filled_form_is_a_command_line_and_back() {
        let p = sample();
        let set = [("source", "my pic.png"), ("--out", "-x"), ("--n", "-5"), ("--verbose", "2"), ("--fast", OFF), ("--tag", r#"a "b c""#), ("--size", "1 2"), ("--mode", "a")];
        let v = filled(&p, &set);
        let line = parameters(&p, &v);
        assert_eq!(line, r#"--out=-x --n=-5 -vv --no-fast --tag a --tag "b c" --size 1 2 --mode a "my pic.png""#);
        assert_eq!(read(&p, &line), v);
        // Any number of values after an option: nothing may follow them.
        let v = filled(&p, &[("source", "x"), ("more", "y z"), ("--files", "1 2"), ("--mode", "b")]);
        assert_eq!(parameters(&p, &v), "--mode b x y z --files 1 2");
        assert_eq!(read(&p, "--mode b x y z --files 1 2"), v);
        let v = filled(&p, &[("source", "-dash"), ("--mode", "b")]);
        assert_eq!(parameters(&p, &v), "--mode b -- -dash");
        assert_eq!(read(&p, "--mode b -- -dash"), v);
        assert_eq!(parameters(&p, &Values::empty(&p, 0)), "");
    }

    #[test]
    fn unknown_words_are_kept() {
        let p = sample();
        let v = read(&p, "x -oout --new=1 --mode a");
        assert_eq!((v.extra.as_str(), v.args[2].as_str()), ("--new=1", "out"));
        assert_eq!(parameters(&p, &v), "--out out --mode a x --new=1");
    }

    #[test]
    fn what_is_wrong_with_a_field() {
        let p = sample();
        let of = |label: &str, text: &str| problem(p.commands[0].args.iter().find(|a| a.label() == label).unwrap(), text);
        assert_eq!(of("source", " "), Some(Problem::Missing));
        assert_eq!(of("more", ""), None);
        assert_eq!((of("--n", "1x"), of("--n", "12"), of("--n", "")), (Some(Problem::NotInteger), None, None));
        assert_eq!((of("--size", "1"), of("--size", "1 2")), (Some(Problem::Count(2)), None));
        assert_eq!((of("--mode", "c"), of("--mode", "")), (Some(Problem::NotAChoice), Some(Problem::Missing)));
    }

    #[test]
    fn commands_with_common_options() {
        let src = r#"
import click
@click.group()
@click.option('--config')
def cli(config): ...
@cli.group()
def db(): ...
@db.command()
@click.argument('name')
@click.option('--force', is_flag=True)
def init(name, force): ...
@cli.command()
def up(): ...
cli()
"#;
        let p = program(src).unwrap();
        // The value of an option is not the command.
        let v = read(&p, "--config up db init --force shop");
        assert_eq!((p.commands[v.command].name.as_str(), v.common.as_slice()), ("db init", &["up".to_string()][..]));
        assert_eq!(v.args, ["shop", ON]);
        assert_eq!(parameters(&p, &v), "--config up db init --force shop");
        assert_eq!(read(&p, "").command, 0);
    }
}
