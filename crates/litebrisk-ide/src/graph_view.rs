//! A picture of things and their links in an editor tab: the tables of a database
//! (`workspace/db_diagram_ui.rs`), the files of a project (`workspace/project_map_ui.rs`).
//! The owner gives [`Data`] and answers [`GraphEvent`]s; everything about looking at the
//! picture is here: moving and zooming, the search, the list of what is shown, the
//! neighbours of one item, and the export. The `mermaid` crate lays it out, off the UI thread.

use crate::editor::Editor;
use crate::mermaid_view::{color, Layouter, Place, Texts};
use crate::theme::{ui_font, ui_px, ui_scale, Theme};
use crate::ui_kit::{self, OneLine};
use gpui::prelude::*;
use gpui::{
    canvas, div, point, px, size, uniform_list, App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollWheelEvent, Task, UniformListScrollHandle, Window,
};
use i18n::{tr, trf};
use mermaid::{BoxEdge, BoxGraph, BoxNode, BoxPicture, BoxRow, Error, Mark, Rect, Shape};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// More items than this are not all drawn at first: the ones with the most links are.
const FIRST_SHOWN: usize = 300;
/// With more than these, tables start with their keys only, and with their names only.
const ALL_ROWS: usize = 30;
const KEY_ROWS: usize = 100;
/// Longer lists open the panel to choose from at once.
const LONG_LIST: usize = 40;
const ZOOM: std::ops::RangeInclusive<f32> = 0.05..=4.;
/// Texts smaller than this on the screen are left out.
const MIN_TEXT: f32 = 4.5;
const SIDE_W: f32 = 220.;
const ROW_H: f32 = 24.;
/// The exported PNG's scale, and the most pixels and the longest side it may have.
const PNG_SCALE: f32 = 2.;
const PNG_PIXELS: f32 = 40e6;
const PNG_SIDE: f32 = 16_000.;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// Tells it from the others, also after the data was read again.
    pub id: String,
    pub title: String,
    /// The heading it stands under in the list, and its frame in the picture.
    pub group: String,
    pub rows: Vec<BoxRow>,
    pub alert: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub from: usize,
    pub to: usize,
    pub from_row: Option<usize>,
    pub to_row: Option<usize>,
    pub alert: bool,
    pub dotted: bool,
}

/// What the picture shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Data {
    pub items: Vec<Item>,
    pub links: Vec<Link>,
    /// Frames around the groups.
    pub frames: bool,
    /// The rows can be left out (columns of tables).
    pub detail: bool,
    /// Before the names an item links to, and of those that link to it, in the footer.
    pub uses: &'static str,
    pub used_by: &'static str,
    /// The footer when the mouse is on nothing.
    pub summary: String,
    /// Shown instead of a picture without items.
    pub empty: String,
}

/// A button of the owner in the toolbar.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub id: &'static str,
    pub label: &'static str,
    pub on: bool,
}

pub enum GraphEvent {
    /// The item with this id was chosen in the list.
    Select(String),
    /// A click on it in the picture. With Ctrl a click only selects.
    Click(String),
    /// A double click or Enter on it.
    Open(String),
    Tool(&'static str),
    Toast(String, bool),
}

/// How much of the rows is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Detail {
    All,
    Keys,
    Names,
}

/// A laid out picture and what its boxes and edges stand for.
struct Laid {
    picture: BoxPicture,
    /// The item of each node, the ends of each edge as nodes.
    items: Vec<usize>,
    ends: Vec<(usize, usize)>,
    /// Around each edge.
    edges: Vec<Rect>,
}

#[derive(Clone, Copy, Default)]
struct Camera {
    /// Where the picture's corner is, from that of the canvas.
    pan: (f32, f32),
    zoom: f32,
    /// The whole picture stays in view until the user moves it.
    fitted: bool,
    bounds: Bounds<Pixels>,
}

impl Camera {
    fn fit(&mut self, w: f32, h: f32) {
        let (vw, vh) = (f32::from(self.bounds.size.width), f32::from(self.bounds.size.height));
        self.zoom = (vw / w).min(vh / h).clamp(*ZOOM.start(), ui_scale());
        self.pan = (((vw - w * self.zoom) / 2.).max(0.), ((vh - h * self.zoom) / 2.).max(0.));
    }

    /// The picture's point under a point of the window.
    fn to_picture(self, p: Point<Pixels>) -> mermaid::Point {
        let at = p - self.bounds.origin;
        mermaid::Point { x: (f32::from(at.x) - self.pan.0) / self.zoom, y: (f32::from(at.y) - self.pan.1) / self.zoom }
    }

    /// Zooms and keeps what is at `at` (from the canvas' corner) where it is.
    fn zoom_at(&mut self, by: f32, at: (f32, f32)) {
        let zoom = (self.zoom * by).clamp(*ZOOM.start(), *ZOOM.end());
        let k = zoom / self.zoom;
        self.pan = (at.0 - (at.0 - self.pan.0) * k, at.1 - (at.1 - self.pan.1) * k);
        (self.zoom, self.fitted) = (zoom, false);
    }

    fn center(&mut self, r: &Rect) {
        self.zoom = self.zoom.max(0.8 * ui_scale());
        self.fitted = false;
        let middle = (r.x + r.w / 2., r.y + r.h / 2.);
        self.pan = (f32::from(self.bounds.size.width) / 2. - middle.0 * self.zoom, f32::from(self.bounds.size.height) / 2. - middle.1 * self.zoom);
    }
}

struct Drag {
    from: Point<Pixels>,
    pan: (f32, f32),
    moved: bool,
    clicks: usize,
}

/// A line of the list on the left.
#[derive(Clone)]
enum SideRow {
    Group(String),
    Item(usize),
}

