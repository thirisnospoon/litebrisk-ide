//! The shell commands in the fenced code blocks of a Markdown file. What only looks like a
//! command is left out: the output of programs, comments, prompts, unfinished constructs.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

/// A shell a command is written for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Posix,
    PowerShell,
    Cmd,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellBlock {
    /// The line of the opening fence (0-based).
    pub line: usize,
    /// At least one.
    pub commands: Vec<ShellCommand>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellCommand {
    /// Its first line in the file (0-based).
    pub line: usize,
    /// Without the prompt, a comment after it and line continuations. A loop or a here-document
    /// has several lines.
    pub text: String,
    /// The shell it needs; `None` when any would do.
    pub needs: Option<Dialect>,
    /// It has a part to fill in (`<name>`, `...`): not to be run as it is.
    pub template: bool,
}

impl ShellBlock {
    /// Whether its commands can run one after another, stopping at the first that fails.
    pub fn runs_whole(&self) -> bool {
        self.commands.len() > 1 && self.commands.iter().all(|c| !c.template && !c.text.contains('\n'))
    }

    /// The shell all of it needs.
    pub fn needs(&self) -> Option<Dialect> {
        self.commands.iter().find_map(|c| c.needs)
    }
}

/// The commands as one line for a shell of `dialect` that stops at the first failure.
pub fn chain(commands: &[ShellCommand], dialect: Dialect) -> String {
    let texts: Vec<&str> = commands.iter().map(|c| c.text.as_str()).collect();
    match dialect {
        Dialect::Posix | Dialect::Cmd => texts.join(" && "),
        // Windows PowerShell has no `&&`.
        Dialect::PowerShell => format!("{}{}", texts.join("; if ($?) { "), " }".repeat(texts.len().saturating_sub(1))),
    }
}

/// Programs that make an unlabelled block one of commands when every line starts with one.
const TOOLS: &[&str] = &[
    "pip", "pip3", "python", "python3", "py", "uv", "uvx", "poetry", "pdm", "hatch", "pipenv", "pipx", "conda", "mamba", "pytest", "tox", "nox", "pre-commit", "docker", "docker-compose",
    "npm", "npx", "yarn", "pnpm", "node", "git", "cargo", "django-admin", "flask", "uvicorn", "gunicorn", "streamlit", "celery", "alembic", "ruff", "mypy", "brew", "apt", "apt-get", "sudo",
    "cd", "source", "curl", "wget", "export",
];

/// Programs of Unix that Windows has not, or that are something else in PowerShell.
const UNIX: &[&str] = &[
    "export", "source", ".", "sudo", "apt", "apt-get", "brew", "chmod", "chown", "grep", "sed", "awk", "touch", "which", "ln", "head", "tail", "xargs", "curl", "wget", "bash", "sh", "eval",
    "unset", "exec", "nohup", "time", "if", "for", "while", "until", "case", "function",
];
/// The same name in PowerShell takes other options.
const UNIX_WITH_OPTIONS: &[&str] = &["rm", "cp", "mv", "mkdir", "ls", "cat", "kill", "ps", "sort", "tee"];

/// What the language of a fence says.
enum Fence {
    Shell(Dialect),
    /// A session: commands after prompts, their output between them.
    Session,
    Unlabelled,
}

fn fence(lang: &str) -> Option<Fence> {
    Some(match lang.to_ascii_lowercase().as_str() {
        "bash" | "sh" | "zsh" | "shell" => Fence::Shell(Dialect::Posix),
        "console" | "shell-session" | "shellsession" | "sh-session" | "terminal" | "pwsh-session" | "ps1con" | "doscon" => Fence::Session,
        "powershell" | "ps1" | "pwsh" | "ps" => Fence::Shell(Dialect::PowerShell),
        "cmd" | "bat" | "batch" | "dos" => Fence::Shell(Dialect::Cmd),
        "" | "text" | "txt" => Fence::Unlabelled,
        _ => return None,
    })
}

/// The blocks of `text` that have commands, in order.
pub fn blocks(text: &str) -> Vec<ShellBlock> {
    if !text.contains("```") && !text.contains("~~~") {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut open: Option<(usize, Fence, String)> = None;
    // The offsets only grow, so the lines are counted along.
    let (mut line, mut at) = (0, 0);
    for (event, range) in Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_FOOTNOTES).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                line += text.as_bytes()[at..range.start].iter().filter(|b| **b == b'\n').count();
                at = range.start;
                let lang = info.split(|c: char| c.is_whitespace() || c == ',' || c == '{').next().unwrap_or("");
                open = fence(lang).map(|f| (line, f, String::new()));
            }
            Event::Text(t) => {
                if let Some((.., code)) = open.as_mut() {
                    code.push_str(&t);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                let Some((line, fence, code)) = open.take() else { continue };
                let commands = commands(&fence, &code, line + 1);
                if !commands.is_empty() {
                    out.push(ShellBlock { line, commands });
                }
            }
            _ => {}
        }
    }
    out
}

