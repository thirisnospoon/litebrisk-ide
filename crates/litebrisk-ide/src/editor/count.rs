//! What is selected, for the status bar: "3 lines, 124 characters", "5 carets", and the sum
//! when the selection consists of numbers. Counted once per selection and text; a big
//! selection is summed on a background thread.

use super::Editor;
use gpui::Context;
use i18n::{mark, tr, trf};
use text::Selection;

/// Selections up to this many characters are summed at once.
const SUM_NOW: usize = 32 * 1024;
/// Larger ones are not summed.
const SUM_MAX: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct SelectionInfo {
    /// The text version and the selections it is for.
    key: (u64, Vec<Selection>),
    label: String,
}

/// `lines`: the lines one selection touches.
fn label(carets: usize, lines: usize, chars: usize) -> String {
    let count = |n: usize, one: &'static str, many: &str| if n == 1 { tr(one).to_string() } else { trf(many, &[("n", &n.to_string())]) };
    let mut parts = Vec::new();
    if carets > 1 {
        parts.push(count(carets, mark("1 caret"), mark("{n} carets")));
    } else if lines > 1 {
        parts.push(count(lines, mark("1 line"), mark("{n} lines")));
    }
    if chars > 0 {
        parts.push(count(chars, mark("1 character"), mark("{n} characters")));
    }
    parts.join(", ")
}

fn with_sum(label: &str, sum: &str) -> String {
    format!("{label}, {}", trf("sum {n}", &[("n", sum)]))
}

impl Editor {
    /// The status bar's text for the selection; empty for a single caret.
    pub fn selection_label(&mut self, cx: &mut Context<Self>) -> String {
        let b = &self.buffer;
        if b.selections.len() == 1 && b.primary().is_empty() {
            return String::new();
        }
        if self.selection_info.key.0 == b.version() && self.selection_info.key.1 == b.selections {
            return self.selection_info.label.clone();
        }
        let key = (b.version(), b.selections.clone());
        let ranges: Vec<_> = b.selections.iter().map(Selection::range).filter(|r| !r.is_empty()).collect();
        let chars: usize = ranges.iter().map(|r| r.len()).sum();
        let lines = ranges.first().map_or(0, |r| {
            let ((l0, _), (l1, c1)) = (b.pos_to_line_col(r.start), b.pos_to_line_col(r.end));
            // A selection that ends at the start of a line does not include that line.
            l1 - l0 + (c1 > 0 || l1 == l0) as usize
        });
        let counted = label(b.selections.len(), lines, chars);
        self.selection_info = SelectionInfo { key: key.clone(), label: counted.clone() };
        if chars > SUM_MAX {
            return counted;
        }
        let rope = b.rope().clone();
        let sum = move || {
            let texts: Vec<String> = ranges.into_iter().map(|r| rope.slice(r).to_string()).collect();
            text::sum(texts.iter().map(String::as_str))
        };
        if chars <= SUM_NOW {
            if let Some(sum) = sum() {
                self.selection_info.label = with_sum(&counted, &sum);
            }
            return self.selection_info.label.clone();
        }
        let task = cx.background_executor().spawn(async move { sum() });
        cx.spawn(async move |this, cx| {
            let Some(sum) = task.await else { return };
            let _ = this.update(cx, |e, cx| {
                if e.selection_info.key == key {
                    e.selection_info.label = with_sum(&e.selection_info.label, &sum);
                    cx.notify();
                }
            });
        })
        .detach();
        counted
    }
}

#[cfg(test)]
mod tests {
    use super::label;

    #[test]
    fn labels() {
        assert_eq!(label(1, 1, 1), "1 character");
        assert_eq!(label(1, 1, 12), "12 characters");
        assert_eq!(label(1, 3, 124), "3 lines, 124 characters");
        assert_eq!(label(5, 0, 0), "5 carets");
        assert_eq!(label(5, 1, 20), "5 carets, 20 characters");
    }
}
