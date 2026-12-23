//! Stop When Value Changes: the values a session watches (`dap::changes`), and what is said
//! about them at a stop. They belong to objects of the running program, so they last as long
//! as the session (a function's variable as long as its call) and are not saved.

use super::*;
use dap::changes::{self, Added, News, No};
use i18n::{tr, trf};

/// A watched value, as the Breakpoints window lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueStop {
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    /// The function whose variable it is.
    pub function: Option<String>,
    /// Only the lines of that function are checked.
    pub only: bool,
}

impl ValueStop {
    /// What it costs, in a sentence.
    pub fn cost(&self) -> String {
        match (&self.function, self.only) {
            (Some(f), true) => trf("Checked before each line of {function} only: the rest of the program runs at its own speed.", &[("function", f)]),
            _ => tr("Checked before each line of your code, about a microsecond each time: a loop of short lines runs 30 to 50 times slower (much more if a long list is watched), code that waits or works in libraries hardly at all.").into(),
        }
    }

    pub fn until(&self) -> String {
        match &self.function {
            Some(f) => trf("It is watched until this call of {function} returns.", &[("function", f)]),
            None => tr("It is watched until the program ends.").into(),
        }
    }
}

/// What the last stop was for: the text, and the line that changed the value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueChange {
    pub text: String,
    pub place: Option<(PathBuf, usize)>,
}

fn why_not(name: &str, no: No) -> String {
    let why = match no {
        No::Version(v) => trf("it needs Python 3.12 or newer, and this program runs on {version}", &[("version", &v)]),
        No::Computed => tr("it is computed each time it is read (a property)").into(),
        No::Items => tr("only items of a list, a dict or a deque can be watched").into(),
        No::Expression => tr("only a variable, an attribute or an item can be watched").into(),
        No::Missing => tr("it is not a variable of this function or its module").into(),
        No::Busy => tr("other tools in the program, such as a profiler, take all places for it").into(),
        No::Other(e) => e,
    };
    trf("Cannot stop when {name} changes: {reason}", &[("name", name), ("reason", &why)])
}

impl DebugModel {
    /// The program is Python: JavaScript's debuggers have no such thing.
    pub(super) fn can_watch_values(&self) -> bool {
        self.paused_thread().is_some() && !self.last.as_ref().is_some_and(|c| c.kind == run::RunKind::JsDebug || c.kind.is_node())
    }

