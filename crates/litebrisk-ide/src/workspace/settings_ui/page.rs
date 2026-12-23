//! What a settings page is made of. A page is data: its rows are declared once, and drawing,
//! the order of Tab and the search all go by that.

use super::super::Workspace;
use gpui::{AnyElement, App, Context, Window};
use i18n::tr;
use settings::Settings;

/// Draws a page, or the part of it below its rows.
pub(in crate::workspace) type Draw = fn(&mut Workspace, &mut Window, &mut Context<Workspace>) -> AnyElement;

pub(in crate::workspace) struct Page {
    /// Names the page for the actions that open it and in the project's state file.
    pub id: &'static str,
    pub name: &'static str,
    /// How deep it stands in the tree.
    pub level: usize,
    pub groups: &'static [Group],
    /// Drawn below the rows, for what is no list of settings.
    pub own: Option<Draw>,
}

pub(in crate::workspace) struct Group {
    /// Empty: rows without a heading, at the top of a page.
    pub title: &'static str,
    pub rows: &'static [Row],
}

pub(in crate::workspace) struct Row {
    /// The setting's name in `settings.json`, for those that are kept there.
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    /// More words the search finds it by.
    pub words: &'static str,
    pub control: Control,
    /// Whether it is there at all.
    pub when: fn(&Settings) -> bool,
    /// Belongs to the row above it.
    pub under: bool,
}

pub(in crate::workspace) enum Control {
    Check(fn(&mut Settings) -> &mut bool),
    /// − value +; the step is −1 or 1.
    Stepper { show: fn(&Settings) -> String, step: fn(&mut Settings, f32) },
    Choice { names: fn() -> Vec<String>, at: fn(&Settings) -> usize, set: fn(&mut Settings, usize) },
    Text(fn(&mut Settings) -> &mut String),
    /// What is set up in a window of its own: how it stands, and a button that opens that window.
    Open { value: fn(&Workspace, &App) -> String, button: &'static str, open: fn(&mut Workspace, &mut Window, &mut Context<Workspace>) },
    Language,
    Themes,
    Fonts,
    /// Only shown, for the font settings above it.
    FontPreview,
    StartupTasks,
}

pub(super) const fn page(id: &'static str, name: &'static str, level: usize, groups: &'static [Group]) -> Page {
    Page { id, name, level, groups, own: None }
}

pub(super) const fn group(title: &'static str, rows: &'static [Row]) -> Group {
    Group { title, rows }
}

pub(super) const fn row(id: &'static str, label: &'static str, control: Control) -> Row {
    Row { id, label, note: "", words: "", control, when: |_| true, under: false }
}

pub(super) const fn check(id: &'static str, label: &'static str, note: &'static str, flag: fn(&mut Settings) -> &mut bool) -> Row {
    Row { note, ..row(id, label, Control::Check(flag)) }
}

impl Row {
    pub(super) const fn words(mut self, words: &'static str) -> Self {
        self.words = words;
        self
    }

    pub(super) const fn when(mut self, when: fn(&Settings) -> bool) -> Self {
        self.when = when;
        self
    }

    pub(super) const fn under(mut self) -> Self {
        self.under = true;
        self
    }

    /// Tab stops at it.
    pub(super) fn takes_focus(&self) -> bool {
        !matches!(self.control, Control::FontPreview)
    }

    /// What the search looks at, lowercased: in English too, for those who know the name from there.
    fn text(&self) -> String {
        let choices = match self.control {
            Control::Choice { names, .. } => names().join(" "),
            Control::Open { button, .. } => tr(button).to_string(),
            _ => String::new(),
        };
        let mut t = format!("{} {} {} {} {} {choices}", self.label, self.note, self.words, tr(self.label), tr(self.note));
        t.make_ascii_lowercase();
        t.to_lowercase()
    }
}

/// The pages from the top of the tree down to `at`.
pub(super) fn path(pages: &[&'static Page], at: usize) -> Vec<&'static Page> {
    let mut level = pages[at].level + 1;
    let mut out = Vec::new();
    for p in pages[..=at].iter().rev() {
        if p.level < level {
            level = p.level;
            out.push(*p);
        }
    }
    out.reverse();
    out
}

/// Where a row is: the index of its page.
pub(super) fn page_of(pages: &[&'static Page], row: &str) -> Option<usize> {
    pages.iter().position(|p| p.groups.iter().flat_map(|g| g.rows).any(|r| r.id == row))
}

/// What a search found.
#[derive(Default)]
pub(super) struct Found {
    /// The pages with a match, and those above them in the tree.
    pub pages: Vec<usize>,
    /// The pages that match themselves.
    pub hits: Vec<usize>,
    pub rows: Vec<&'static str>,
}

/// Every word of `query` is in the row, its group's title or the names of its page and those
/// above. A page whose own name matches is found without a row.
pub(super) fn search(pages: &[&'static Page], query: &str) -> Found {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut found = Found::default();
    if words.is_empty() {
        return found;
    }
    for (i, p) in pages.iter().enumerate() {
        let names = path(pages, i).iter().map(|p| format!("{} {}", p.name, tr(p.name))).collect::<Vec<_>>().join(" ").to_lowercase();
        let by_name = words.iter().all(|w| names.contains(w));
        let mut hit = by_name;
        for g in p.groups {
            let title = format!("{} {}", g.title, tr(g.title)).to_lowercase();
            for r in g.rows.iter().filter(|r| r.takes_focus()) {
                let text = r.text();
                if !by_name && words.iter().all(|w| text.contains(w) || title.contains(w) || names.contains(w)) {
                    found.rows.push(r.id);
                    hit = true;
                }
            }
        }
        if hit {
            found.hits.push(i);
            let above = path(pages, i);
            found.pages.extend(pages.iter().enumerate().filter(|(_, p)| above.iter().any(|a| a.id == p.id)).map(|(n, _)| n));
        }
    }
    found.pages.sort_unstable();
    found.pages.dedup();
    found
}