pub struct GraphView {
    pub title: String,
    /// Where the export dialog starts.
    dir: PathBuf,
    focus: FocusHandle,
    data: Arc<Data>,
    tools: Vec<Tool>,
    /// What the picture is of, in the toolbar.
    place: String,
    /// The data is being read.
    busy: bool,
    hidden: BTreeSet<String>,
    /// Only this item and what it is linked with.
    around: Option<String>,
    detail: Detail,
    laid: Option<Arc<Laid>>,
    texts: Rc<Texts>,
    error: Option<String>,
    /// The layout under way; a newer one replaces it.
    work: Option<Task<()>>,
    exporting: bool,
    camera: Rc<Cell<Camera>>,
    hover: Option<usize>,
    mouse: Point<Pixels>,
    selected: Option<String>,
    drag: Option<Drag>,
    #[cfg(feature = "smoke")]
    painted: Rc<Cell<std::time::Duration>>,
    search: Entity<Editor>,
    /// The search in lower case, the items it finds, and the one shown last.
    query: String,
    found: Vec<usize>,
    found_at: Option<usize>,
    side: bool,
    side_rows: Vec<SideRow>,
    side_scroll: UniformListScrollHandle,
}

impl EventEmitter<GraphEvent> for GraphView {}

impl Focusable for GraphView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The names of `items`, a few of them.
fn names(data: &Data, items: &BTreeSet<usize>) -> String {
    const MOST: usize = 12;
    let mut s = items.iter().take(MOST).map(|&i| data.items[i].title.as_str()).collect::<Vec<_>>().join(", ");
    if items.len() > MOST {
        s.push_str(&format!(" +{}", items.len() - MOST));
    }
    s
}

fn tip(t: &'static str) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    move |_, cx| cx.new(|_| crate::workspace::Tip(t.into())).into()
}

fn css(c: gpui::Hsla) -> String {
    let c = gpui::Rgba::from(c);
    let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b))
}

fn around(r: &[mermaid::Point]) -> Rect {
    let (mut a, mut b) = ((f32::INFINITY, f32::INFINITY), (f32::NEG_INFINITY, f32::NEG_INFINITY));
    for p in r {
        a = (a.0.min(p.x), a.1.min(p.y));
        b = (b.0.max(p.x), b.1.max(p.y));
    }
    Rect { x: a.0, y: a.1, w: b.0 - a.0, h: b.1 - a.1 }
}

fn touch(a: &Rect, b: &Rect) -> bool {
    a.x <= b.right() && b.x <= a.right() && a.y <= b.bottom() && b.y <= a.bottom()
}

/// The graph of the items that are `shown`, with the item of each node and the ends of the edges.
fn graph(data: &Data, shown: &[bool], detail: Detail) -> (BoxGraph, Vec<usize>, Vec<(usize, usize)>) {
    let items: Vec<usize> = (0..data.items.len()).filter(|&i| shown[i]).collect();
    let mut node_of = vec![usize::MAX; data.items.len()];
    items.iter().enumerate().for_each(|(n, &i)| node_of[i] = n);
    let mut linked: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); data.items.len()];
    for l in &data.links {
        linked[l.from].extend(l.from_row);
        linked[l.to].extend(l.to_row);
    }
    // The rows left, and where each went.
    let rows: Vec<Vec<usize>> = items
        .iter()
        .map(|&i| {
            let keep = |r: &usize| match detail {
                Detail::All => true,
                Detail::Keys => data.items[i].rows[*r].mark != Mark::None || linked[i].contains(r),
                Detail::Names => false,
            };
            (0..data.items[i].rows.len()).filter(keep).collect()
        })
        .collect();
    let mut groups: Vec<String> = Vec::new();
    let nodes = items
        .iter()
        .zip(&rows)
        .map(|(&i, rows)| {
            let item = &data.items[i];
            let group = (data.frames && !item.group.is_empty()).then(|| {
                groups.iter().rposition(|g| *g == item.group).unwrap_or_else(|| {
                    groups.push(item.group.clone());
                    groups.len() - 1
                })
            });
            BoxNode { title: item.title.clone(), rows: rows.iter().map(|&r| item.rows[r].clone()).collect(), group, alert: item.alert }
        })
        .collect();
    let (mut edges, mut ends) = (Vec::new(), Vec::new());
    for l in data.links.iter().filter(|l| shown[l.from] && shown[l.to]) {
        let (from, to) = (node_of[l.from], node_of[l.to]);
        let row = |n: usize, r: Option<usize>| r.and_then(|r| rows[n].binary_search(&r).ok());
        let e = BoxEdge { from, to, from_row: row(from, l.from_row), to_row: row(to, l.to_row), alert: l.alert, dotted: l.dotted };
        // Two keys to the same table look the same without their columns.
        if !edges.contains(&e) {
            edges.push(e);
            ends.push((from, to));
        }
    }
    (BoxGraph { nodes, groups, edges }, items, ends)
}

/// The ids to leave out at first: all but the most linked ones.
fn too_many(data: &Data) -> BTreeSet<String> {
    if data.items.len() <= FIRST_SHOWN {
        return BTreeSet::new();
    }
    let mut degree = vec![0usize; data.items.len()];
    for l in &data.links {
        degree[l.from] += 1;
        degree[l.to] += 1;
    }
    let mut order: Vec<usize> = (0..data.items.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(degree[i]), i));
    order[FIRST_SHOWN..].iter().map(|&i| data.items[i].id.clone()).collect()
}

