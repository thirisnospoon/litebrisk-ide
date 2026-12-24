//! The views of what the HTTP Client keeps running in Services: a WebSocket session, a mock
//! server, a load check, a link to the local site, the requests of a server that runs here, a
//! webhook receiver and a live page. Each is a [`NetTool`]; the rows and the
//! starting of them are in workspace/net_ui.rs.

pub mod live;
pub mod load;
pub mod mock;
pub mod requests;
pub mod tunnel;
pub mod webhook;
pub mod ws;

use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use futures::channel::mpsc;
use futures::{SinkExt as _, StreamExt as _};
use gpui::prelude::*;
use gpui::{div, px, App, Context, Entity, EventEmitter, Hsla, KeyDownEvent, Task, Window};
use http_client::body;
use std::path::PathBuf;

pub enum NetEvent {
    /// Open a file at a line (from 0).
    Open(PathBuf, usize),
    Status(String),
}

/// How a tool's row in Services looks.
pub struct State {
    pub glyph: &'static str,
    pub color: Hsla,
    pub detail: String,
}

pub trait NetTool: Render + EventEmitter<NetEvent> + Sized + 'static {
    fn title(&self) -> String;
    fn state(&self) -> State;
    fn running(&self) -> bool;
    fn stop(&mut self, cx: &mut Context<Self>);

    /// The text fields and read-only texts, for the keys the workspace hands to editors.
    fn fields(&self) -> Vec<Entity<Editor>>;

    /// A key while one of the fields has the focus; true when it is done.
    fn key(&mut self, _: &KeyDownEvent, _: &mut Window, _: &mut Context<Self>) -> bool {
        false
    }
}

/// `12:34:56.789` of milliseconds since the epoch, by the computer's clock.
pub fn clock(ms: u64) -> String {
    let local = (ms as i64 + platform::clock::local_offset_secs() * 1000).max(0) as u64;
    http_client::vars::iso_time(local)[11..23].to_string()
}

/// What threads tell a view, in order: they wait when the view falls behind, so a fast server
/// cannot fill the memory.
fn feed<T: Send + 'static>() -> (impl Fn(T) + Send + Sync + 'static, mpsc::Receiver<T>) {
    let (tx, rx) = mpsc::channel(256);
    // The view is gone when it does not go through.
    (move |v| drop(futures::executor::block_on(tx.clone().send(v))), rx)
}

/// Give what arrives to the view, all that is there at once.
fn listen<V: 'static, T: 'static>(rx: mpsc::Receiver<T>, cx: &mut Context<V>, take: impl Fn(&mut V, Vec<T>, &mut Context<V>) + 'static) -> Task<()> {
    let mut rx = rx.ready_chunks(256);
    cx.spawn(async move |this, cx| {
        while let Some(items) = rx.next().await {
            let taken = this.update(cx, |v, cx| {
                take(v, items, cx);
                cx.notify();
            });
            if taken.is_err() {
                break;
            }
        }
    })
}

/// A read-only text with the colors of files that end in `.ext`.
fn text_view<V: 'static>(text: &str, ext: &str, title: String, cx: &mut Context<V>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.set_language(syntax::Lang::from_path(std::path::Path::new(&format!("text.{ext}"))));
        e.show_gutter = true;
        e.buffer.read_only = true;
        e.title_override = Some(title);
        e
    })
}

/// How much of binary data is shown.
const MAX_HEX: usize = 64 << 10;

/// `00000010  48 65 6c 6c 6f …  Hello…`, 16 bytes a line.
fn hex_lines(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (i, row) in bytes[..bytes.len().min(MAX_HEX)].chunks(16).enumerate() {
        let hex: String = row.iter().map(|b| format!("{b:02x} ")).collect();
        let text: String = row.iter().map(|b| if b.is_ascii_graphic() || *b == b' ' { *b as char } else { '.' }).collect();
        out.push_str(&format!("{:08x}  {hex:<48} {text}\n", i * 16));
    }
    if bytes.len() > MAX_HEX {
        out.push_str(&format!("… {}\n", body::size(bytes.len())));
    }
    out
}

/// The first line of a text for a row, without control characters.
fn preview(text: &str) -> String {
    let t: String = text.trim_start().chars().take(300).map(|c| if c.is_control() { ' ' } else { c }).collect();
    crate::editor::secrets::masked_message(&t)
}

/// The bar above a tool: its state, then what it is about; the actions are added by the tool.
fn bar(state: State, about: String) -> gpui::Div {
    div()
        .flex_none()
        .h(ui_px(30.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .border_b_1()
        .border_color(Theme::divider())
        .child(div().flex_none().text_size(ui_px(12.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(state.color).child(state.detail))
        .child(div().flex_1().min_w_0().overflow_hidden().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(about))
}

/// An icon button of the bar.
fn action(id: &'static str, icon: &'static str, color: Hsla, tip: &'static str) -> gpui::Stateful<gpui::Div> {
    crate::ui_kit::header_action(id)
        .tooltip(move |_, cx: &mut App| cx.new(|_| crate::workspace::Tip(tip.into())).into())
        .child(crate::icons::ui_icon(icon, 13., color))
}

/// A row of a list of messages or requests.
fn list_row(id: (&'static str, usize), on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w_full()
        .h(ui_px(ROW_H))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .overflow_hidden()
        .whitespace_nowrap()
        .cursor_pointer()
        .text_size(ui_px(12.5))
        .when(on, |d| d.bg(Theme::selection_row()))
        .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
}

const ROW_H: f32 = 22.;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_of_bytes() {
        assert_eq!(hex_lines(b"Hello\0\xff world 123456"), "00000000  48 65 6c 6c 6f 00 ff 20 77 6f 72 6c 64 20 31 32  Hello.. world 12\n00000010  33 34 35 36                                      3456\n");
        assert_eq!(hex_lines(&[]), "");
        assert!(hex_lines(&vec![0; MAX_HEX + 1]).ends_with("… 64.0 KB\n"));
    }

    #[test]
    fn a_time_has_its_milliseconds() {
        let t = clock(1_700_000_000_123);
        assert!(t.len() == 12 && t.ends_with(".123") && t[3..5].bytes().all(|b| b.is_ascii_digit()), "{t}");
    }
}
