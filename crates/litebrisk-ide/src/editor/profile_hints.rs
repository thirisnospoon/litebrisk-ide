//! The time functions took in the last Profile run ("1.2 s · 38%"), after their `def`. It
//! belongs to the code that was measured, so an edit hides it.

use super::Editor;
use gpui::{Pixels, Point, SharedString};
use i18n::trf;
use std::collections::HashMap;

pub(super) struct ProfileHints {
    /// The buffer version that was measured.
    version: u64,
    /// By 0-based line.
    lines: HashMap<usize, Shown>,
}

struct Shown {
    text: SharedString,
    /// The tooltip.
    details: String,
}

impl Shown {
    fn new(h: &run::profile::Hint) -> Self {
        let details = trf("Last profile: calls: {n}, own time: {own}", &[("n", &h.calls.to_string()), ("own", &h.own)]);
        Self { text: h.text.clone().into(), details }
    }
}

impl Editor {
    /// The hints of this file; `None` clears them.
    pub fn set_profile_hints(&mut self, hints: Option<&[run::profile::Hint]>) {
        let b = &self.buffer;
        self.profile_hints = hints.map(|hints| ProfileHints {
            version: b.version(),
            lines: hints
                .iter()
                .filter_map(|h| Some((run::profile::def_line(h, b.len_lines(), |l| b.line(l))?, Shown::new(h))))
                .collect(),
        });
    }

    /// The time shown on a line, while the text is the measured one.
    pub fn profile_hint(&self, line: usize) -> Option<&SharedString> {
        self.shown_time(line).map(|s| &s.text)
    }

    /// What the tooltip of the time under `p` says.
    pub(super) fn profile_details_at(&self, p: Point<Pixels>) -> Option<String> {
        self.profile_hints.as_ref()?;
        self.shown_time(self.time_at_point(p)?).map(|s| s.details.clone())
    }

    fn shown_time(&self, line: usize) -> Option<&Shown> {
        let hints = self.profile_hints.as_ref().filter(|h| settings::profile_hints() && h.version == self.buffer.version())?;
        hints.lines.get(&line)
    }
}