impl GraphView {
    pub fn new(title: String, dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            let mut e = Editor::scratch("", cx);
            e.buffer.auto_pairs = false;
            e.is_field = true;
            e
        });
        cx.observe(&search, |this: &mut Self, e, cx| {
            let query = e.read(cx).text_string().trim().to_lowercase();
            if query != this.query {
                this.query = query;
                this.find();
                this.side_rows();
                cx.notify();
            }
        })
        .detach();
        Self {
            title,
            dir,
            focus: cx.focus_handle(),
            data: Arc::default(),
            tools: Vec::new(),
            place: String::new(),
            busy: true,
            hidden: BTreeSet::new(),
            around: None,
            detail: Detail::All,
            laid: None,
            texts: Rc::default(),
            error: None,
            work: None,
            exporting: false,
            camera: Rc::new(Cell::new(Camera { zoom: 1., fitted: true, ..Default::default() })),
            hover: None,
            mouse: Point::default(),
            selected: None,
            drag: None,
            #[cfg(feature = "smoke")]
            painted: Rc::default(),
            search,
            query: String::new(),
            found: Vec::new(),
            found_at: None,
            side: false,
            side_rows: Vec::new(),
            side_scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn search_field(&self) -> &Entity<Editor> {
        &self.search
    }

    pub fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.busy != busy {
            self.busy = busy;
            cx.notify();
        }
    }

    pub fn set_tools(&mut self, place: String, tools: Vec<Tool>, cx: &mut Context<Self>) {
        (self.place, self.tools) = (place, tools);
        cx.notify();
    }

    /// New content. `fresh`: another picture, whole and fitted, not the same one after a change.
    pub fn set_data(&mut self, data: Data, fresh: bool, cx: &mut Context<Self>) {
        self.busy = false;
        if !fresh && *self.data == data && self.error.is_none() {
            return cx.notify();
        }
        self.data = Arc::new(data);
        self.hover = None;
        if fresh {
            self.hidden = too_many(&self.data);
            self.around = None;
            self.detail = match self.data.items.len() {
                n if n <= ALL_ROWS => Detail::All,
                n if n <= KEY_ROWS => Detail::Keys,
                _ => Detail::Names,
            };
            self.side = self.data.items.len() > LONG_LIST;
            self.laid = None;
            self.refit();
        }
        self.find();
        self.side_rows();
        self.relayout(cx);
    }

    /// Selects an item, and shows only it and its neighbours with `alone`.
    pub fn show_item(&mut self, id: &str, alone: bool, cx: &mut Context<Self>) {
        let Some(i) = self.data.items.iter().position(|i| i.id == id) else { return };
        self.selected = Some(id.to_string());
        if alone {
            self.around = Some(id.to_string());
            self.detail = Detail::All;
            self.refit();
            self.relayout(cx);
        } else {
            self.center(i, cx);
        }
    }

    fn refit(&self) {
        self.camera.set(Camera { fitted: true, ..self.camera.get() });
    }

    fn index(&self, id: &Option<String>) -> Option<usize> {
        let id = id.as_ref()?;
        self.data.items.iter().position(|i| i.id == *id)
    }

    /// Which items the picture has.
    fn shown(&self) -> Vec<bool> {
        if let Some(a) = self.index(&self.around) {
            let mut shown = vec![false; self.data.items.len()];
            shown[a] = true;
            for l in &self.data.links {
                if l.from == a || l.to == a {
                    (shown[l.from], shown[l.to]) = (true, true);
                }
            }
            return shown;
        }
        self.data.items.iter().map(|i| !self.hidden.contains(&i.id)).collect()
    }

    fn relayout(&mut self, cx: &mut Context<Self>) {
        self.hover = None;
        let shown = self.shown();
        if !shown.contains(&true) {
            (self.laid, self.work, self.error) = (None, None, None);
            return cx.notify();
        }
        let data = self.data.clone();
        let detail = if data.detail { self.detail } else { Detail::All };
        let fonts = cx.text_system().clone();
        let task = cx.background_executor().spawn(async move {
            let (g, items, ends) = graph(&data, &shown, detail);
            let picture = Layouter::new(fonts).boxes(&g)?;
            let edges = picture.routes.iter().map(|r| around(r)).collect();
            Ok::<_, Error>(Laid { picture, items, ends, edges })
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let laid = task.await;
            let _ = this.update(cx, |v, cx| {
                v.work = None;
                match laid {
                    Ok(l) => {
                        v.keep_place(&l);
                        v.texts = Rc::default();
                        (v.laid, v.error) = (Some(Arc::new(l)), None);
                    }
                    Err(Error::TooBig) => {
                        (v.laid, v.side) = (None, true);
                        v.error = Some(tr("Too much to draw at once: choose less in the list on the left").into());
                    }
                    Err(e) => (v.laid, v.error) = (None, Some(format!("{e:?}"))),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The selected item stays where it was on the screen.
    fn keep_place(&self, new: &Laid) {
        let mut c = self.camera.get();
        let (Some(old), Some(i), false) = (&self.laid, self.index(&self.selected), c.fitted) else { return };
        let at = |l: &Laid| l.items.iter().position(|&x| x == i).map(|n| l.picture.nodes[n]);
        if let (Some(a), Some(b)) = (at(old), at(new)) {
            c.pan = (c.pan.0 + (a.x - b.x) * c.zoom, c.pan.1 + (a.y - b.y) * c.zoom);
            self.camera.set(c);
        }
    }

    fn center(&mut self, item: usize, cx: &mut Context<Self>) {
        self.selected = Some(self.data.items[item].id.clone());
        let node = |v: &Self| v.laid.as_ref().and_then(|l| l.items.iter().position(|&i| i == item).map(|n| l.picture.nodes[n]));
        if let Some(r) = node(self) {
            let mut c = self.camera.get();
            c.center(&r);
            self.camera.set(c);
        }
        cx.notify();
    }

    // --- Search and list -----------------------------------------------------------------

    fn matches(&self, i: usize) -> bool {
        let item = &self.data.items[i];
        [&item.title, &item.id].into_iter().chain(item.rows.iter().map(|r| &r.text)).any(|t| t.to_lowercase().contains(&self.query))
    }

    fn find(&mut self) {
        self.found_at = None;
        self.found = if self.query.is_empty() { Vec::new() } else { (0..self.data.items.len()).filter(|&i| self.matches(i)).collect() };
    }

    fn side_rows(&mut self) {
        self.side_rows.clear();
        let all = self.query.is_empty();
        let mut order: Vec<usize> = if all { (0..self.data.items.len()).collect() } else { self.found.clone() };
        order.sort_by(|&a, &b| self.data.items[a].group.cmp(&self.data.items[b].group));
        let mut group = None;
        for i in order {
            let g = &self.data.items[i].group;
            if group != Some(g) && !g.is_empty() {
                self.side_rows.push(SideRow::Group(g.clone()));
            }
            group = Some(g);
            self.side_rows.push(SideRow::Item(i));
        }
    }

    /// Enter in the search: the next match, in the middle.
    fn next_match(&mut self, back: bool, cx: &mut Context<Self>) {
        let shown = self.shown();
        let seen: Vec<usize> = self.found.iter().copied().filter(|&i| shown[i]).collect();
        if seen.is_empty() {
            // Found only among what is not drawn: the first of them joins the picture.
            if let Some(&i) = self.found.first() {
                self.show_hidden(i, cx);
            }
            return;
        }
        let n = seen.len();
        let at = match self.found_at.and_then(|f| seen.iter().position(|&s| s == f)) {
            Some(p) => (p + if back { n - 1 } else { 1 }) % n,
            None => 0,
        };
        self.found_at = Some(seen[at]);
        self.center(seen[at], cx);
    }

    fn show_hidden(&mut self, i: usize, cx: &mut Context<Self>) {
        let id = self.data.items[i].id.clone();
        self.hidden.remove(&id);
        self.around = None;
        self.selected = Some(id);
        self.refit();
        self.relayout(cx);
    }

    /// Shows or hides items; a list with a search changes only what it shows.
    fn set_shown(&mut self, items: Vec<usize>, on: bool, cx: &mut Context<Self>) {
        for i in items {
            let id = &self.data.items[i].id;
            if on {
                self.hidden.remove(id);
            } else {
                self.hidden.insert(id.clone());
            }
        }
        self.around = None;
        self.relayout(cx);
    }

    fn listed(&self, group: Option<&str>) -> Vec<usize> {
        let of = |r: &SideRow| match r {
            SideRow::Item(i) => Some(*i),
            SideRow::Group(_) => None,
        };
        self.side_rows.iter().filter_map(of).filter(|&i| group.is_none_or(|g| self.data.items[i].group == g)).collect()
    }

    fn toggle_around(&mut self, cx: &mut Context<Self>) {
        if self.around.is_none() && self.selected.is_none() {
            return;
        }
        self.around = if self.around.is_some() { None } else { self.selected.clone() };
        self.refit();
        self.relayout(cx);
    }

    // --- Mouse and keyboard ----------------------------------------------------------------

    fn node_at(&self, p: Point<Pixels>) -> Option<usize> {
        let l = self.laid.as_ref()?;
        let c = self.camera.get();
        if !c.bounds.contains(&p) {
            return None;
        }
        let p = c.to_picture(p);
        l.picture.nodes.iter().position(|r| p.x >= r.x && p.x <= r.right() && p.y >= r.y && p.y <= r.bottom())
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        self.drag = Some(Drag { from: e.position, pan: self.camera.get().pan, moved: false, clicks: e.click_count });
        cx.notify();
    }

    /// A click, unless the mouse dragged the picture.
    fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(d) = self.drag.take().filter(|d| !d.moved) else { return };
        let item = self.node_at(e.position).and_then(|n| self.laid.as_ref().map(|l| l.items[n]));
        self.selected = item.map(|i| self.data.items[i].id.clone());
        if let Some(id) = self.selected.clone().filter(|_| !e.modifiers.control) {
            cx.emit(if d.clicks >= 2 { GraphEvent::Open(id) } else { GraphEvent::Click(id) });
        }
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        self.mouse = e.position;
        if e.pressed_button.is_none() {
            self.drag = None;
        }
        if let Some(d) = &mut self.drag {
            let by = e.position - d.from;
            d.moved |= f32::from(by.x).abs() + f32::from(by.y).abs() > 3.;
            if d.moved {
                let mut c = self.camera.get();
                (c.pan, c.fitted) = ((d.pan.0 + f32::from(by.x), d.pan.1 + f32::from(by.y)), false);
                self.camera.set(c);
                cx.notify();
            }
            return;
        }
        let hover = self.node_at(e.position);
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn wheel(&mut self, e: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let mut c = self.camera.get();
        match e.delta {
            // Two fingers on a touchpad move the picture; with Ctrl (a pinch) they zoom.
            ScrollDelta::Pixels(d) if !e.modifiers.control => {
                c.pan = (c.pan.0 + f32::from(d.x), c.pan.1 + f32::from(d.y));
                c.fitted = false;
            }
            ScrollDelta::Lines(d) if e.modifiers.shift => {
                c.pan.0 += (d.x + d.y) * 40.;
                c.fitted = false;
            }
            d => {
                let y = f32::from(d.pixel_delta(px(40.)).y);
                let at = e.position - c.bounds.origin;
                c.zoom_at((y / 400.).clamp(-0.7, 0.7).exp(), (f32::from(at.x), f32::from(at.y)));
            }
        }
        self.camera.set(c);
        self.hover = self.node_at(e.position);
        cx.notify();
    }

    fn zoom(&mut self, by: f32, cx: &mut Context<Self>) {
        let mut c = self.camera.get();
        c.zoom_at(by, (f32::from(c.bounds.size.width) / 2., f32::from(c.bounds.size.height) / 2.));
        self.camera.set(c);
        cx.notify();
    }

    fn pan(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let mut c = self.camera.get();
        (c.pan, c.fitted) = ((c.pan.0 + x, c.pan.1 + y), false);
        self.camera.set(c);
        cx.notify();
    }

    /// A key while the picture or its search has the focus.
    pub fn key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
            return false;
        }
        if self.search.read(cx).focus_handle(cx).is_focused(window) {
            match k.key.as_str() {
                "enter" => self.next_match(k.modifiers.shift, cx),
                "escape" => window.focus(&self.focus),
                _ => return false,
            }
            return true;
        }
        if !self.focus.is_focused(window) {
            return false;
        }
        match k.key.as_str() {
            "left" => self.pan(60., 0., cx),
            "right" => self.pan(-60., 0., cx),
            "up" => self.pan(0., 60., cx),
            "down" => self.pan(0., -60., cx),
            "+" | "=" => self.zoom(1.25, cx),
            "-" => self.zoom(0.8, cx),
            "0" => {
                self.refit();
                cx.notify();
            }
            "enter" => match &self.selected {
                Some(id) => cx.emit(GraphEvent::Open(id.clone())),
                None => return false,
            },
            "escape" if self.around.is_some() => self.toggle_around(cx),
            "escape" if self.selected.is_some() => {
                self.selected = None;
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    // --- Export --------------------------------------------------------------------------

    /// Writes what the picture shows now, whole, to a file the user chooses.
    fn export(&mut self, png: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(laid) = self.laid.clone().filter(|_| !self.exporting) else { return };
        let stem: String = self.title.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '-' } else { c }).collect();
        let rx = cx.prompt_for_new_path(&self.dir, Some(&format!("{stem}.{}", if png { "png" } else { "svg" })));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(to))) = rx.await else { return };
            let _ = this.update(cx, |v, cx| v.write(laid, to, png, cx));
        })
        .detach();
    }

    fn write(&mut self, laid: Arc<Laid>, to: PathBuf, png: bool, cx: &mut Context<Self>) {
        self.exporting = true;
        cx.notify();
        let renderer = cx.svg_renderer();
        let file = to.clone();
        let work = cx.background_executor().spawn(async move {
            let (w, h) = (laid.picture.width, laid.picture.height);
            let scale = if png { PNG_SCALE.min((PNG_PIXELS / (w * h)).sqrt()).min(PNG_SIDE / w.max(h)) } else { 1. };
            let svg = mermaid::svg(&laid.picture.diagram(), scale, &|ink| css(color(ink)), ui_font());
            let bytes = if png {
                let picture = gpui::Image::from_bytes(gpui::ImageFormat::Svg, svg.into_bytes());
                png_file(&*picture.to_image_data(renderer).map_err(|e| e.to_string())?)?
            } else {
                svg.into_bytes()
            };
            platform::fs::write_atomic(&file, &bytes).map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |v, cx| {
                v.exporting = false;
                cx.emit(match done {
                    Ok(()) => GraphEvent::Toast(trf("Picture saved to {file}", &[("file", &to.display().to_string())]), false),
                    Err(e) => GraphEvent::Toast(trf("Cannot save the picture: {error}", &[("error", &e)]), true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    // --- Drawing ---------------------------------------------------------------------------

    fn render_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.laid.is_some();
        let percent = format!("{}%", (self.camera.get().zoom / ui_scale() * 100.).round());
        let detail = |id: &'static str, label: &'static str, d: Detail, cx: &mut Context<Self>| {
            ui_kit::chip(id, label.into(), self.detail == d, false).on_click(cx.listener(move |v, _, _, cx| {
                v.detail = d;
                v.relayout(cx);
            }))
        };
        let focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(6.))
            .border_b_1()
            .border_color(Theme::divider())
            .text_size(ui_px(12.5))
            .child(
                ui_kit::icon_button("graph-side", "list-todo", true)
                    .when(self.side, |d| d.bg(Theme::selection_row()))
                    .tooltip(tip(tr("Choose what is shown")))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.side = !v.side;
                        cx.notify();
                    })),
            )
            .child(div().w(ui_px(170.)).child(ui_kit::editor_field(&self.search, tr("Search"), focused, !self.query.is_empty() && self.found.is_empty(), 28., cx)))
            .children(self.tools.iter().map(|t| {
                let id = t.id;
                ui_kit::chip(id, t.label.into(), t.on, false).on_click(cx.listener(move |_, _, _, cx| cx.emit(GraphEvent::Tool(id))))
            }))
            .when(!self.place.is_empty(), |d| d.child(div().max_w(px(260.)).one_line().text_color(Theme::text_muted()).child(self.place.clone())))
            .when(self.data.detail, |d| {
                d.child(detail("graph-all", tr("All columns"), Detail::All, cx))
                    .child(detail("graph-keys", tr("Keys"), Detail::Keys, cx))
                    .child(detail("graph-names", tr("Names"), Detail::Names, cx))
            })
            .child(
                // Greyed, not hidden, without a selection: a click on an item must not move the toolbar.
                ui_kit::chip("graph-around", tr("Neighbours only").into(), self.around.is_some(), false)
                    .when(self.around.is_none() && self.selected.is_none(), |d| d.text_color(Theme::text_dim()))
                    .tooltip(tip(tr("Only the selected item and what it is linked with")))
                    .on_click(cx.listener(|v, _, _, cx| v.toggle_around(cx))),
            )
            .child(div().flex_1())
            .child(ui_kit::icon_button("graph-out", "minus", ready).tooltip(tip(tr("Zoom out (-)"))).on_click(cx.listener(|v, _, _, cx| v.zoom(0.8, cx))))
            .child(
                ui_kit::chip("graph-fit", percent, false, false).min_w(ui_px(56.)).justify_center().tooltip(tip(tr("Fit the whole picture (0)"))).on_click(cx.listener(|v, _, _, cx| {
                    v.refit();
                    cx.notify();
                })),
            )
            .child(ui_kit::icon_button("graph-in", "plus", ready).tooltip(tip(tr("Zoom in (+)"))).on_click(cx.listener(|v, _, _, cx| v.zoom(1.25, cx))))
            .child(ui_kit::button("graph-png", "PNG", ready && !self.exporting, false).tooltip(tip(tr("Save as PNG…"))).on_click(cx.listener(|v, _, w, cx| v.export(true, w, cx))))
            .child(ui_kit::button("graph-svg", "SVG", ready && !self.exporting, false).tooltip(tip(tr("Save as SVG…"))).on_click(cx.listener(|v, _, w, cx| v.export(false, w, cx))))
    }

    fn render_side(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let all = |id: &'static str, label: &'static str, on: bool, cx: &mut Context<Self>| {
            div().id(id).cursor_pointer().text_color(Theme::accent()).child(label).on_click(cx.listener(move |v, _, _, cx| v.set_shown(v.listed(None), on, cx)))
        };
        let shown = self.shown().iter().filter(|s| **s).count();
        let list = uniform_list(
            "graph-side",
            self.side_rows.len(),
            cx.processor(|v, range: std::ops::Range<usize>, _, cx| {
                let shown = v.shown();
                range
                    .filter_map(|ix| v.side_rows.get(ix).cloned().map(|r| (ix, r)))
                    .map(|(ix, row)| {
                        let (on, label, item) = match &row {
                            SideRow::Group(g) => (v.listed(Some(g)).iter().all(|&i| shown[i]), g.clone(), None),
                            SideRow::Item(i) => (shown[*i], v.data.items[*i].title.clone(), Some(*i)),
                        };
                        let chosen = item.is_some_and(|i| Some(&v.data.items[i].id) == v.selected.as_ref());
                        div()
                            .id(("graph-row", ix))
                            .h(ui_px(ROW_H))
                            .pl(px(if item.is_some() { 20. } else { 8. }))
                            .pr(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .cursor_pointer()
                            .when(chosen, |d| d.bg(Theme::selection_row()))
                            .when(!chosen, |d| d.hover(|s| s.bg(Theme::hover_row())))
                            .child(ui_kit::checkbox(("graph-check", ix), on, false, "", "").flex_none().on_click(cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                let items = match v.side_rows.get(ix) {
                                    Some(SideRow::Group(g)) => v.listed(Some(g)),
                                    Some(SideRow::Item(i)) => vec![*i],
                                    None => return,
                                };
                                v.set_shown(items, !on, cx);
                            })))
                            .child(div().flex_1().min_w_0().one_line().when(item.is_none(), |d| d.text_color(Theme::text_muted())).child(label))
                            .on_click(cx.listener(move |v, _, window, cx| {
                                if let Some(i) = item {
                                    window.focus(&v.focus);
                                    if v.shown()[i] {
                                        v.center(i, cx);
                                    } else {
                                        v.show_hidden(i, cx);
                                    }
                                    cx.emit(GraphEvent::Select(v.data.items[i].id.clone()));
                                }
                            }))
                    })
                    .collect()
            }),
        )
        .track_scroll(self.side_scroll.clone())
        .flex_1();
        div()
            .w(ui_px(SIDE_W))
            .flex_none()
            .min_h_0()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(Theme::divider())
            .text_size(ui_px(12.5))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(10.))
                    .px(px(8.))
                    .py(px(5.))
                    .child(div().flex_1().text_color(Theme::text_muted()).child(trf("{n} of {all}", &[("n", &shown.to_string()), ("all", &self.data.items.len().to_string())])))
                    .child(all("graph-check-all", tr("All"), true, cx))
                    .child(all("graph-check-none", tr("None"), false, cx)),
            )
            .child(list)
    }

    /// What the item under the mouse, else the selected one, is linked with; or the summary.
    fn footer(&self) -> String {
        let on = self.hover.zip(self.laid.as_ref()).map(|(n, l)| l.items[n]).or_else(|| self.index(&self.selected));
        let Some(i) = on else {
            return match self.hidden.len() {
                0 => self.data.summary.clone(),
                n if self.around.is_none() => format!("{} · {}", self.data.summary, trf("{n} not shown", &[("n", &n.to_string())])),
                _ => self.data.summary.clone(),
            };
        };
        let (mut to, mut by) = (BTreeSet::new(), BTreeSet::new());
        for l in &self.data.links {
            if l.from == i {
                to.insert(l.to);
            }
            if l.to == i {
                by.insert(l.from);
            }
        }
        let mut s = self.data.items[i].id.replace('\0', ".");
        for (label, items) in [(self.data.uses, to), (self.data.used_by, by)] {
            if !items.is_empty() {
                s.push_str(&format!(" · {label} {}", names(&self.data, &items)));
            }
        }
        s
    }

    fn render_picture(&self, laid: Arc<Laid>) -> impl IntoElement {
        let (camera, for_paint) = (self.camera.clone(), self.camera.clone());
        let (w, h) = (laid.picture.width, laid.picture.height);
        let selected = self.index(&self.selected).and_then(|i| laid.items.iter().position(|&x| x == i));
        let found: Vec<usize> = (0..laid.items.len()).filter(|&n| self.found.binary_search(&laid.items[n]).is_ok()).collect();
        let on = self.hover.or(selected);
        let texts = self.texts.clone();
        #[cfg(feature = "smoke")]
        let painted = self.painted.clone();
        canvas(
            move |bounds, window, _| {
                let mut c = camera.get();
                c.bounds = bounds;
                if c.fitted {
                    let before = c.zoom;
                    c.fit(w, h);
                    if c.zoom != before {
                        // The toolbar shows the zoom.
                        window.on_next_frame(|window, _| window.refresh());
                    }
                }
                camera.set(c);
            },
            move |bounds, _, window, cx| {
                #[cfg(feature = "smoke")]
                let started = std::time::Instant::now();
                let c = for_paint.get();
                let origin = bounds.origin + point(px(c.pan.0), px(c.pan.1));
                let (a, b) = (c.to_picture(bounds.origin), c.to_picture(bounds.bottom_right()));
                let view = Rect { x: a.x, y: a.y, w: b.x - a.x, h: b.y - a.y };
                let place = |fade: f32| Place { origin, scale: c.zoom, fade, texts: Some(&texts) };
                let draw = |shapes: &[Shape], fade: f32, window: &mut Window, cx: &mut App| {
                    for s in shapes {
                        if !matches!(s, Shape::Text { size, .. } if size * c.zoom < MIN_TEXT) {
                            place(fade).paint(s, window, cx);
                        }
                    }
                };
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    let p = &laid.picture;
                    // Within a layer paths lie over boxes and texts over both, as in the picture.
                    window.paint_layer(bounds, |window| draw(&p.group_shapes, 1., window, cx));
                    let lit = |e: usize| on.is_none_or(|n| laid.ends[e].0 == n || laid.ends[e].1 == n);
                    // From far away hundreds of lines would hide the boxes.
                    let plain = if on.is_some() { 1. } else { (c.zoom * 1.5).clamp(0.35, 1.) };
                    // What the mouse is on lies over the rest.
                    for pass in [false, true] {
                        window.paint_layer(bounds, |window| {
                            for e in (0..p.edge_shapes.len()).filter(|&e| lit(e) == pass && touch(&laid.edges[e], &view)) {
                                draw(&p.edge_shapes[e], if pass { plain } else { 0.2 }, window, cx);
                            }
                        });
                    }
                    let near: Option<BTreeSet<usize>> = on.map(|n| laid.ends.iter().filter(|e| e.0 == n || e.1 == n).flat_map(|e| [e.0, e.1]).chain([n]).collect());
                    window.paint_layer(bounds, |window| {
                        for (n, shapes) in p.node_shapes.iter().enumerate().filter(|(n, _)| touch(&p.nodes[*n], &view)) {
                            draw(shapes, if near.as_ref().is_none_or(|s| s.contains(&n)) { 1. } else { 0.3 }, window, cx);
                        }
                    });
                    let mut ring = |n: usize, color: gpui::Hsla| {
                        let r = p.nodes[n];
                        let at = place(1.).at(mermaid::Point { x: r.x, y: r.y }) - point(px(3.), px(3.));
                        let bounds = Bounds::new(at, size(px(r.w * c.zoom + 6.), px(r.h * c.zoom + 6.)));
                        window.paint_quad(gpui::quad(bounds, px(5. * c.zoom + 3.), gpui::transparent_black(), px(2.), color, gpui::BorderStyle::Solid));
                    };
                    found.iter().for_each(|&n| ring(n, Theme::warning()));
                    if let Some(n) = selected {
                        ring(n, Theme::accent());
                    }
                });
                #[cfg(feature = "smoke")]
                painted.set(started.elapsed());
            },
        )
        .size_full()
    }
}

