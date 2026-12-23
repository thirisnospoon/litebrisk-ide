//! The colors of the theme in use (Settings › Appearance › Theme) by their role, and the UI's
//! scale, style and fonts. The themes themselves are data in the `themes` crate.

use gpui::{rgb, Hsla};
use std::cell::Cell;
use std::sync::{Mutex, OnceLock};
use syntax::Highlight;
use themes::{Hues, Notes, Syntax, Ui};

pub struct Theme;

/// The badges of projects (`crate::project_color`), the same in both themes: dark enough for
/// white letters and far enough from the dark title bar.
pub const PROJECT_COLORS: [u32; 8] = [0x3a6bc4, 0x1f7f86, 0x3b7d45, 0x75701f, 0xa8581f, 0xb3474a, 0xa8468a, 0x7656b8];

#[allow(dead_code)]
impl Theme {
    pub fn project(color: usize) -> Hsla {
        rgb(PROJECT_COLORS[color % PROJECT_COLORS.len()]).into()
    }
    /// The letters on a project's badge.
    pub fn on_project() -> Hsla {
        gpui::white()
    }
    pub fn is_light() -> bool {
        settings::is_light()
    }
    pub fn bg() -> Hsla {
        colors().ui.bg
    }
    /// The window frame around the floating: a little darker than everything on it.
    pub fn frame() -> Hsla {
        colors().ui.frame
    }
    pub fn panel() -> Hsla {
        colors().ui.panel
    }
    pub fn panel_alt() -> Hsla {
        colors().ui.panel_alt
    }
    pub fn border() -> Hsla {
        colors().ui.border
    }
    pub fn divider() -> Hsla {
        colors().ui.divider
    }
    pub fn text() -> Hsla {
        colors().ui.text
    }
    pub fn text_muted() -> Hsla {
        colors().ui.text_muted
    }
    pub fn text_dim() -> Hsla {
        colors().ui.text_dim
    }
    pub fn accent() -> Hsla {
        colors().ui.accent
    }
    /// Text and check marks on `accent`.
    pub fn on_accent() -> Hsla {
        colors().ui.on_accent
    }
    /// The label of a button filled with `accent` that is not a dialog's.
    pub fn accent_label() -> Hsla {
        colors().ui.accent_label
    }
    /// The label of a button filled with `error`.
    pub fn on_error() -> Hsla {
        colors().ui.on_error
    }
    pub fn selection_row() -> Hsla {
        colors().ui.selection_row
    }
    pub fn hover_row() -> Hsla {
        colors().ui.hover_row
    }
    /// Inlay hint chip (a little lighter than the editor) and its text (cool grey).
    pub fn inlay_bg() -> Hsla {
        colors().ui.inlay_bg
    }
    pub fn inlay_fg() -> Hsla {
        colors().ui.inlay_fg
    }
    /// A button while the mouse is pressed on it.
    pub fn press() -> Hsla {
        colors().ui.press
    }
    /// The keyboard focus ring around a field, button or checkbox (2 px).
    pub fn focus_ring() -> Hsla {
        colors().ui.focus_ring
    }
    /// A filled (default) button under the pointer and while pressed.
    pub fn accent_hover() -> Hsla {
        colors().ui.accent_hover
    }
    pub fn accent_press() -> Hsla {
        colors().ui.accent_press
    }
    pub fn excluded() -> Hsla {
        colors().ui.excluded
    }
    pub fn modified() -> Hsla {
        colors().ui.modified
    }
    /// The background of warning banners (file changed on disk).
    pub fn warning_bg() -> Hsla {
        colors().ui.warning_bg
    }
    pub fn warning() -> Hsla {
        colors().ui.warning
    }
    /// Scrollbar thumb.
    pub fn scroll_thumb() -> Hsla {
        if Self::is_light() {
            gpui::hsla(0., 0., 0., 0.18)
        } else {
            gpui::hsla(0., 0., 1., 0.13)
        }
    }
    /// Scrollbar thumb under the pointer or being dragged.
    pub fn scroll_thumb_hot() -> Hsla {
        if Self::is_light() {
            gpui::hsla(0., 0., 0., 0.34)
        } else {
            gpui::hsla(0., 0., 1., 0.28)
        }
    }
    /// Scrollbar track under the pointer.
    pub fn scroll_track_hot() -> Hsla {
        if Self::is_light() {
            gpui::hsla(0., 0., 0., 0.05)
        } else {
            gpui::hsla(0., 0., 1., 0.05)
        }
    }