/// The command after a prompt and the shell the prompt is of.
fn after_prompt(line: &str) -> Option<(Dialect, &str)> {
    let mut line = line.trim_start();
    // The environment's name before the prompt.
    if let Some((_, rest)) = line.strip_prefix('(').and_then(|l| l.split_once(") ")) {
        line = rest.trim_start();
    }
    if let Some(rest) = line.strip_prefix("PS ") {
        let (path, command) = rest.split_once('>')?;
        return (path.is_empty() || path.contains([':', '/', '~'])).then(|| (Dialect::PowerShell, command.trim_start()));
    }
    if let Some(rest) = line.strip_prefix("PS> ") {
        return Some((Dialect::PowerShell, rest));
    }
    let bytes = line.as_bytes();
    if bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":\\" {
        return line.split_once('>').map(|(_, command)| (Dialect::Cmd, command.trim_start()));
    }
    if let Some(rest) = line.strip_prefix("$ ") {
        return Some((Dialect::Posix, rest.trim_start()));
    }
    // `ann@host:~/app$ `
    let (prompt, rest) = line.split_once("$ ").or_else(|| line.split_once("# "))?;
    let host = prompt.split_whitespace().next().is_some_and(|w| w.trim_start_matches('[').split_once('@').is_some_and(|(user, host)| !user.is_empty() && !host.is_empty()));
    (host && prompt.split_whitespace().count() <= 2).then(|| (Dialect::Posix, rest.trim_start()))
}

fn commands(fence: &Fence, code: &str, first: usize) -> Vec<ShellCommand> {
    let lines: Vec<&str> = code.lines().collect();
    let prompt = lines.iter().find_map(|l| after_prompt(l)).map(|(d, _)| d);
    let dialect = match (fence, prompt) {
        (_, Some(d)) => d,
        (Fence::Shell(d), None) => *d,
        (Fence::Session, None) => return Vec::new(),
        (Fence::Unlabelled, None) => {
            let mut told = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty() && !l.starts_with('#')).peekable();
            let known = |l: &str| l.split_whitespace().next().is_some_and(|w| TOOLS.contains(&w)) && !l.ends_with(['.', ':']);
            if told.peek().is_none() || !told.all(known) {
                return Vec::new();
            }
            Dialect::Posix
        }
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let start = i;
        i += 1;
        let text = match prompt {
            Some(_) => match after_prompt(lines[start]) {
                Some((_, text)) => text,
                None => continue,
            },
            None => lines[start],
        };
        let trimmed = text.trim();
        if trimmed.is_empty() || is_comment(trimmed, dialect) {
            continue;
        }
        let Some((text, end)) = whole_command(&lines, start, text, dialect, prompt.is_some()) else { break };
        i = end;
        let text = text.trim().replace('\t', "    ");
        if text.is_empty() || !plain(&text) {
            continue;
        }
        out.push(ShellCommand { line: first + start, needs: needs(&text, dialect), template: is_template(&text), text });
    }
    out
}

fn is_comment(line: &str, dialect: Dialect) -> bool {
    match dialect {
        Dialect::Cmd => line.starts_with("::") || line.get(..4).is_some_and(|w| w.eq_ignore_ascii_case("rem ")),
        _ => line.starts_with('#'),
    }
}