fn png_file(picture: &gpui::RenderImage) -> Result<Vec<u8>, String> {
    let size = picture.size(0);
    let bytes = picture.as_bytes(0).ok_or("no picture")?;
    // It is opaque, and its bytes are blue, green, red, alpha.
    let rgb = bytes.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]).collect();
    let image = image::RgbImage::from_raw(size.width.0 as u32, size.height.0 as u32, rgb).ok_or("no picture")?;
    crate::code_picture::png(&image)
}

impl Render for GraphView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = match (&self.laid, &self.error) {
            (Some(_), _) => None,
            (None, Some(e)) => Some(e.clone()),
            _ if self.busy || self.work.is_some() => Some(tr("Loading…").into()),
            _ if self.data.items.is_empty() => Some(self.data.empty.clone()),
            _ => Some(tr("Nothing is chosen in the list on the left").into()),
        };
        // Far away the names are too small to read: the one under the mouse is written next to it.
        let c = self.camera.get();
        let name = self.hover.filter(|_| c.zoom * 13. < 9.).zip(self.laid.as_ref()).map(|(n, l)| self.data.items[l.items[n]].title.clone());
        let at = self.mouse - c.bounds.origin;
        let picture = div()
            .id("graph-canvas")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .when(self.hover.is_some(), |d| d.cursor_pointer())
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(|v, e, _, cx| v.mouse_move(e, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, e, _, cx| v.mouse_up(e, cx)))
            .on_mouse_up(MouseButton::Middle, cx.listener(|v, _, _, _| v.drag = None))
            .on_hover(cx.listener(|v, inside: &bool, _, cx| {
                if !inside && v.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .on_scroll_wheel(cx.listener(|v, e, _, cx| v.wheel(e, cx)))
            .when_some(self.laid.clone(), |d, l| d.child(self.render_picture(l)))
            .when_some(message, |d, m| {
                d.child(div().size_full().p(px(24.)).flex().items_center().justify_center().text_size(ui_px(13.)).text_color(Theme::text_muted()).child(m))
            })
            .when_some(name, |d, n| {
                d.child(
                    ui_kit::floating(div().absolute().left(at.x + px(14.)).top(at.y + px(10.)))
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::border())
                        .px(px(8.))
                        .py(px(3.))
                        .whitespace_nowrap()
                        .text_size(ui_px(12.5))
                        .child(n),
                )
            });
        div()
            .id("graph-view")
            .key_context("GraphView")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .text_color(Theme::text())
            .font_family(ui_font())
            .child(self.render_bar(window, cx))
            .child(div().flex_1().min_h_0().flex().when(self.side, |d| d.child(self.render_side(cx))).child(picture))
            .child(
                div()
                    .flex_none()
                    .px(px(12.))
                    .py(px(4.))
                    .border_t_1()
                    .border_color(Theme::divider())
                    .one_line()
                    .text_size(ui_px(12.))
                    .text_color(Theme::text_muted())
                    .child(if self.busy && self.laid.is_some() { tr("Loading…").into() } else { self.footer() }),
            )
    }
}