    // Editor
    pub fn editor_bg() -> Hsla {
        colors().ui.editor_bg
    }
    /// Consoles (Terminal, Run, Debug, Python Console): a shade darker than the editor, so their
    /// output reads as its own surface next to the code and under the panel's header.
    pub fn console_bg() -> Hsla {
        colors().ui.console_bg
    }
    pub fn gutter_fg() -> Hsla {
        colors().ui.gutter_fg
    }
    pub fn gutter_fg_active() -> Hsla {
        colors().ui.gutter_fg_active
    }
    pub fn current_line() -> Hsla {
        colors().ui.current_line
    }
    pub fn caret() -> Hsla {
        colors().ui.caret
    }
    pub fn selection() -> Hsla {
        colors().ui.selection
    }
    pub fn indent_guide() -> Hsla {
        colors().ui.indent_guide
    }
    pub fn right_margin() -> Hsla {
        colors().ui.right_margin
    }
    /// The guide of the block holding the caret.
    /// Show Whitespaces: the dots and arrows.
    pub fn whitespace() -> Hsla {
        colors().ui.whitespace
    }
    pub fn indent_guide_active() -> Hsla {
        colors().ui.indent_guide_active
    }

    // VCS
    pub fn vcs_added() -> Hsla {
        colors().ui.vcs_added
    }
    pub fn vcs_modified() -> Hsla {
        colors().ui.vcs_modified
    }
    pub fn vcs_deleted() -> Hsla {
        colors().ui.vcs_deleted
    }
    /// Run with Coverage gutter bars: executed and missed lines.
    pub fn coverage_hit() -> Hsla {
        colors().ui.coverage_hit
    }
    pub fn coverage_miss() -> Hsla {
        colors().ui.coverage_miss
    }
    /// File name colors in the project tree, tabs and the commit window.
    pub fn file_added() -> Hsla {
        colors().ui.file_added
    }
    pub fn file_modified() -> Hsla {
        colors().ui.file_modified
    }
    pub fn file_untracked() -> Hsla {
        colors().ui.file_untracked
    }
    pub fn file_deleted() -> Hsla {
        colors().ui.file_deleted
    }
    pub fn file_conflict() -> Hsla {
        colors().ui.file_conflict
    }
    pub fn diff_added_bg() -> Hsla {
        colors().ui.diff_added_bg
    }
    pub fn diff_deleted_bg() -> Hsla {
        colors().ui.diff_deleted_bg
    }
    pub fn diff_modified_bg() -> Hsla {
        colors().ui.diff_modified_bg
    }
    pub fn diff_filler_bg() -> Hsla {
        colors().ui.diff_filler_bg
    }
    /// Changed words inside a changed line (stronger than the line's own background).
    pub fn diff_added_word_bg() -> Hsla {
        colors().ui.diff_added_word_bg
    }
    pub fn diff_deleted_word_bg() -> Hsla {
        colors().ui.diff_deleted_word_bg
    }
    pub fn diff_modified_word_bg() -> Hsla {
        colors().ui.diff_modified_word_bg
    }
    /// The folded "N unchanged lines" row of a diff.
    pub fn diff_fold_bg() -> Hsla {
        colors().ui.diff_fold_bg
    }
    /// A merge conflict (both sides changed the same lines), and its changed words.
    pub fn diff_conflict_bg() -> Hsla {
        colors().ui.diff_conflict_bg
    }
    pub fn diff_conflict_word_bg() -> Hsla {
        colors().ui.diff_conflict_word_bg
    }
    /// Search match highlight.
    pub fn search_hit() -> Hsla {
        colors().ui.search_hit
    }
    pub fn search_current() -> Hsla {
        colors().ui.search_current
    }
    /// The bracket next to the caret and its partner.
    pub fn bracket_match() -> Hsla {
        colors().ui.bracket_match
    }
    /// Other occurrences of the identifier under the caret (and their scrollbar marks).
    pub fn occurrence() -> Hsla {
        colors().ui.occurrence
    }
    pub fn occurrence_mark() -> Hsla {
        colors().ui.occurrence_mark
    }
    /// Bookmark marks in the gutter.
    pub fn bookmark() -> Hsla {
        colors().ui.bookmark
    }
    /// Matching brackets, by how many pairs are around them; the colours repeat.
    pub fn bracket(depth: usize) -> Hsla {
        let b = &colors().brackets;
        b[depth % b.len()]
    }
    /// A problem's text after its line: the severity's hue, quieter than its wave.
    pub fn line_problem(severity: lint::Severity) -> Hsla {
        match severity {
            lint::Severity::Error => colors().notes.error,
            _ => colors().notes.warning,
        }
    }
    /// The author of the caret's line, after it.
    pub fn line_blame() -> Hsla {
        colors().ui.text_dim
    }
    /// A value the code gave, after its line.
    pub fn line_result() -> Hsla {
        colors().notes.value
    }
    /// Comments that begin with a mark: quieter than a problem of the same hue.
    pub fn comment_mark(mark: syntax::CommentMark) -> Hsla {
        match mark {
            syntax::CommentMark::Important => colors().notes.important,
            syntax::CommentMark::Question => colors().notes.question,
            syntax::CommentMark::Todo => colors().notes.todo,
        }
    }
    /// TODO comments (marks on the error stripe).
    pub fn todo() -> Hsla {
        colors().ui.todo
    }
    pub fn error() -> Hsla {
        colors().ui.error
    }
    /// Warning underlines and marks (the "Warning" effect color).
    pub fn warning_wave() -> Hsla {
        colors().ui.warning_wave
    }
    /// A misspelled word's wave (the typo green).
    pub fn typo() -> Hsla {
        colors().ui.typo
    }
    /// Unused code ("Unused symbol": the text greyed out).
    pub fn unused() -> Hsla {
        colors().ui.unused
    }
    /// Breakpoint circles in the gutter.
    pub fn breakpoint() -> Hsla {
        colors().ui.breakpoint
    }
    /// Run icons in the gutter and toolbars: a calm green.
    pub fn run_icon() -> Hsla {
        colors().ui.run_icon
    }
    pub fn run_passed() -> Hsla {
        colors().ui.run_passed
    }
    /// The line where the debugger is paused.
    pub fn exec_line() -> Hsla {
        colors().ui.exec_line
    }
    /// Lane colors in the Git log graph.
    pub fn graph_lane(i: usize) -> Hsla {
        let c = &colors().lanes;
        c[i % c.len()]
    }
    /// Colors that tell icons, badges and labels apart.
    pub fn hues() -> &'static Hues<Hsla> {
        &colors().hues
    }
    /// A color of a file icon: `brand` in the default themes, the theme's `hue` in the others.
    pub fn file_icon(brand: u32, hue: fn(&Hues<Hsla>) -> Hsla) -> Hsla {
        if themes::active().brand_icons {
            rgb(brand).into()
        } else {
            hue(&colors().hues)
        }
    }

    pub fn syntax(h: Highlight) -> Hsla {
        syntax_color(&colors().syntax, h)
    }
}