/// Characters that make a command look like another one, or that the terminal would obey.
fn plain(text: &str) -> bool {
    !text.chars().any(|c| (c.is_control() && c != '\n') || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{ad}'))
}

/// The command that starts at `lines[start]` with `first`, to the line after its last one.
/// `None` when it does not end in the block.
fn whole_command(lines: &[&str], start: usize, first: &str, dialect: Dialect, prompted: bool) -> Option<(String, usize)> {
    let mut text = String::new();
    let mut open = Open::default();
    let mut i = start;
    let mut line = first;
    loop {
        i += 1;
        let more = match dialect {
            Dialect::Posix => line.trim_end().strip_suffix('\\').filter(|l| !l.ends_with('\\')),
            Dialect::PowerShell => line.strip_suffix(" `"),
            Dialect::Cmd => line.strip_suffix('^'),
        };
        let continued = more.is_some() && open.heredoc.is_none();
        if continued {
            text.push_str(more.unwrap_or(line).trim_end());
            text.push(' ');
        } else {
            text.push_str(open.line(line, dialect));
            if open.closed() {
                return Some((text, i));
            }
            text.push('\n');
        }
        let next = lines.get(i)?;
        // The shell's own mark of a line that goes on.
        let next = if prompted { next.strip_prefix("> ").unwrap_or(next) } else { next };
        line = if continued { next.trim_start() } else { next };
    }
}

/// What a command has opened and not closed yet.
#[derive(Default)]
struct Open {
    quote: Option<char>,
    heredoc: Option<String>,
    /// `if`, `do`, `case`, `{` without their ends.
    depth: i32,
}

impl Open {
    fn closed(&self) -> bool {
        self.quote.is_none() && self.heredoc.is_none() && self.depth <= 0
    }

    /// Reads `line` and returns it without the comment at its end.
    fn line<'a>(&mut self, line: &'a str, dialect: Dialect) -> &'a str {
        if let Some(end) = &self.heredoc {
            if line.trim() == end {
                self.heredoc = None;
            }
            return line;
        }
        let mut kept = line.len();
        let mut escaped = false;
        let mut word = String::new();
        let mut heredoc = None;
        let mut previous = ' ';
        for (at, c) in line.char_indices().chain([(line.len(), ' ')]) {
            if std::mem::take(&mut escaped) {
                word.push(c);
                previous = c;
                continue;
            }
            match (self.quote, c) {
                (Some(q), _) if c == q => self.quote = None,
                (Some('"'), '\\') if dialect == Dialect::Posix => escaped = true,
                (Some(_), _) => {}
                (None, '\\') if dialect == Dialect::Posix => escaped = true,
                (None, '"') => self.quote = Some('"'),
                // An apostrophe is a letter to cmd.
                (None, '\'') if dialect != Dialect::Cmd => self.quote = Some('\''),
                (None, '#') if dialect != Dialect::Cmd && previous.is_whitespace() => {
                    kept = at;
                    break;
                }
                (None, '<') if dialect == Dialect::Posix && previous == '<' && !line[at + 1..].starts_with('<') && !line[..at - 1].ends_with('<') => {
                    let mark = line[at + 1..].trim_start_matches('-').trim_start();
                    let end = mark.find(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '>' | '&')).unwrap_or(mark.len());
                    heredoc = Some(mark[..end].trim_matches(['"', '\'', '\\']).to_string()).filter(|m| !m.is_empty());
                }
                _ => {}
            }
            if self.quote.is_none() && (c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')')) {
                self.word(&word, dialect);
                word.clear();
            } else {
                word.push(c);
            }
            previous = c;
        }
        // The end added above is not part of an open quote's text.
        self.word(&word, dialect);
        self.heredoc = heredoc;
        line[..kept].trim_end()
    }

    fn word(&mut self, word: &str, dialect: Dialect) {
        self.depth += match (dialect, word) {
            (Dialect::Posix, "if" | "do" | "case" | "{") => 1,
            (Dialect::Posix, "fi" | "done" | "esac" | "}") => -1,
            (Dialect::PowerShell, w) => w.matches('{').count() as i32 - w.matches('}').count() as i32,
            _ => 0,
        };
    }
}