#[cfg(feature = "smoke")]
impl GraphView {
    /// The titles in the picture and the number of its edges, once it is laid out.
    pub fn drawn_for_smoke(&self) -> Option<(Vec<String>, usize)> {
        let l = self.laid.as_ref().filter(|_| self.work.is_none() && !self.busy)?;
        Some((l.items.iter().map(|&i| self.data.items[i].title.clone()).collect(), l.ends.len()))
    }

    pub fn alerts_for_smoke(&self) -> Vec<String> {
        self.data.items.iter().filter(|i| i.alert).map(|i| i.title.clone()).collect()
    }

    /// The middle of an item in the window, in its pixels.
    pub fn point_for_smoke(&self, title: &str) -> Option<(f32, f32)> {
        let l = self.laid.as_ref()?;
        let r = l.picture.nodes[l.items.iter().position(|&i| self.data.items[i].title == title)?];
        let c = self.camera.get();
        let at = |p: f32, o: Pixels, pan: f32| f32::from(o) + pan + p * c.zoom;
        Some((at(r.x + r.w / 2., c.bounds.origin.x, c.pan.0), at(r.y + r.h / 2., c.bounds.origin.y, c.pan.1)))
    }

    pub fn state_for_smoke(&self) -> (f32, (f32, f32), Option<String>, String) {
        let c = self.camera.get();
        (c.zoom, c.pan, self.selected.clone(), self.footer())
    }