/// The color of a kind of code in `s`.
pub fn syntax_color<C: Copy>(s: &Syntax<C>, h: Highlight) -> C {
    match h {
        Highlight::Keyword => s.keyword,
        Highlight::Function => s.function,
        Highlight::FunctionBuiltin => s.function_builtin,
        Highlight::Method => s.method,
        Highlight::Type => s.class,
        Highlight::String => s.string,
        Highlight::Escape => s.escape,
        Highlight::Comment => s.comment,
        Highlight::Number => s.number,
        Highlight::Constant => s.constant,
        Highlight::ConstantBuiltin => s.constant_builtin,
        Highlight::Property => s.property,
        Highlight::Decorator => s.decorator,
        Highlight::Operator => s.operator,
        Highlight::Punctuation => s.punctuation,
        Highlight::SelfParam => s.self_param,
        Highlight::Call => s.call,
        Highlight::KeywordArg => s.keyword_arg,
        Highlight::FStringBrace => s.fstring_brace,
    }
}

/// A theme's colors as GPUI takes them.
struct Colors {
    ui: Ui<Hsla>,
    syntax: Syntax<Hsla>,
    hues: Hues<Hsla>,
    lanes: [Hsla; 8],
    brackets: [Hsla; 6],
    notes: Notes<Hsla>,
}

