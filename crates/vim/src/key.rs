//! Keys as the engine takes them, and Cyrillic keyboard layouts: a command is the key's place
//! on the keyboard, whatever letter the layout has there.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A character: `cmd` names the command (the US character of that key), `typed` is what
    /// the key types (the argument of `f` and `r`, a search).
    Char { cmd: char, typed: char },
    Ctrl(char),
    Esc,
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    CtrlLeft,
    CtrlRight,
    CtrlHome,
    CtrlEnd,
}

/// Names in `<...>`, as `:normal` arguments, pending keys and tests write them.
const NAMES: &[(&str, Key)] = &[
    ("Esc", Key::Esc),
    ("CR", Key::Enter),
    ("Tab", Key::Tab),
    ("BS", Key::Backspace),
    ("Del", Key::Delete),
    ("Insert", Key::Insert),
    ("Left", Key::Left),
    ("Right", Key::Right),
    ("Up", Key::Up),
    ("Down", Key::Down),
    ("Home", Key::Home),
    ("End", Key::End),
    ("PageUp", Key::PageUp),
    ("PageDown", Key::PageDown),
    ("C-Left", Key::CtrlLeft),
    ("C-Right", Key::CtrlRight),
    ("C-Home", Key::CtrlHome),
    ("C-End", Key::CtrlEnd),
];

impl Key {
    pub fn char(c: char) -> Self {
        Key::Char { cmd: c, typed: c }
    }

    /// The keys a register's text stands for when it runs as a macro.
    pub fn from_text(c: char) -> Self {
        match c {
            '\n' | '\r' => Key::Enter,
            '\t' => Key::Tab,
            '\u{1b}' => Key::Esc,
            '\u{8}' | '\u{7f}' => Key::Backspace,
            c if (c as u32) < 0x20 => Key::Ctrl(char::from(c as u8 + 0x60)),
            c => Key::char(c),
        }
    }

    /// What a recorded key looks like in its register.
    pub fn to_text(self) -> Option<char> {
        Some(match self {
            Key::Char { cmd, .. } => cmd,
            Key::Ctrl(c) if c.is_ascii_lowercase() => char::from(c as u8 - 0x60),
            Key::Esc => '\u{1b}',
            Key::Enter => '\n',
            Key::Tab => '\t',
            Key::Backspace => '\u{8}',
            _ => return None,
        })
    }

    /// `dw<Esc><C-v>`: `<lt>` is a `<`.
    pub fn parse(s: &str) -> Vec<Self> {
        let mut out = Vec::new();
        let mut rest = s;
        while let Some(c) = rest.chars().next() {
            if let Some((name, after)) = rest.strip_prefix('<').and_then(|r| r.split_once('>')) {
                let ctrl = name.strip_prefix("C-").filter(|n| n.chars().count() == 1).and_then(|n| n.chars().next());
                let key = match name {
                    "lt" => Some(Key::char('<')),
                    _ => NAMES.iter().find(|(n, _)| *n == name).map(|(_, k)| *k).or(ctrl.map(Key::Ctrl)),
                };
                if let Some(k) = key {
                    out.push(k);
                    rest = after;
                    continue;
                }
            }
            out.push(Key::char(c));
            rest = &rest[c.len_utf8()..];
        }
        out
    }

    /// The key in the status bar's pending command: `d`, `^W`.
    pub fn label(self) -> String {
        match self {
            Key::Char { cmd, .. } => cmd.to_string(),
            Key::Ctrl(c) => format!("^{}", c.to_ascii_uppercase()),
            k => NAMES.iter().find(|(_, n)| *n == k).map(|(n, _)| format!("<{n}>")).unwrap_or_default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    /// Every layout whose characters are the commands themselves.
    #[default]
    Latin,
    Russian,
    Ukrainian,
    Belarusian,
}

/// The US keyboard's characters, and below what the same keys type in the other layouts.
const US: &str = "`qwertyuiop[]asdfghjkl;'\\zxcvbnm,./~QWERTYUIOP{}ASDFGHJKL:\"|ZXCVBNM<>?@#$^&";
const RU: &str = "ёйцукенгшщзхъфывапролджэ\\ячсмитьбю.ЁЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭ/ЯЧСМИТЬБЮ,\"№;:?";
const UK: &str = "'йцукенгшщзхїфівапролджє\\ячсмитьбю.₴ЙЦУКЕНГШЩЗХЇФІВАПРОЛДЖЄ/ЯЧСМИТЬБЮ,\"№;:?";
const BE: &str = "ёйцукенгшўзх'фывапролджэ\\ячсмітьбю.ЁЙЦУКЕНГШЎЗХ'ФЫВАПРОЛДЖЭ/ЯЧСМІТЬБЮ,\"№;:?";

impl Layout {
    /// From the system's name for the active layout: the KLID on Windows, the XKB group's name
    /// on Linux. The typewriter and phonetic variants are not here: their keys are elsewhere.
    pub fn from_id(id: &str) -> Self {
        let l = id.to_lowercase();
        let named = |klid: &[&str], names: &[&str]| klid.contains(&l.as_str()) || names.iter().any(|n| l == *n || l.starts_with(&format!("{n} ")));
        if named(&["00000419"], &["ru", "russian"]) {
            Layout::Russian
        } else if named(&["00000422", "00020422"], &["ua", "ukrainian"]) {
            Layout::Ukrainian
        } else if named(&["00000423"], &["by", "belarusian"]) {
            Layout::Belarusian
        } else {
            Layout::Latin
        }
    }

    fn table(self) -> &'static str {
        match self {
            Layout::Latin => "",
            Layout::Russian => RU,
            Layout::Ukrainian => UK,
            Layout::Belarusian => BE,
        }
    }

    /// The US character of the key that types `c`; `c` itself when it is on the same key.
    pub fn position(self, c: char) -> char {
        match (self, c) {
            (Layout::Ukrainian, 'ґ') => return '\\',
            (Layout::Ukrainian, 'Ґ') => return '|',
            _ => {}
        }
        self.table().chars().position(|x| x == c).and_then(|i| US.chars().nth(i)).unwrap_or(c)
    }
}

/// A command name typed with a Cyrillic layout on: `ц` is `w`. The layout may have changed
/// since, so the letters themselves tell which one it was.
pub fn latin_name(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'ы' | 'Ы' | 'э' | 'Э' | 'ъ' | 'Ъ' | 'ё' | 'Ё' => Layout::Russian.position(c),
            c if c.is_ascii() => c,
            c => Layout::Ukrainian.position(c),
        })
        .collect()
}