/// The shell `text` of a block in `dialect` needs, `None` when it is only a program and its
/// arguments, which every shell runs the same.
fn needs(text: &str, dialect: Dialect) -> Option<Dialect> {
    let specific = match dialect {
        Dialect::Posix => {
            let marks = ["&&", "||", "$", "`", "\\", "<", "~/", "/dev/", "/bin/", "\n", ".sh", "2>", " &", "*"];
            marks.iter().any(|m| text.contains(m)) || text.split(['|', ';']).any(unix_command)
        }
        // Not said to be for one shell where a sign of another cannot be told from an argument.
        Dialect::PowerShell => {
            let first = text.split_whitespace().next().unwrap_or("");
            let cmdlet = first.split_once('-').is_some_and(|(verb, noun)| verb.starts_with(char::is_uppercase) && noun.starts_with(char::is_uppercase));
            cmdlet || matches!(first, "iex" | "irm" | "iwr") || text.contains(['$', '`', '\\', '{', '|', ';', '&', '<', '>', '\n'])
        }
        Dialect::Cmd => {
            let first = text.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
            matches!(first.as_str(), "set" | "call" | "copy" | "del" | "rd" | "rmdir" | "md" | "xcopy" | "type" | "start" | "for" | "if" | "dir")
                || text.contains(['%', '\\', '^', '|', '&', '<', '>', '\''])
        }
    };
    specific.then_some(dialect)
}

fn unix_command(part: &str) -> bool {
    let mut words = part.split_whitespace();
    let Some(first) = words.next() else { return false };
    // `NAME=value program`
    let assigns = first.split_once('=').is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    assigns || UNIX.contains(&first) || (UNIX_WITH_OPTIONS.contains(&first) && words.any(|w| w.starts_with('-')))
}