    pub(in crate::workspace) fn watch_value(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(name) = self.row_expression(row) else { return };
        let (Some(s), Some(frame)) = (&self.session, self.frames.get(self.frame)) else { return };
        self.next_value_stop += 1;
        let id = self.next_value_stop;
        let rx = s.client.request("evaluate", json!({"expression": changes::add(id, &name), "frameId": frame.id, "context": "clipboard"}));
        cx.spawn(async move |this, cx| {
            let reply = match rx.await {
                Ok(Ok(v)) => changes::added(v.get("result").and_then(Value::as_str).unwrap_or("")),
                Ok(Err(e)) => Err(No::Other(e)),
                Err(_) => Err(No::Other(tr("no reply").into())),
            };
            let _ = this.update(cx, |this, cx| {
                if !this.is_live() {
                    return;
                }
                let text = match reply {
                    Ok(Added { function, only, .. }) => {
                        let stop = ValueStop { id, name: name.clone(), enabled: true, function, only };
                        let text = format!("{} {}", trf("The program stops when {name} changes.", &[("name", &name)]), stop.cost());
                        this.value_stops.push(stop);
                        this.send_value_stops(cx);
                        cx.emit(DebugEvent::Toast(text.clone(), false));
                        text
                    }
                    Err(no) => {
                        let text = why_not(&name, no);
                        cx.emit(DebugEvent::Toast(text.clone(), true));
                        text
                    }
                };
                this.info(text);
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs in the program also while it is not paused; the reply says nothing. debugpy does it
    /// beside its other work, so a Resume sent after it can come first ([`Self::told`]).
    fn tell(&mut self, expression: String, cx: &mut Context<Self>) {
        let Some(s) = &self.session else { return };
        let reply = s.client.request("evaluate", json!({"expression": expression, "context": "repl"}));
        let before = self.telling.take();
        self.telling = Some(cx.spawn(async move |this, cx| {
            if let Some(t) = before {
                t.await;
            }
            // A dropped reply means the adapter went away: the session's end says so.
            if let Ok(Err(e)) = reply.await {
                let _ = this.update(cx, |_, cx| cx.emit(DebugEvent::Status(trf("Debugger: {command} failed: {error}", &[("command", "evaluate"), ("error", &e)]))));
            }
        }));
    }

    /// Ends when the program knows what it was told; None if that is so already.
    pub(super) fn told(&mut self) -> Option<gpui::Task<()>> {
        self.telling.take()
    }

    /// Muted breakpoints and forced steps are for these too.
    pub(super) fn send_value_stops(&mut self, cx: &mut Context<Self>) {
        if self.value_stops.is_empty() || !self.is_live() {
            return;
        }
        let quiet = self.breakpoints.read(cx).muted || self.session.as_ref().is_some_and(|s| s.force);
        for expression in self.value_stops.iter().map(|v| changes::enable(v.id, v.enabled && !quiet)).collect::<Vec<_>>() {
            self.tell(expression, cx);
        }
    }

    pub(in crate::workspace) fn set_value_stop(&mut self, id: u64, on: bool, cx: &mut Context<Self>) {
        if let Some(v) = self.value_stops.iter_mut().find(|v| v.id == id) {
            v.enabled = on;
            self.send_value_stops(cx);
            cx.notify();
        }
    }

    pub(in crate::workspace) fn remove_value_stop(&mut self, id: u64, cx: &mut Context<Self>) {
        self.value_stops.retain(|v| v.id != id);
        self.tell(changes::remove(id), cx);
        cx.notify();
    }

    /// Before the debugger leaves a program that runs on.
    pub(super) fn drop_value_stops(&mut self, cx: &mut Context<Self>) {
        if !self.value_stops.is_empty() {
            self.value_stops.clear();
            self.tell(changes::clear(), cx);
        }
    }

    /// At a stop: what changed, and which function ended meanwhile.
    pub(super) fn ask_value_news(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(frame), false) = (&self.session, self.frames.first(), self.value_stops.is_empty()) else { return };
        let rx = s.client.request("evaluate", json!({"expression": changes::take(), "frameId": frame.id, "context": "clipboard"}));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(v)) = rx.await else { return };
            let news = changes::news(v.get("result").and_then(Value::as_str).unwrap_or(""));
            let _ = this.update(cx, |this, cx| {
                for n in news {
                    this.value_news(n);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn value_news(&mut self, n: News) {
        match n {
            News::Ended(id) => {
                let Some(i) = self.value_stops.iter().position(|v| v.id == id) else { return };
                let v = self.value_stops.remove(i);
                let function = v.function.unwrap_or_default();
                self.info(trf("{function} returned: {name} is no longer watched", &[("function", &function), ("name", &v.name)]));
            }
            News::Changed { id, old, new, path, line, thread } => {
                let Some(name) = self.value_stops.iter().find(|v| v.id == id).map(|v| v.name.clone()) else { return };
                let place = self.console_link(&path, line);
                let file = Path::new(&path).file_name().map_or(path.clone(), |f| f.to_string_lossy().into_owned());
                let line = line.to_string();
                let args = [("name", name.as_str()), ("old", &old), ("new", &new), ("file", &file), ("line", &line), ("thread", thread.as_deref().unwrap_or(""))];
                let text = match thread.as_deref() {
                    None | Some("MainThread") => trf("{name}: {old} → {new}, changed in {file}, line {line}", &args),
                    Some(_) => trf("{name}: {old} → {new}, changed in {file}, line {line}, in the thread {thread}", &args),
                };
                self.info(text.clone());
                match &mut self.value_change {
                    // Two values changed by the same line.
                    Some(c) => c.text = format!("{}; {text}", c.text),
                    None => self.value_change = Some(ValueChange { text, place }),
                }
            }
        }
    }

    pub(super) fn render_value_change(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let c = self.value_change.as_ref()?;
        let place = c.place.clone();
        Some(
            div()
                .id("dbg-value-change")
                .flex_shrink_0()
                .px(px(8.))
                .py(px(3.))
                .flex()
                .items_center()
                .gap(px(6.))
                .bg(Theme::warning_bg())
                .border_b_1()
                .border_color(Theme::divider())
                .child(div().flex_shrink_0().font_weight(gpui::FontWeight::BOLD).child(tr("Value changed")))
                .child(div().min_w_0().whitespace_nowrap().overflow_hidden().child(c.text.clone()))
                .when_some(place, |d, (path, line)| {
                    let go = div()
                        .id("dbg-value-line")
                        .flex_shrink_0()
                        .text_color(Theme::accent())
                        .cursor_pointer()
                        .child(tr("Show the Line"))
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(DebugEvent::OpenAt(path.clone(), line))));
                    d.child(div().flex_1()).child(go)
                })
                .into_any_element(),
        )
    }
}

impl Workspace {
    /// Every session's watched values, for the Breakpoints window.
    pub(super) fn value_rows(&self, cx: &gpui::App) -> Vec<BpRow> {
        let rows = |d: &Entity<DebugModel>| d.read(cx).value_stops.iter().map(|v| BpRow::Value(d.clone(), v.clone())).collect::<Vec<_>>();
        self.debugs.list.iter().flat_map(rows).collect()
    }
}