    pub fn toggle_around_for_smoke(&mut self, cx: &mut Context<Self>) {
        self.toggle_around(cx);
    }

    pub fn write_for_smoke(&mut self, to: PathBuf, png: bool, cx: &mut Context<Self>) {
        if let Some(l) = self.laid.clone() {
            self.write(l, to, png, cx);
        }
    }

    /// How long the last frame took to paint.
    pub fn painted_for_smoke(&self) -> std::time::Duration {
        self.painted.get()
    }

    pub fn exporting_for_smoke(&self) -> bool {
        self.exporting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str, mark: Mark) -> BoxRow {
        BoxRow { text: text.into(), mark, ..Default::default() }
    }

    fn data() -> Data {
        let item = |id: &str, rows| Item { id: id.into(), title: id.into(), group: "public".into(), rows, alert: false };
        Data {
            items: vec![
                item("orders", vec![row("id", Mark::Primary), row("note", Mark::None), row("customer", Mark::Foreign), row("payer", Mark::Foreign)]),
                item("customers", vec![row("name", Mark::None), row("id", Mark::Primary)]),
                item("log", vec![row("text", Mark::None)]),
            ],
            links: vec![
                Link { from: 0, to: 1, from_row: Some(2), to_row: Some(1), ..Default::default() },
                Link { from: 0, to: 1, from_row: Some(3), to_row: Some(1), ..Default::default() },
            ],
            detail: true,
            ..Default::default()
        }
    }

