//! Record Values: the values a variable, attribute or item takes while the program runs
//! (`dap::changes`), as a list and, for numbers, a graph. The program keeps the last thousand
//! and stops when there will be no more, so that they can be read.

use super::*;
use crate::workspace::page_ui::{Report, ReportPage};
use crate::workspace::report_list::Line as ReportLine;
use dap::changes::{self, Added, History};
use i18n::{tr, trf};

pub struct ValueHistory {
    pub id: u64,
    pub name: String,
    pub history: History,
    /// More values can come.
    pub live: bool,
    page: Option<gpui::WeakEntity<ReportPage>>,
}

impl DebugModel {
    pub(super) fn recording(&self, name: &str) -> Option<&ValueHistory> {
        self.histories.iter().rev().find(|h| h.name == name && h.live)
    }

    pub(in crate::workspace) fn record_value(&mut self, row: usize, cx: &mut Context<Self>) {
        self.add_to_changes(row, changes::record, cx, |this, id, name, reply, cx| {
            let (text, bad) = match reply {
                Ok(Added { function, only, .. }) => {
                    let until = match &function {
                        Some(f) => trf("The values of {name} are recorded until this call of {function} returns; the program stops there.", &[("name", &name), ("function", f)]),
                        None => trf("The values of {name} are recorded until the program ends; it stops before that.", &[("name", &name)]),
                    };
                    let cost = ValueStop { id, name: name.clone(), enabled: true, function, only }.cost();
                    this.histories.push(ValueHistory { id, name, history: History::default(), live: true, page: None });
                    this.load_histories(cx);
                    (format!("{until} {cost} {}", tr("Each new value takes about 3 microseconds more.")), false)
                }
                Err(no) => (trf("Cannot record {name}: {reason}", &[("name", &name), ("reason", &value_stops::reason(no))]), true),
            };
            cx.emit(DebugEvent::Toast(text.clone(), bad));
            this.info(text);
        });
    }

    pub(in crate::workspace) fn stop_recording(&mut self, id: u64, cx: &mut Context<Self>) {
        self.histories.retain(|h| h.id != id);
        self.tell(changes::remove(id), cx);
        cx.notify();
    }

    /// No more values come: the function returned or the program is about to end.
    pub(super) fn recording_ended(&mut self, id: u64) -> bool {
        let Some(h) = self.histories.iter_mut().find(|h| h.id == id) else { return false };
        h.live = false;
        self.value_change = Some(value_stops::ValueChange {
            title: tr("Values recorded"),
            text: trf("{name} takes no more values", &[("name", &h.name)]),
            place: None,
            history: Some(id),
        });
        true
    }

    /// At a stop: what was recorded since the last one.
    pub(super) fn load_histories(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(frame)) = (&self.session, self.frames.first()) else { return };
        let ask = |h: &ValueHistory| (h.id, s.client.request("evaluate", json!({"expression": changes::history(h.id), "frameId": frame.id, "context": "clipboard"})));
        let replies: Vec<_> = self.histories.iter().map(ask).collect();
        let gen = self.gen;
        cx.spawn(async move |this, cx| {
            for (id, rx) in replies {
                let Ok(Ok(v)) = rx.await else { continue };
                let Some(new) = changes::history_of(v.get("result").and_then(Value::as_str).unwrap_or("")) else { continue };
                let _ = this.update(cx, |this, cx| {
                    let Some(i) = this.histories.iter().position(|h| h.id == id).filter(|_| this.gen == gen) else { return };
                    this.histories[i].history = new;
                    if let Some(page) = this.histories[i].page.as_ref().and_then(|p| p.upgrade()) {
                        let report = this.history_report(&this.histories[i]);
                        page.update(cx, |p, cx| p.set(report, cx));
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn history_report(&self, h: &ValueHistory) -> Report {
        let (total, kept) = (h.history.total, h.history.values.len());
        let before = total - kept.min(total);
        let row = |(i, v): (usize, &changes::Recorded)| {
            let file = Path::new(&v.path).file_name().map_or(v.path.clone(), |f| f.to_string_lossy().into_owned());
            let value = crate::editor::secrets::masked_result(&h.name, &v.value);
            let line = ReportLine { text: value.into(), note: format!("{file}:{}", v.line).into(), cells: vec![(before + i + 1).to_string().into()], ..Default::default() };
            (line, self.console_link(&v.path, v.line))
        };
        let numbers: Vec<Option<f64>> = h.history.values.iter().map(|v| v.number()).collect();
        let head = match kept < total {
            true => trf("{name}: {n} values, the last {kept} are kept", &[("name", &h.name), ("n", &total.to_string()), ("kept", &kept.to_string())]),
            false => trf("{name}: {n} values", &[("name", &h.name), ("n", &total.to_string())]),
        };
        Report {
            head: head.into(),
            note: tr("One row for each time it became another value, with the line that did it. A line that gives it the same value again adds none.").into(),
            // Not a number somewhere: a graph of the rest would be of something else.
            graph: numbers.into_iter().collect::<Option<Vec<f64>>>().unwrap_or_default(),
            rows: h.history.values.iter().enumerate().map(row).collect(),
        }
    }
}

impl Workspace {
    /// The recorded values in a tab.
    pub(in crate::workspace) fn show_value_history(&mut self, model: &Entity<DebugModel>, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let d = model.read(cx);
        let Some(h) = d.histories.iter().find(|h| h.id == id) else { return };
        let title = trf("Values of {name}", &[("name", &h.name)]);
        let report = d.history_report(h);
        // Opened anew: a tab that was closed is gone from the strip while its view may still live.
        let page = self.open_report_page(title, "▤", report, 60., window, cx);
        model.update(cx, |d, _| {
            if let Some(h) = d.histories.iter_mut().find(|h| h.id == id) {
                h.page = Some(page.downgrade());
            }
        });
    }
}