/// The colors of the theme in use. Painting asks thousands of times per frame: they are
/// converted once per theme.
fn colors() -> &'static Colors {
    type Converted = (&'static themes::Theme, &'static Colors);
    thread_local! {
        static LAST: Cell<Option<Converted>> = const { Cell::new(None) };
    }
    static ALL: Mutex<Vec<Converted>> = Mutex::new(Vec::new());
    let t = themes::active();
    if let Some((_, colors)) = LAST.get().filter(|l| std::ptr::eq(l.0, t)) {
        return colors;
    }
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    let known = all.iter().find(|a| std::ptr::eq(a.0, t)).copied();
    let last = known.unwrap_or_else(|| {
        let c = |c: u32| Hsla::from(rgb(c));
        let colors: &'static Colors = Box::leak(Box::new(Colors {
            ui: t.ui.map(c),
            syntax: t.syntax.map(c),
            hues: t.hues.map(c),
            lanes: t.lanes.map(c),
            brackets: t.brackets.map(c),
            notes: t.notes().map(c),
        }));
        all.push((t, colors));
        (t, colors)
    });
    LAST.set(Some(last));
    last.1
}

/// The UI scale (Settings › Appearance › UI font size, times View › Zoom IDE).
pub fn ui_scale() -> f32 {
    settings::ui_scale()
}

/// `x` UI pixels at the current UI scale: font sizes, row and header heights, icon sizes.
pub fn ui_px(x: f32) -> gpui::Pixels {
    gpui::px(x * ui_scale())
}

/// The "Floating" layout: tool windows and the editor are rounded panels with gaps between
/// them on a darker frame, and editor tabs are pills. The UI style setting picks it (live);
/// `LITEBRISK_IDE_DESIGN=floating` or `=classic` overrides the setting.
pub fn floating() -> bool {
    floating_override().unwrap_or_else(settings::floating)
}

/// The UI style forced by `LITEBRISK_IDE_DESIGN` ("floating" / "classic"), if any.
pub fn floating_override() -> Option<bool> {
    static I: OnceLock<Option<bool>> = OnceLock::new();
    *I.get_or_init(|| {
        let v = std::env::var("LITEBRISK_IDE_DESIGN").unwrap_or_default();
        let parts: Vec<&str> = v.split(',').map(str::trim).collect();
        if parts.contains(&"floating") || parts.contains(&"islands") {
            Some(true)
        } else if parts.contains(&"classic") {
            Some(false)
        } else {
            None
        }
    })
}

/// The UI font: `LITEBRISK_IDE_UI_FONT` overrides the platform default (for comparing fonts).
pub fn ui_font() -> &'static str {
    platform::fonts::ui()
}

/// The default editor and console font: `LITEBRISK_IDE_MONO_FONT` overrides the platform default.
pub fn mono_font() -> &'static str {
    platform::fonts::mono()
}

#[cfg(test)]
mod tests {
    use super::PROJECT_COLORS;

    /// WCAG: the relative luminance of a color.
    fn luminance(c: u32) -> f64 {
        let part = |shift: u32| {
            let v = f64::from(c >> shift & 0xff) / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
    }

    #[test]
    fn white_letters_are_readable_on_every_project_color() {
        for c in PROJECT_COLORS {
            let contrast = 1.05 / (luminance(c) + 0.05);
            assert!(contrast >= 4.5, "{c:06x}: {contrast:.2}");
        }
    }
}