    #[test]
    fn rows_and_edges_follow_the_detail() {
        let d = data();
        let (g, items, _) = graph(&d, &[true; 3], Detail::All);
        assert_eq!((g.nodes[0].rows.len(), g.edges[1].from_row, items.len()), (4, Some(3), 3));
        let (g, ..) = graph(&d, &[true; 3], Detail::Keys);
        assert_eq!((g.nodes[0].rows.len(), g.nodes[1].rows.len(), g.nodes[2].rows.len()), (3, 1, 0));
        assert_eq!((g.edges[0].from_row, g.edges[0].to_row), (Some(1), Some(0)));
        // Without the columns the two keys are one line.
        let (g, _, ends) = graph(&d, &[true; 3], Detail::Names);
        assert_eq!((g.edges.len(), ends), (1, vec![(0, 1)]));
        // An edge to a hidden table is left out, and the nodes are numbered anew.
        let (g, items, _) = graph(&d, &[false, true, true], Detail::All);
        assert_eq!((g.edges.len(), items), (0, vec![1, 2]));
    }

    #[test]
    fn a_big_one_starts_with_the_most_linked() {
        let mut d = data();
        assert!(too_many(&d).is_empty());
        let item = |i: usize| Item { id: format!("t{i}"), ..Default::default() };
        d.items = (0..FIRST_SHOWN + 5).map(item).collect();
        d.links = vec![Link { from: FIRST_SHOWN + 4, to: FIRST_SHOWN + 3, ..Default::default() }];
        let hidden = too_many(&d);
        assert!(hidden.len() == 5 && !hidden.contains(&format!("t{}", FIRST_SHOWN + 4)) && hidden.contains(&format!("t{}", FIRST_SHOWN + 2)));
    }

    #[test]
    fn zoom_keeps_the_point_under_the_mouse() {
        let mut c = Camera { pan: (30., -10.), zoom: 0.5, fitted: true, bounds: Bounds::new(point(px(100.), px(50.)), size(px(400.), px(300.))) };
        let mouse = point(px(250.), px(120.));
        let before = c.to_picture(mouse);
        c.zoom_at(1.7, (150., 70.));
        let after = c.to_picture(mouse);
        assert!((before.x - after.x).abs() < 0.01 && (before.y - after.y).abs() < 0.01 && !c.fitted);
        c.zoom_at(1000., (0., 0.));
        assert_eq!(c.zoom, *ZOOM.end());
    }
}
