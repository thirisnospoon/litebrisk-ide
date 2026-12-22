//! Registers (`:help registers`): what was yanked and deleted, and the recorded macros.

use crate::insert::Typed;
use crate::key::Key;
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Chars,
    Lines,
    Block,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Register {
    /// Whole lines end with a line break; the rows of a block have one between them.
    pub text: String,
    pub kind: Kind,
}

/// One step of a macro. What was typed in insert mode is kept as its result: completion and
/// auto-closed brackets come out the same when it is played.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Key(Key),
    Typed(Typed),
}

#[derive(Default)]
pub struct Registers {
    named: HashMap<char, Register>,
    macros: HashMap<char, Rc<[Step]>>,
    /// What this mode put in the system clipboard: its kind is not in the clipboard's text.
    clip: Register,
    /// The unnamed register reads and writes the system clipboard.
    pub use_clipboard: bool,
}

/// What an operator took and how, to choose the registers.
pub struct Taken {
    pub register: Option<char>,
    pub delete: bool,
    /// The motion is one of those that always go to register 1.
    pub big: bool,
}

impl Registers {
    /// Whether `name` stands for the system clipboard.
    pub fn is_clipboard(&self, name: Option<char>) -> bool {
        matches!(name, Some('+' | '*')) || (self.use_clipboard && matches!(name, None | Some('"')))
    }

    /// Store what an operator took. Returns the text for the system clipboard.
    pub fn store(&mut self, reg: Register, how: Taken) -> Option<String> {
        let name = how.register.filter(|c| *c != '"');
        if name == Some('_') {
            return None;
        }
        match name {
            Some(c) if c.is_ascii_uppercase() => {
                let c = c.to_ascii_lowercase();
                self.macros.remove(&c);
                let old = self.named.entry(c).or_default();
                append(old, &reg);
            }
            Some(c) if c.is_ascii_alphanumeric() => {
                self.macros.remove(&c);
                self.named.insert(c, reg.clone());
            }
            Some('-') => {
                self.named.insert('-', reg.clone());
            }
            // The clipboard, or none: the numbered and the small delete register.
            _ if !how.delete => {
                if name.is_none() {
                    self.named.insert('0', reg.clone());
                }
            }
            _ if name.is_some() => {}
            _ if how.big || reg.kind == Kind::Lines || reg.text.contains('\n') => {
                for n in ('1'..='8').rev() {
                    if let Some(r) = self.named.remove(&n) {
                        self.named.insert(char::from(n as u8 + 1), r);
                    }
                }
                self.named.insert('1', reg.clone());
            }
            _ => {
                self.named.insert('-', reg.clone());
            }
        }
        let clip = self.is_clipboard(how.register);
        self.named.insert('"', reg.clone());
        clip.then(|| {
            self.clip = reg;
            self.clip.text.clone()
        })
    }

    /// The system clipboard's text as a register: whole lines when it ends with a line break.
    pub fn clipboard_register(&self, text: String) -> Register {
        let text = if text.contains('\r') { text.replace("\r\n", "\n") } else { text };
        if text == self.clip.text {
            return self.clip.clone();
        }
        let kind = if text.ends_with('\n') { Kind::Lines } else { Kind::Chars };
        Register { text, kind }
    }

    pub fn get(&self, name: Option<char>) -> Option<&Register> {
        self.named.get(&name.unwrap_or('"').to_ascii_lowercase()).filter(|r| !r.text.is_empty())
    }

    /// What the read-only registers hold: `.` the last inserted text, `/` and `:`.
    pub fn set_special(&mut self, name: char, text: &str) {
        self.named.insert(name, Register { text: text.into(), kind: Kind::Chars });
    }

    pub fn record(&mut self, name: char, mut steps: Vec<Step>) {
        let c = name.to_ascii_lowercase();
        if name.is_ascii_uppercase() {
            let old = self.steps(c).unwrap_or_default();
            steps.splice(0..0, old.iter().cloned());
        }
        let text: String = steps
            .iter()
            .map(|s| match s {
                Step::Key(k) => k.to_text().map(String::from).unwrap_or_default(),
                Step::Typed(t) => t.text.clone(),
            })
            .collect();
        self.named.insert(c, Register { text, kind: Kind::Chars });
        self.macros.insert(c, steps.into());
    }

    /// The steps of a macro: as recorded, or the register's text as keys.
    pub fn steps(&self, name: char) -> Option<Rc<[Step]>> {
        let name = name.to_ascii_lowercase();
        if let Some(m) = self.macros.get(&name) {
            return Some(m.clone());
        }
        self.get(Some(name)).map(|r| r.text.chars().map(|c| Step::Key(Key::from_text(c))).collect())
    }
}

/// `"Ayy`: whole lines make the register one of whole lines.
fn append(old: &mut Register, new: &Register) {
    if new.kind == Kind::Lines && old.kind != Kind::Lines && !old.text.is_empty() {
        old.text.push('\n');
    }
    old.text.push_str(&new.text);
    if old.kind == Kind::Lines && !old.text.ends_with('\n') {
        old.text.push('\n');
    }
    if new.kind == Kind::Lines || old.text == new.text {
        old.kind = new.kind;
    }
}