fn is_template(text: &str) -> bool {
    // `<name>`, not the redirections of `cmd <in >out`.
    let to_fill = text.match_indices('<').any(|(at, _)| {
        let rest = &text[at + 1..];
        rest.split_once('>').is_some_and(|(name, _)| {
            name.starts_with(char::is_alphanumeric) && name.ends_with(char::is_alphanumeric) && !name.contains(['<', '\n', '|', '&', ';', '"', '\''])
        })
    });
    let optional = |w: &str| w.len() > 2 && w.starts_with('[') && w.ends_with(']') && !w.starts_with("[[");
    to_fill || text.split_whitespace().any(|w| matches!(w, "..." | "…" | "[...]") || (optional(w) && !text.contains("[[")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(md: &str) -> Vec<(usize, String)> {
        blocks(md).into_iter().flat_map(|b| b.commands).map(|c| (c.line, c.text)).collect()
    }

    fn one(lang: &str, code: &str) -> Vec<(usize, String)> {
        texts(&format!("```{lang}\n{code}\n```\n"))
    }

    fn list(v: &[(usize, &str)]) -> Vec<(usize, String)> {
        v.iter().map(|(l, t)| (*l, t.to_string())).collect()
    }

    #[test]
    fn commands_line_by_line() {
        let md = "# Приклад 🚀\r\n\r\n```bash\r\n# set up\r\npip install -r requirements.txt  # once\r\n\r\npytest -k \"a # b\"\r\n```\r\n\r\n- item\r\n\r\n  ~~~sh title=x\r\n  npm run dev\r\n  ~~~\r\n\r\n> ```sh\r\n> ls\r\n> ```\r\n";
        assert_eq!(texts(md), list(&[(4, "pip install -r requirements.txt"), (6, "pytest -k \"a # b\""), (12, "npm run dev"), (16, "ls")]));
        assert_eq!(blocks(md).iter().map(|b| b.line).collect::<Vec<_>>(), [2, 11, 15]);
    }

    #[test]
    fn only_prompted_lines_of_a_session() {
        let code = "$ pip list\nPackage Version\n(venv) $ echo a \\\n> b\na b\nann@pc:~/app$ ls\nroot@pc:/# whoami\n";
        assert_eq!(one("console", code), list(&[(1, "pip list"), (3, "echo a b"), (6, "ls"), (7, "whoami")]));
        assert_eq!(one("", code).len(), 4);
        assert_eq!(one("console", "pip list\nPackage"), []);
        let windows = blocks("```\nPS C:\\app> $env:A = 1\nx\nPS> dir\n```\n```\nC:\\app>set A=1\n```");
        assert_eq!(windows[0].commands.iter().map(|c| (c.text.as_str(), c.needs)).collect::<Vec<_>>(), [("$env:A = 1", Some(Dialect::PowerShell)), ("dir", None)]);
        assert_eq!((windows[1].commands[0].text.as_str(), windows[1].commands[0].needs), ("set A=1", Some(Dialect::Cmd)));
    }

    #[test]
    fn what_is_no_command() {
        for (lang, code) in [
            ("python", "pip install x"),
            ("", "Some output\npip install x"),
            ("", "app/\n  main.py"),
            ("", "docker is needed for this."),
            ("", ">>> import os"),
            ("bash", ""),
            ("bash", "# only a comment"),
            ("bash", "echo \"never closed"),
            ("bash", "cat <<EOF\nnever closed"),
            ("bash", "for i in 1 2; do\necho"),
            ("bash", "echo \u{1b}[31m"),
            ("bash", "echo a\u{202e}b"),
        ] {
            assert_eq!(one(lang, code), [], "{lang}: {code}");
        }
        assert_eq!(texts("    $ pip install x\n"), []);
        assert_eq!(texts(""), []);
        assert_eq!(one("", "pip install x\n# then\npytest").len(), 2);
    }

    #[test]
    fn several_lines_that_are_one_command() {
        assert_eq!(one("bash", "docker run \\\n    -p 80:80 \\\n    app\nls"), list(&[(1, "docker run -p 80:80 app"), (4, "ls")]));
        assert_eq!(one("powershell", "docker run `\n  app"), list(&[(1, "docker run app")]));
        assert_eq!(one("cmd", "docker run ^\n  app\nREM no\necho it's"), list(&[(1, "docker run app"), (4, "echo it's")]));
        assert_eq!(one("sh", "for i in 1 2; do\n  echo $i  # n\ndone\nls"), list(&[(1, "for i in 1 2; do\n  echo $i\ndone"), (4, "ls")]));
        assert_eq!(one("sh", "cat > .env <<'EOF'\nA=1 # kept\nEOF\nls"), list(&[(1, "cat > .env <<'EOF'\nA=1 # kept\nEOF"), (4, "ls")]));
        assert_eq!(one("sh", "python -c 'a\nb'\nls"), list(&[(1, "python -c 'a\nb'"), (3, "ls")]));
        assert_eq!(one("sh", "if true; then echo a; fi\nls").len(), 2);
    }

    #[test]
    fn the_shell_a_command_needs() {
        let needs = |lang: &str, code: &str| blocks(&format!("```{lang}\n{code}\n```"))[0].needs();
        for code in ["pip install -r requirements.txt", "docker compose up -d", "npm run dev", "cd app", "mkdir data", "uvicorn app.main:app --reload", "pip install \".[dev]\""] {
            assert_eq!(needs("bash", code), None, "{code}");
        }
        for code in ["cd a && ls", "export A=1", "A=1 python x.py", "source .venv/bin/activate", "echo $HOME", "mkdir -p a/b", "curl x | sh", "./run.sh", "ls | grep x", "cp ~/a b"] {
            assert_eq!(needs("bash", code), Some(Dialect::Posix), "{code}");
        }
        for code in [r".venv\Scripts\Activate.ps1", "Get-Item x", "irm https://x | iex"] {
            assert_eq!(needs("powershell", code), Some(Dialect::PowerShell), "{code}");
        }
        assert_eq!(needs("powershell", "pip install x"), None);
        assert_eq!((needs("bat", "copy a b"), needs("bat", "pytest")), (Some(Dialect::Cmd), None));
    }

    #[test]
    fn parts_to_fill_in() {
        let template = |code: &str| blocks(&format!("```sh\n{code}\n```"))[0].commands[0].template;
        for code in ["git clone <your fork>", "python x.py ...", "tool [options] a", "docker run <image>"] {
            assert!(template(code), "{code}");
        }
        for code in ["sort <in.txt >out.txt", "go test ./...", "pip install .[dev]", "[[ -f a ]] && ls", "pip install 'a>=1,<2'"] {
            assert!(!template(code), "{code}");
        }
    }

    #[test]
    fn a_block_as_a_whole() {
        let block = |code: &str| blocks(&format!("```sh\n{code}\n```")).remove(0);
        let b = block("cd app\nnpm install\nnpm test");
        assert!(b.runs_whole());
        assert_eq!(chain(&b.commands, Dialect::Posix), "cd app && npm install && npm test");
        assert_eq!(chain(&b.commands, Dialect::PowerShell), "cd app; if ($?) { npm install; if ($?) { npm test } }");
        assert!(!block("ls").runs_whole() && !block("ls\ngit clone <x>").runs_whole() && !block("ls\nfor i in 1; do\nls\ndone").runs_whole());
    }

    #[test]
    fn a_huge_file_is_quick() {
        let md = "text\n\n```sh\npip install a\n```\n\n".repeat(40_000);
        let started = std::time::Instant::now();
        assert_eq!(blocks(&md).len(), 40_000);
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }
}
