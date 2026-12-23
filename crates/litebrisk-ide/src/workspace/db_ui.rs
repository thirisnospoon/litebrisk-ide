//! Database tool window (right stripe), Data Source dialog, query consoles and result grids.
//!
//! Connections live for the session, one per data source, opened lazily (on expand, console
//! or query). Every driver call runs on the background executor; a connection is a mutex,
//! so statements on the same data source queue up as in a single JDBC session.
//!
//! [`DbModel`] owns all of it and draws the tool window. `Workspace` holds it in [`Db`],
//! creates it on first use, and turns its [`DbEvent`]s into tabs, toasts, status and focus.

use super::menu_ui::Entry;
use super::*;
use crate::grid_view::{ExportFormat, GridEvent, GridState, GridView};
use crate::theme::ui_px;
use db::{Canceller, Connection, DataSource, Driver, ForeignKey, KeyKind, Place, Schema, Table, TableDetails, TableKind, TableView};
use gpui::{EventEmitter, WeakEntity};
use i18n::{mark, tr, trf};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

pub(super) type Conn = Arc<Mutex<Box<dyn Connection>>>;

pub struct Live {
    conn: Conn,
    cancel: Canceller,
    pub schemas: Arc<Vec<Schema>>,
    keys: Keys,
    pub version: String,
}

impl Live {
    fn set_schemas(&mut self, schemas: Vec<Schema>) {
        self.schemas = Arc::new(schemas);
        self.keys = Keys::Unread;
    }
}

/// The foreign keys of a whole data source: read the first time completion or a diagram needs
/// them.
#[derive(Clone)]
pub(super) enum Keys {
    Unread,
    Loading,
    Ready(Arc<Vec<ForeignKey>>),
    Failed(String),
}

/// What a diagram is drawn of: a data source, one schema of it, or a table with its neighbours.
pub(super) struct Diagrammed {
    pub source: String,
    pub name: String,
    pub schema: Option<String>,
    /// As the diagram names it.
    pub table: Option<String>,
}

/// What completion knows about a data source.
#[derive(Clone, Default)]
pub(super) struct SqlCatalog {
    pub driver: Option<Driver>,
    pub schemas: Arc<Vec<Schema>>,
    pub keys: Arc<Vec<ForeignKey>>,
}

pub enum ConnState {
    /// The attempt's token: a connect that finishes after Disconnect, Delete or a newer
    /// attempt finds another state (or token) and is dropped.
    Connecting(u64),
    Live(Live),
    Failed(String),
}

/// What to do once a data source is connected.
#[derive(Clone)]
pub enum After {
    Nothing,
    Run { grid: Entity<GridView>, sql: String },
    Explain { sql: String, analyze: bool },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Name,
    Driver,
    Host,
    Port,
    User,
    Password,
    SavePassword,
    Database,
    Ssl,
    File,
    /// SQL Server: as the Windows user, or with a name and a password.
    SignIn,
    /// MongoDB: where the user is defined.
    AuthDatabase,
    /// Production or not.
    Kind,
    ReadOnly,
    /// ODBC: a data source of the system or a driver, to begin the connection string with.
    Source,
    Connection,
}

impl Field {
    fn label(self) -> &'static str {
        match self {
            Field::Name => tr("Name:"),
            Field::Driver => tr("Driver:"),
            Field::Host => tr("Host:"),
            Field::Port => tr("Port:"),
            Field::User => tr("User:"),
            Field::Password => tr("Password:"),
            Field::SavePassword => tr("Save:"),
            Field::Database => tr("Database:"),
            Field::Ssl => tr("SSL mode:"),
            Field::File => tr("File:"),
            Field::SignIn => tr("Sign in:"),
            Field::AuthDatabase => tr("User defined in:"),
            Field::Kind => tr("Used for:"),
            Field::ReadOnly => tr("Changes:"),
            Field::Source => tr("Installed:"),
            Field::Connection => tr("Connection:"),
        }
    }
    fn is_text(self) -> bool {
        !matches!(self, Field::Driver | Field::SavePassword | Field::Ssl | Field::SignIn | Field::Source | Field::Kind | Field::ReadOnly)
    }
}

fn fields(ds: &DataSource) -> Vec<Field> {
    use Field as F;
    let spec = ds.driver.spec();
    let mut v = vec![F::Name, F::Driver];
    match spec.place {
        Place::File => v.push(F::File),
        Place::Connection => v.extend([F::Source, F::Connection, F::Password, F::SavePassword]),
        Place::Server => {
            v.extend([F::Host, F::Port]);
            if ds.driver == Driver::SqlServer {
                v.push(F::SignIn);
            }
            if !ds.windows_sign_in {
                v.extend([F::User, F::Password, F::SavePassword]);
            }
            v.push(F::Database);
            if ds.driver == Driver::MongoDb {
                v.push(F::AuthDatabase);
            }
            if !spec.ssl.is_empty() {
                v.push(F::Ssl);
            }
        }
    }
    v.extend([F::Kind, F::ReadOnly]);
    v
}

/// What the system has for ODBC: its drivers, and its data sources with their drivers.
#[derive(Clone, Default)]
struct Installed {
    drivers: Vec<String>,
    sources: Vec<(String, String)>,
}

impl Installed {
    /// The beginnings of a connection string with their names.
    fn choices(&self) -> Vec<(String, String)> {
        let named = self.sources.iter().map(|(n, d)| (format!("{n} ({d})"), format!("DSN={n}")));
        named.chain(self.drivers.iter().map(|d| (d.clone(), format!("Driver={{{}}}", d.replace('}', "}}"))))).collect()
    }
}

#[derive(Clone)]
pub struct Dialog {
    pub ds: DataSource,
    /// Index into `sources` when editing; None for a new data source.
    editing: Option<usize>,
    port: String,
    password: String,
    password_dirty: bool,
    field: Field,
    select_all: bool,
    testing: bool,
    test: Option<Result<String, String>>,
    note: Option<String>,
    after: Option<After>,
    scroll: gpui::ScrollHandle,
}

#[derive(Clone, Debug, PartialEq)]
enum RowKind {
    Source(usize),
    Schema(usize, usize),
    Table(usize, usize, usize),
    Column(usize, usize, usize, usize),
    Message(usize, String, bool),
    /// Under a table: a keys / foreign keys / indexes folder or one of its items, with its
    /// icon, name and detail.
    Detail(usize, &'static str, String, String),
}

/// A table's keys and indexes, loaded the first time the table is expanded.
enum DetailState {
    Loading,
    Ready(TableDetails),
    Failed(String),
}

#[derive(Clone)]
struct Row {
    depth: usize,
    kind: RowKind,
    key: String,
    expandable: bool,
}

/// The Database tool window as `Workspace` holds it: where it is (open, focus) and its model,
/// which is created, and the data sources read, the first time something uses it.
pub struct Db {
    pub open: bool,
    pub focus: FocusHandle,
    model: Option<Entity<DbModel>>,
}

impl Db {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self { open: false, focus: cx.focus_handle(), model: None }
    }

    /// Whether the Data Source dialog is open.
    pub fn dialog_open(&self, cx: &App) -> bool {
        self.model.as_ref().is_some_and(|m| m.read(cx).dialog.is_some())
    }

    /// Whether the keys go to the dialog's password.
    pub fn in_password(&self, cx: &App) -> bool {
        self.model.as_ref().is_some_and(|m| m.read(cx).dialog.as_ref().is_some_and(|d| d.field == Field::Password))
    }

    /// The canceller of the statement running now (Ctrl+F2 / ■).
    pub fn running(&self, cx: &App) -> Option<Canceller> {
        self.model.as_ref().and_then(|m| m.read(cx).running.clone())
    }

    pub(super) fn model_ref<'a>(&self, cx: &'a App) -> Option<&'a DbModel> {
        Some(self.model.as_ref()?.read(cx))
    }

    /// The grid with the output of console statements, shown in Services (Alt+8).
    pub fn results(&self, cx: &App) -> Option<Entity<GridView>> {
        self.model.as_ref().and_then(|m| m.read(cx).results.clone())
    }
}

/// What the database model asks of the workspace.
pub enum DbEvent {
    Toast(String, bool),
    Status(String),
    /// A query console, opened from the tree.
    OpenFile(PathBuf),
    /// A table's data: its tab if one is open, else a new one; focused.
    ShowGrid(Entity<GridView>),
    /// The console output, in Services.
    ShowResults,
    /// Open the tool window and focus it.
    ShowWindow,
    /// The Data Source dialog opened: its keys go through the workspace.
    FocusKeys,
    /// Esc closed the dialog.
    DialogClosed,
    /// Cancel closed the dialog.
    FocusEditor,
    /// A header button of the tool window.
    Dispatch(Action),
    /// A right click on a row, which is selected now.
    Menu(gpui::Point<gpui::Pixels>),
    /// A console statement failed at this line and column (0-based) of this file.
    ErrorAt(PathBuf, usize, usize),
    /// This data source is read by the project's Python; None: the one in the dialog, to test it.
    WantsPython(Option<String>),
    /// That Python has no `duckdb`; the data source to connect once it has.
    NoDuckDb(String),
    /// The data source is connected: show the plan of this statement.
    Explain(usize, String, bool),
    /// A command that changes or deletes something, to be confirmed: data source, text, origin.
    Confirm(String, String, Option<(PathBuf, usize, usize)>),
    /// The changes made in a table of a production database, to be confirmed.
    ConfirmSubmit(Entity<GridView>, Vec<db::Statement>),
}

/// The data sources, their connections and the tree of the Database tool window, the Data
/// Source dialog, the console's result grid and the table grids it opened.
pub struct DbModel {
    root: PathBuf,
    focus: FocusHandle,
    sources: Vec<DataSource>,
    states: HashMap<String, ConnState>,
    session_passwords: HashMap<String, String>,
    /// The id of the data source found in `.env`, while it is not saved: it is left out of
    /// dataSources.json until the user saves it in the data source dialog.
    env_source: Option<String>,
    expanded: HashSet<String>,
    rows: Vec<Row>,
    selected: usize,
    scroll: UniformListScrollHandle,
    dialog: Option<Dialog>,
    /// Output of console statements, shown in Services (Alt+8).
    results: Option<Entity<GridView>>,
    /// The tables' data grids, to bring back a tab instead of opening a second one.
    tables: Vec<WeakEntity<GridView>>,
    /// The canceller of the statement running now (Ctrl+F2 / ■).
    running: Option<Canceller>,
    pending: HashMap<String, Vec<After>>,
    delete_armed: Option<String>,
    last_used: Option<String>,
    /// The last connect attempt's token.
    connect_seq: u64,
    /// Keys and indexes per table key (`ds:…/s:…/t:…`).
    details: HashMap<String, DetailState>,
    /// Expanded tables whose details are not loaded yet: (data source, schema, table, key).
    want_details: Vec<(usize, usize, usize, String)>,
    /// The project's interpreter, for the next connection that needs one.
    python: Option<db::Python>,
    /// Read when the dialog first needs it.
    installed: Option<Result<Installed, String>>,
    /// Data sources marked to be compared, by id.
    marked: Vec<String>,
}

impl EventEmitter<DbEvent> for DbModel {}

impl Drop for DbModel {
    /// The window or the project closes: no statement goes on for nobody. The connections close
    /// when the tasks that hold them end.
    fn drop(&mut self) {
        if let Some(c) = &self.running {
            c.cancel();
        }
    }
}

impl DbModel {
    /// The model with the project's data sources, and a note when they were just imported from
    /// `.idea/dataSources.xml` or a `DATABASE_URL` in `.env`. `focus` is the tool window's.
    pub fn new(root: PathBuf, focus: FocusHandle) -> (Self, Option<String>) {
        let (mut sources, imported) = db::load_sources(&root);
        let mut note = imported.then(|| trf("Imported {n} data source(s) from .idea/dataSources.xml", &[("n", &sources.len().to_string())]));
        let mut session_passwords = HashMap::new();
        let mut env_source = None;
        // Unless it was saved (its id is stable: see `find_env_source`) or the same server and
        // database are configured already.
        let found = db::find_env_source(&root).filter(|f| !sources.iter().any(|s| s.id == f.source.id || s.url() == f.source.url()));
        if let Some(found) = found {
            let ds = found.source;
            // Nothing is written for it (not in dataSources.json, no password in the secret
            // store) until the user saves it in the data source dialog; till then it is found
            // again in .env on each open, its password kept in memory. A URL without a password
            // connects without one, as it says.
            session_passwords.insert(ds.secret_key(), found.password.clone().unwrap_or_default());
            if sources.is_empty() {
                let file = found.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                note = Some(trf("Found data source {name} in {file} ({var})", &[("name", &ds.display_name()), ("file", &file), ("var", &found.var)]));
            }
            env_source = Some(ds.id.clone());
            sources.push(ds);
        }
        let mut db = Self {
            root,
            focus,
            sources,
            states: HashMap::new(),
            session_passwords,
            env_source,
            expanded: HashSet::new(),
            rows: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            dialog: None,
            results: None,
            tables: Vec::new(),
            running: None,
            pending: HashMap::new(),
            delete_armed: None,
            last_used: None,
            connect_seq: 0,
            details: HashMap::new(),
            want_details: Vec::new(),
            python: None,
            installed: None,
            marked: Vec::new(),
        };
        db.rebuild();
        (db, note)
    }

    pub fn driver(&self, di: usize) -> Option<Driver> {
        self.sources.get(di).map(|s| s.driver)
    }

    pub(super) fn sources(&self) -> &[DataSource] {
        &self.sources
    }

    pub(super) fn index_of(&self, id: &str) -> Option<usize> {
        self.sources.iter().position(|s| s.id == id)
    }

    pub(super) fn schemas(&self, di: usize) -> Option<Arc<Vec<Schema>>> {
        Some(self.live(di)?.schemas.clone())
    }

    /// The open connection of a data source, and what cancels its statement.
    pub(super) fn connection(&self, di: usize) -> Option<(Conn, Canceller)> {
        self.live(di).map(|l| (l.conn.clone(), l.cancel.clone()))
    }

    /// The table that is selected, or whose column is.
    pub(super) fn selected_table(&self) -> Option<(usize, String, Table)> {
        let (RowKind::Table(di, si, ti) | RowKind::Column(di, si, ti, _)) = self.rows.get(self.selected)?.kind else { return None };
        let s = self.live(di)?.schemas.get(si)?;
        Some((di, s.name.clone(), s.tables.get(ti)?.clone()))
    }

    /// The schema the selected row is in.
    pub(super) fn selected_schema(&self) -> Option<(usize, String)> {
        let (RowKind::Schema(di, si) | RowKind::Table(di, si, _) | RowKind::Column(di, si, ..)) = self.rows.get(self.selected)?.kind else { return None };
        Some((di, self.live(di)?.schemas.get(si)?.name.clone()))
    }

    pub(super) fn set_running(&mut self, statement: Option<Canceller>, cx: &mut Context<Self>) {
        self.running = statement;
        cx.notify();
    }

    /// The data sources to compare: the marked ones and the selected one.
    pub(super) fn chosen_sources(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self.marked.iter().filter_map(|id| self.index_of(id)).collect();
        v.extend(self.selected_source().filter(|d| !v.contains(d)));
        v
    }

    fn mark(&mut self, di: usize) {
        let id = self.sources[di].id.clone();
        match self.marked.iter().position(|m| *m == id) {
            Some(i) => {
                self.marked.remove(i);
            }
            None => self.marked.push(id),
        }
    }

    /// The Python a connection waited for, or why there is none.
    pub(super) fn give_python(&mut self, id: Option<String>, python: Result<db::Python, String>, cx: &mut Context<Self>) {
        match (id, python) {
            (Some(id), Ok(p)) => {
                self.python = Some(p);
                self.connect_source(&id, cx);
            }
            (Some(id), Err(e)) => self.connect_failed(id, e, cx),
            (None, Ok(p)) => {
                self.python = Some(p);
                self.dialog_test(cx);
            }
            (None, Err(e)) => {
                if let Some(d) = &mut self.dialog {
                    d.test = Some(Err(e));
                }
            }
        }
        cx.notify();
    }

    /// A production database, and the stores without transactions, ask before something in them
    /// changes. A read-only data source has nothing to ask: such a statement is not sent.
    fn asks(&self, di: usize, text: &str) -> bool {
        let Some(ds) = self.sources.get(di).filter(|ds| !ds.read_only && (ds.is_production() || !ds.driver.spec().sql)) else { return false };
        !db::changing(text, ds.driver).is_empty()
    }

    /// The connected data source to ask about: is it production?
    pub(super) fn guessed(&self) -> Option<&DataSource> {
        self.sources.iter().find(|ds| ds.looks_like_production() && matches!(self.states.get(&ds.id), Some(ConnState::Live(_))))
    }

    /// The answer to that is kept with the project.
    pub(super) fn set_production(&mut self, id: &str, yes: bool, cx: &mut Context<Self>) {
        let Some(ds) = self.sources.iter_mut().find(|s| s.id == id) else { return };
        ds.production = Some(yes);
        // The one of `.env` is not in the file until the user wants something kept.
        if yes && self.env_source.as_deref() == Some(id) {
            self.env_source = None;
        }
        if let Err(e) = self.save() {
            self.toast(e, true, cx);
        }
        cx.notify();
    }

    fn rebuild(&mut self) {
        self.want_details.clear();
        let mut rows = Vec::new();
        for (di, ds) in self.sources.iter().enumerate() {
            let dk = format!("ds:{}", ds.id);
            rows.push(Row { depth: 0, kind: RowKind::Source(di), key: dk.clone(), expandable: true });
            if !self.expanded.contains(&dk) {
                continue;
            }
            match self.states.get(&ds.id) {
                None => {}
                Some(ConnState::Connecting(_)) => {
                    rows.push(Row { depth: 1, kind: RowKind::Message(di, tr("Connecting…").into(), false), key: String::new(), expandable: false })
                }
                Some(ConnState::Failed(e)) => {
                    rows.push(Row { depth: 1, kind: RowKind::Message(di, first_line(e), true), key: String::new(), expandable: false })
                }
                Some(ConnState::Live(live)) => {
                    if live.schemas.is_empty() {
                        rows.push(Row { depth: 1, kind: RowKind::Message(di, tr("No schemas").into(), false), key: String::new(), expandable: false });
                    }
                    for (si, s) in live.schemas.iter().enumerate() {
                        let sk = format!("{dk}/s:{}", s.name);
                        rows.push(Row { depth: 1, kind: RowKind::Schema(di, si), key: sk.clone(), expandable: true });
                        if !self.expanded.contains(&sk) {
                            continue;
                        }
                        for (ti, t) in s.tables.iter().enumerate() {
                            let tk = format!("{sk}/t:{}", t.name);
                            rows.push(Row { depth: 2, kind: RowKind::Table(di, si, ti), key: tk.clone(), expandable: !t.columns.is_empty() });
                            if !self.expanded.contains(&tk) {
                                continue;
                            }
                            for ci in 0..t.columns.len() {
                                rows.push(Row { depth: 3, kind: RowKind::Column(di, si, ti, ci), key: String::new(), expandable: false });
                            }
                            match self.details.get(&tk) {
                                None => self.want_details.push((di, si, ti, tk.clone())),
                                Some(DetailState::Loading) => rows.push(Row {
                                    depth: 3,
                                    kind: RowKind::Message(di, tr("Loading keys and indexes…").into(), false),
                                    key: String::new(),
                                    expandable: false,
                                }),
                                Some(DetailState::Failed(e)) => {
                                    rows.push(Row { depth: 3, kind: RowKind::Message(di, first_line(e), true), key: String::new(), expandable: false })
                                }
                                Some(DetailState::Ready(d)) => detail_rows(&mut rows, &self.expanded, di, &tk, d),
                            }
                        }
                    }
                }
            }
        }
        self.rows = rows;
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
    }

    pub fn selected_source(&self) -> Option<usize> {
        match self.rows.get(self.selected)?.kind {
            RowKind::Source(d) | RowKind::Schema(d, _) | RowKind::Table(d, ..) | RowKind::Column(d, ..) | RowKind::Message(d, ..) | RowKind::Detail(d, ..) => {
                Some(d)
            }
        }
    }

    fn live(&self, di: usize) -> Option<&Live> {
        match self.states.get(&self.sources.get(di)?.id)? {
            ConnState::Live(l) => Some(l),
            _ => None,
        }
    }

    /// The tables and foreign keys of data source `di` that are known now, without waiting.
    /// The keys start loading if nothing asked for them yet.
    pub(super) fn catalog(&mut self, di: usize, cx: &mut Context<Self>) -> SqlCatalog {
        let driver = self.driver(di);
        let keys = match self.foreign_keys(di, cx) {
            Keys::Ready(k) => k,
            _ => Arc::default(),
        };
        let schemas = self.live(di).map(|l| l.schemas.clone()).unwrap_or_default();
        SqlCatalog { driver, schemas, keys }
    }

    /// The foreign keys of a connected data source; the first call reads them in the background.
    pub(super) fn foreign_keys(&mut self, di: usize, cx: &mut Context<Self>) -> Keys {
        let Some(id) = self.sources.get(di).map(|s| s.id.clone()) else { return Keys::Unread };
        let Some(ConnState::Live(live)) = self.states.get_mut(&id) else { return Keys::Unread };
        if !matches!(live.keys, Keys::Unread) {
            return live.keys.clone();
        }
        live.keys = Keys::Loading;
        let (conn, schemas) = (live.conn.clone(), live.schemas.clone());
        let for_task = schemas.clone();
        let task = cx.background_executor().spawn(async move {
            let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
            db::foreign_keys(c.as_mut(), &for_task)
        });
        cx.spawn(async move |this, cx| {
            let keys = task.await;
            let _ = this.update(cx, |this, cx| {
                // Of the tables that were refreshed meanwhile: the next call reads them again.
                if let Some(ConnState::Live(l)) = this.states.get_mut(&id).filter(|s| matches!(s, ConnState::Live(l) if Arc::ptr_eq(&l.schemas, &schemas))) {
                    l.keys = keys.map_or_else(Keys::Failed, |k| Keys::Ready(Arc::new(k)));
                    cx.notify();
                }
            });
        })
        .detach();
        Keys::Loading
    }

    /// Connect for completion: only what was never tried, and without asking for a password.
    pub(super) fn connect_quietly(&mut self, di: usize, cx: &mut Context<Self>) {
        let Some(ds) = self.sources.get(di) else { return };
        // One that starts the project's Python waits for the user.
        if !ds.driver.spec().local_code && !self.states.contains_key(&ds.id) && self.password_for(ds).is_some() {
            self.connect(di, After::Nothing, cx);
        }
    }

    /// What a diagram asked for now is of: the selected row of the tree.
    pub(super) fn diagrammed(&self) -> Option<Diagrammed> {
        let di = self.selected_source()?;
        let live = self.live(di);
        let name = |si: usize| live.and_then(|l| l.schemas.get(si)).map(|s| s.name.clone());
        let (schema, table) = match self.rows.get(self.selected).map(|r| &r.kind) {
            Some(RowKind::Schema(_, si)) => (name(*si), None),
            Some(RowKind::Table(_, si, ti) | RowKind::Column(_, si, ti, _)) => {
                // Of the whole data source: a neighbour may be in another schema.
                (None, live.and_then(|l| l.schemas.get(*si)).and_then(|s| Some(super::db_diagram_ui::table_id(&s.name, &s.tables.get(*ti)?.name))))
            }
            _ => (None, None),
        };
        Some(Diagrammed { source: self.sources[di].id.clone(), name: self.source_name(di), schema, table })
    }

    pub(super) fn connect_source(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(di) = self.sources.iter().position(|s| s.id == id) {
            self.connect(di, After::Nothing, cx);
        }
    }

    /// The tables and foreign keys of a data source, or why there are none.
    pub(super) fn tables_and_keys(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(Arc<Vec<Schema>>, Keys), String> {
        let di = self.sources.iter().position(|s| s.id == id).ok_or(tr("The data source was deleted"))?;
        match self.states.get(id) {
            Some(ConnState::Connecting(_)) => Ok((Arc::default(), Keys::Loading)),
            Some(ConnState::Failed(e)) => Err(first_line(e)),
            None => Err(tr("Not connected. Connect in the Database tool window.").into()),
            Some(ConnState::Live(l)) => Ok((l.schemas.clone(), self.foreign_keys(di, cx))),
        }
    }

    /// Selects a table in the tree, opening what is above it. False when it is not there.
    pub(super) fn reveal_table(&mut self, id: &str, schema: &str, table: &str, cx: &mut Context<Self>) -> bool {
        let above = [format!("ds:{id}"), format!("ds:{id}/s:{schema}")];
        if above.iter().any(|k| !self.expanded.contains(k)) {
            self.expanded.extend(above);
            self.rebuild();
        }
        let key = format!("ds:{id}/s:{schema}/t:{table}");
        let Some(ix) = self.rows.iter().position(|r| r.key == key) else { return false };
        self.selected = ix;
        self.scroll.scroll_to_item(ix, gpui::ScrollStrategy::Center);
        cx.notify();
        true
    }

    pub(super) fn source_name(&self, di: usize) -> String {
        self.sources.get(di).map(DataSource::display_name).unwrap_or_default()
    }

    /// Data source of a SQL file: consoles live in `<config>/consoles/<id>/`; other .sql files
    /// use the last data source used (rather than asking to attach one).
    pub fn source_for_file(&self, path: &Path) -> Option<usize> {
        for dir in ["consoles", "ddl"] {
            if let Ok(rel) = path.strip_prefix(db::config_dir().join(dir)) {
                let id = rel.components().next()?.as_os_str().to_string_lossy().into_owned();
                return self.sources.iter().position(|s| s.id == id);
            }
        }
        let last = self.last_used.as_ref().and_then(|id| self.sources.iter().position(|s| &s.id == id));
        last.or_else(|| (self.sources.len() == 1).then_some(0)).or_else(|| self.selected_source())
    }

    /// Writes dataSources.json: every data source but the one from `.env` the user has not
    /// saved.
    fn save(&self) -> Result<(), String> {
        let saved: Vec<DataSource> = self.sources.iter().filter(|s| self.env_source.as_ref() != Some(&s.id)).cloned().collect();
        db::save_sources(&self.root, &saved).map_err(|e| trf("Cannot save {file}: {e}", &[("file", db::CONFIG_FILE), ("e", &e.to_string())]))
    }

    fn toast(&mut self, msg: String, error: bool, cx: &mut Context<Self>) {
        cx.emit(DbEvent::Toast(msg, error));
    }

    fn status(&mut self, msg: String, cx: &mut Context<Self>) {
        cx.emit(DbEvent::Status(msg));
    }

    // --- Connections ------------------------------------------------------------------

    fn password_for(&self, ds: &DataSource) -> Option<String> {
        if !ds.has_password() {
            return Some(String::new());
        }
        // Keyed by the server too (see `DataSource::secret_key`): a data source whose host was
        // changed in dataSources.json asks for its password again.
        let key = ds.secret_key();
        if let Some(p) = self.session_passwords.get(&key) {
            return Some(p.clone());
        }
        // Nothing saved: asked for, rather than tried empty (an empty password that was entered
        // is saved as such).
        if ds.save_password {
            return ds.saved_password();
        }
        None
    }

    /// Connect if needed, then do `after`.
    pub fn connect(&mut self, di: usize, after: After, cx: &mut Context<Self>) {
        let Some(ds) = self.sources.get(di).cloned() else { return };
        match self.states.get(&ds.id) {
            Some(ConnState::Live(_)) => return self.after(di, after, cx),
            Some(ConnState::Connecting(_)) => {
                self.pending.entry(ds.id.clone()).or_default().push(after);
                return;
            }
            _ => {}
        }
        let Some(password) = self.password_for(&ds) else {
            // "Save: Never" and nothing entered this session: ask.
            self.open_dialog(Some(di), Some(tr("Enter the password to connect").into()), Some(after), cx);
            return;
        };
        // Not the rows of the statement before it while this one waits for the connection.
        if let After::Run { grid, sql } = &after {
            grid.update(cx, |g, cx| g.set_running(sql, cx));
        }
        self.pending.entry(ds.id.clone()).or_default().push(after);
        let python = self.python.take();
        if ds.driver.spec().local_code && python.is_none() {
            return cx.emit(DbEvent::WantsPython(Some(ds.id)));
        }
        self.connect_seq += 1;
        let token = self.connect_seq;
        self.states.insert(ds.id.clone(), ConnState::Connecting(token));
        self.expanded.insert(format!("ds:{}", ds.id));
        self.rebuild();
        let root = self.root.clone();
        let id = ds.id.clone();
        let task = cx.background_executor().spawn(async move {
            let mut c = db::connect(&ds, &password, &root, python.as_ref())?;
            let version = c.server_version();
            let schemas = db::introspect(c.as_mut())?;
            Ok::<_, String>((c, version, schemas))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.states.get(&id) {
                    Some(ConnState::Connecting(t)) if *t == token => {}
                    // A newer attempt is under way: the waiting work is its.
                    Some(ConnState::Connecting(_)) => return,
                    // Disconnected or deleted meanwhile: the connection (if any) is dropped
                    // here, which closes it, and the work that waited for it is told.
                    _ => {
                        for a in this.pending.remove(&id).unwrap_or_default() {
                            if let After::Run { grid, .. } = a {
                                grid.update(cx, |g, cx| g.set_error(tr("Disconnected before the connection was made").into(), cx));
                            }
                        }
                        return;
                    }
                }
                let afters = this.pending.remove(&id).unwrap_or_default();
                match res {
                    Ok((c, version, schemas)) => {
                        let cancel = c.canceller();
                        // Open the default schema: public / main / the database itself.
                        let ds = this.sources.iter().find(|s| s.id == id).cloned();
                        if let Some(ds) = &ds {
                            let def = schemas
                                .iter()
                                .find(|s| s.name == "public" || s.name == "main" || s.name == ds.database)
                                .or_else(|| (schemas.len() == 1).then(|| &schemas[0]));
                            if let Some(s) = def {
                                this.expanded.insert(format!("ds:{}/s:{}", ds.id, s.name));
                            }
                        }
                        let n: usize = schemas.iter().map(|s| s.tables.len()).sum();
                        this.status(trf("Connected: {version}, {n} tables", &[("version", &version), ("n", &n.to_string())]), cx);
                        this.states.insert(id.clone(), ConnState::Live(Live { conn: Arc::new(Mutex::new(c)), cancel, schemas: Arc::new(schemas), keys: Keys::Unread, version }));
                        this.rebuild();
                        if let Some(di) = this.sources.iter().position(|s| s.id == id) {
                            for a in afters {
                                this.after(di, a, cx);
                            }
                        }
                    }
                    Err(e) => {
                        this.pending.insert(id.clone(), afters);
                        if e == db::NO_DUCKDB {
                            cx.emit(DbEvent::NoDuckDb(id.clone()));
                        }
                        this.connect_failed(id.clone(), e, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn connect_failed(&mut self, id: String, e: String, cx: &mut Context<Self>) {
        self.toast(trf("Connection failed: {e}", &[("e", &first_line(&e))]), true, cx);
        for a in self.pending.remove(&id).unwrap_or_default() {
            if let After::Run { grid, .. } = a {
                grid.update(cx, |g, cx| g.set_error(e.clone(), cx));
            }
        }
        self.states.insert(id, ConnState::Failed(e));
        self.rebuild();
        cx.notify();
    }

    fn after(&mut self, di: usize, after: After, cx: &mut Context<Self>) {
        match after {
            After::Nothing => {}
            After::Run { grid, sql } => self.run(di, grid, sql, cx),
            After::Explain { sql, analyze } => cx.emit(DbEvent::Explain(di, sql, analyze)),
        }
    }

    /// Run a script on a data source and show the output in `grid`.
    fn run(&mut self, di: usize, grid: Entity<GridView>, sql: String, cx: &mut Context<Self>) {
        let Some(live) = self.live(di) else { return };
        let conn = live.conn.clone();
        self.running = Some(live.cancel.clone());
        self.last_used = Some(self.sources[di].id.clone());
        let id = self.sources[di].id.clone();
        grid.update(cx, |g, cx| g.set_running(&sql, cx));
        let origin = grid.read(cx).origin.clone();
        let script = sql.clone();
        // What the user ran in a console, not what the tables' tabs ask for.
        let logged = (settings::current().db_history && self.results.as_ref() == Some(&grid)).then(|| id.clone());
        let task = cx.background_executor().spawn(async move {
            let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
            let t0 = Instant::now();
            let r = db::execute(c.as_mut(), &script, settings::db_page_size());
            if let Some(id) = logged {
                super::db_history_ui::record(&id, &script, c.driver(), &r, t0.elapsed());
            }
            let ddl = db::split_statements(&script, c.driver()).into_iter().any(|r| db::is_ddl(&script[r]));
            let schemas = if ddl { db::introspect(c.as_mut()).ok() } else { None };
            (r, schemas)
        });
        cx.spawn(async move |this, cx| {
            let ((outs, err), schemas) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.running = None;
                if let Some(s) = schemas {
                    if let Some(ConnState::Live(l)) = this.states.get_mut(&id) {
                        l.set_schemas(s);
                    }
                    this.forget_details(&id);
                    this.rebuild();
                    this.fetch_details(cx);
                }
                let n = outs.len();
                // The last result set wins; a row-less script shows its last statement's summary.
                let shown = match outs.iter().rposition(|o| o.has_rows()) {
                    Some(i) => outs.into_iter().nth(i),
                    None => outs.into_iter().last(),
                };
                // Put the caret where the server says the error is, and say the line.
                let err = err.map(|e| match (origin.as_ref(), db::error_position(&e)) {
                    (Some((path, l0, c0)), Some(p)) => {
                        let (l, c) = db::line_col(&sql, p);
                        let (line, col) = (l0 + l - 1, if l == 1 { c0 + c - 1 } else { c - 1 });
                        cx.emit(DbEvent::ErrorAt(path.clone(), line, col));
                        let (head, rest) = e.split_once('\n').unwrap_or((&e, ""));
                        let rest: Vec<&str> = rest.lines().filter(|l| !l.starts_with("Position: ")).collect();
                        format!(
                            "{head} {}\n{}",
                            trf("(line {line}, column {col})", &[("line", &(line + 1).to_string()), ("col", &(col + 1).to_string())]),
                            rest.join("\n")
                        )
                        .trim_end()
                        .to_string()
                    }
                    _ => e,
                });
                let driver = this.sources.iter().find(|s| s.id == id).map(|s| s.driver);
                grid.update(cx, |g, cx| match (err, shown) {
                    (Some(e), _) => {
                        g.fresh_console = false;
                        g.set_error(
                            if n > 0 { format!("{e}  {}", trf("({n} statement(s) succeeded before the error)", &[("n", &n.to_string())])) } else { e },
                            cx,
                        )
                    }
                    (None, Some(o)) => {
                        let m = if n > 1 { trf("{summary} · {n} statements", &[("summary", &o.summary()), ("n", &n.to_string())]) } else { o.summary() };
                        // A console's read: sort and filter it as `SELECT * FROM (statement)`.
                        let read = matches!(db::first_keyword(&o.statement).as_str(), "select" | "with" | "values" | "table")
                            && driver.is_some_and(|d| db::safe_to_rerun(&o.statement, d));
                        if std::mem::take(&mut g.fresh_console) && o.has_rows() && read {
                            if let Some(d) = driver {
                                g.set_table(TableView { base: Some(o.statement.clone()), ..Default::default() }, d, cx);
                            }
                        }
                        g.set_output(o, m, cx)
                    }
                    (None, None) => g.set_error(tr("Nothing to execute").into(), cx),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub fn disconnect(&mut self, di: usize, cx: &mut Context<Self>) {
        let Some(ds) = self.sources.get(di).cloned() else { return };
        if self.states.remove(&ds.id).is_some() {
            self.status(trf("Disconnected from {name}", &[("name", &ds.display_name())]), cx);
        }
        self.expanded.retain(|k| !k.starts_with(&format!("ds:{}", ds.id)));
        self.forget_details(&ds.id);
        self.rebuild();
        cx.notify();
    }

    fn forget_details(&mut self, id: &str) {
        let prefix = format!("ds:{id}/");
        self.details.retain(|k, _| !k.starts_with(&prefix));
    }

    /// Load the keys and indexes of expanded tables that have none yet (lazily: only what is
    /// open in the tree).
    fn fetch_details(&mut self, cx: &mut Context<Self>) {
        for (di, si, ti, key) in std::mem::take(&mut self.want_details) {
            if self.details.contains_key(&key) {
                continue;
            }
            let Some(live) = self.live(di) else { continue };
            let Some((schema, table)) = live.schemas.get(si).and_then(|s| Some((s.name.clone(), s.tables.get(ti)?.name.clone()))) else { continue };
            let conn = live.conn.clone();
            self.details.insert(key.clone(), DetailState::Loading);
            let task = cx.background_executor().spawn(async move {
                let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
                db::table_details(c.as_mut(), &schema, &table)
            });
            cx.spawn(async move |this, cx| {
                let r = task.await;
                let _ = this.update(cx, |this, cx| {
                    // Dropped by a refresh or disconnect meanwhile: a new load follows.
                    if !matches!(this.details.get(&key), Some(DetailState::Loading)) {
                        return;
                    }
                    this.details.insert(key, r.map_or_else(DetailState::Failed, DetailState::Ready));
                    this.rebuild();
                    cx.notify();
                });
            })
            .detach();
        }
        self.rebuild();
    }

    pub fn refresh(&mut self, di: usize, cx: &mut Context<Self>) {
        let Some(live) = self.live(di) else {
            self.states.remove(&self.sources[di].id);
            return self.connect(di, After::Nothing, cx);
        };
        let conn = live.conn.clone();
        let id = self.sources[di].id.clone();
        let t0 = Instant::now();
        let task = cx.background_executor().spawn(async move {
            let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
            db::introspect(c.as_mut())
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(s) => {
                        if let Some(ConnState::Live(l)) = this.states.get_mut(&id) {
                            l.set_schemas(s);
                        }
                        this.forget_details(&id);
                        this.status(trf("Database refreshed in {ms} ms", &[("ms", &t0.elapsed().as_millis().to_string())]), cx);
                    }
                    Err(e) => this.toast(trf("Refresh failed: {e}", &[("e", &first_line(&e))]), true, cx),
                }
                this.rebuild();
                this.fetch_details(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Run a grid's statement again (Refresh in a data grid).
    pub fn reload(&mut self, grid: Entity<GridView>, cx: &mut Context<Self>) {
        let Some((id, sql)) = grid.read(cx).source.clone() else { return };
        if let Some(di) = self.index_of(&id) {
            if self.asks(di, &sql) {
                return cx.emit(DbEvent::Confirm(id, sql, None));
            }
            self.connect(di, After::Run { grid, sql }, cx);
        }
    }

    fn new_grid(&mut self, title: String, cx: &mut Context<Self>) -> Entity<GridView> {
        let root = self.root.clone();
        let g = cx.new(|cx| {
            let mut g = GridView::new(title, cx);
            g.export_dir = Some(root);
            g
        });
        cx.subscribe(&g, |this: &mut Self, g, ev: &GridEvent, cx| match ev {
            GridEvent::Cancel => {
                if let Some(c) = &this.running {
                    c.start(|| ());
                }
            }
            GridEvent::Reload => {
                let di = g.read(cx).source.as_ref().and_then(|s| this.index_of(&s.0));
                if di.is_some_and(|di| this.live(di).is_some()) {
                    this.reload(g, cx);
                }
            }
            GridEvent::Query => {
                let (Some(sql), Some(id)) = (g.read(cx).table_query(), g.read(cx).source.as_ref().map(|s| s.0.clone())) else { return };
                g.update(cx, |g, _| {
                    g.source = Some((id.clone(), sql.clone()));
                    g.origin = None;
                });
                if let Some(di) = this.sources.iter().position(|s| s.id == id) {
                    this.connect(di, After::Run { grid: g, sql }, cx);
                }
            }
            GridEvent::Page(offset) => this.page(g, *offset, cx),
            GridEvent::Submit(stmts) => this.submit(g, stmts.clone(), cx),
            GridEvent::Export(format, path) => this.export(g, *format, path.clone(), cx),
            GridEvent::Open(r, c) => this.open_value(&g, *r, *c, cx),
            // Of a file's grid (`csv_view.rs`).
            GridEvent::SortFile(_) => {}
        })
        .detach();
        g
    }

    /// Enter on a key of Redis or a document of MongoDB: shows it whole in Services.
    fn open_value(&mut self, grid: &Entity<GridView>, row: usize, column: usize, cx: &mut Context<Self>) {
        let g = grid.read(cx);
        let (Some(di), Some(t), Some(o)) = (g.source.as_ref().and_then(|s| self.index_of(&s.0)), g.table.as_ref().filter(|t| t.base.is_none()), g.output()) else { return };
        let Some(cells) = o.rows.get(row) else { return };
        let of = |name: &str| o.columns.iter().position(|c| c == name).unwrap_or(column);
        let text = match self.sources[di].driver {
            Driver::Redis => db::value_command(&t.schema, cells[of("key")].as_deref().unwrap_or_default()),
            Driver::MongoDb => db::document_command(&t.schema, &t.table, cells[of("_id")].as_deref()),
            _ => return,
        };
        self.run_console(di, text, None, cx);
    }

    /// The grid's data source and live connection.
    fn grid_conn(&self, grid: &Entity<GridView>, cx: &App) -> Option<(usize, Conn)> {
        let id = grid.read(cx).source.as_ref()?.0.clone();
        let di = self.sources.iter().position(|s| s.id == id)?;
        Some((di, self.live(di)?.conn.clone()))
    }

    fn submit(&mut self, grid: Entity<GridView>, stmts: Vec<db::Statement>, cx: &mut Context<Self>) {
        let production = grid.read(cx).source.as_ref().and_then(|s| self.sources.iter().find(|x| x.id == s.0)).is_some_and(DataSource::is_production);
        if production {
            return cx.emit(DbEvent::ConfirmSubmit(grid, stmts));
        }
        self.submit_confirmed(grid, stmts, cx);
    }

    /// Run a grid's reviewed changes in one transaction, then load its rows again.
    pub(super) fn submit_confirmed(&mut self, grid: Entity<GridView>, stmts: Vec<db::Statement>, cx: &mut Context<Self>) {
        let Some((_, conn)) = self.grid_conn(&grid, cx) else {
            return grid.update(cx, |g, cx| g.submit_failed(tr("Not connected: refresh the data (Ctrl+F5) first").into(), cx));
        };
        let task = cx.background_executor().spawn(async move {
            let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
            db::apply_changes(c.as_mut(), &stmts)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| match r {
                Ok(n) => {
                    this.status(trf("{n} row(s) changed", &[("n", &n.to_string())]), cx);
                    if let Some((id, sql)) = grid.read(cx).source.clone() {
                        if let Some(di) = this.sources.iter().position(|s| s.id == id) {
                            this.run(di, grid, sql, cx);
                        }
                    }
                }
                Err(e) => grid.update(cx, |g, cx| g.submit_failed(trf("Nothing was changed: {e}", &[("e", &first_line(&e))]), cx)),
            });
        })
        .detach();
    }

    /// Every row of a grid's statement, which runs again when only a page of them is here. One
    /// that changes data does not: then these are the rows it gave. True: there are more.
    pub(super) fn all_rows(&self, grid: &Entity<GridView>, cx: &App) -> gpui::Task<Result<(db::QueryOutput, bool), String>> {
        /// More are not compared: they are all in memory.
        const MOST: usize = 1_000_000;
        let Some(out) = grid.read(cx).output().cloned() else { return gpui::Task::ready(Err(tr("The query has no rows").into())) };
        let partial = out.truncated || out.offset > 0;
        let conn = self.grid_conn(grid, cx).filter(|(di, _)| partial && db::safe_to_rerun(&out.statement, self.sources[*di].driver));
        cx.background_executor().spawn(async move {
            let Some((_, conn)) = conn else { return Ok(((*out).clone(), partial)) };
            let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
            let o = db::run_page(c.as_mut(), &out.statement, 0, MOST)?;
            let cut = o.truncated;
            Ok((o, cut))
        })
    }

    /// Write all rows of a grid's statement to `path` (they run again without the page limit).
    /// A statement that changes data (`INSERT … RETURNING`) does not run again: the rows it
    /// returned, as shown, are written.
    fn export(&mut self, grid: Entity<GridView>, format: ExportFormat, path: PathBuf, cx: &mut Context<Self>) {
        let GridState::Done { out, .. } = &grid.read(cx).state else { return };
        let stmt = out.statement.clone();
        let Some((di, conn)) = self.grid_conn(&grid, cx) else {
            return grid.update(cx, |g, cx| g.set_note(tr("Not connected: refresh the data (Ctrl+F5) first").into(), true, cx));
        };
        let driver = self.sources[di].driver;
        let shown = (!db::safe_to_rerun(&stmt, driver)).then(|| out.clone());
        // Rows beyond the page exist but are not written: said in the note, not left to guess.
        let only_shown = shown.as_ref().is_some_and(|o| o.truncated || o.offset > 0);
        let table = match &grid.read(cx).table {
            Some(t) if t.base.is_none() => db::table_name(driver, &t.schema, &t.table),
            _ => "result".to_string(),
        };
        grid.update(cx, |g, cx| g.set_note(trf("Exporting to {path}…", &[("path", &path.display().to_string())]), false, cx));
        let task = cx.background_executor().spawn(async move {
            let rerun;
            let o = match &shown {
                Some(o) => o.as_ref(),
                None => {
                    let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
                    rerun = c.run(&stmt, usize::MAX)?;
                    &rerun
                }
            };
            let text = match format {
                ExportFormat::Csv => db::to_csv(o),
                ExportFormat::Json => db::to_json(o),
                ExportFormat::Inserts => db::to_inserts(driver, &table, o),
            };
            std::fs::write(&path, text).map_err(|e| trf("Cannot write {path}: {e}", &[("path", &path.display().to_string()), ("e", &e.to_string())]))?;
            Ok::<_, String>((o.rows.len(), path))
        });
        cx.spawn(async move |_, cx| {
            let r = task.await;
            let _ = grid.update(cx, |g, cx| match r {
                Ok((n, p)) if only_shown => g.set_note(
                    trf(
                        "Exported only the {n} rows shown to {path}: the statement changes data, so it was not run again for the rest",
                        &[("n", &n.to_string()), ("path", &p.display().to_string())],
                    ),
                    true,
                    cx,
                ),
                Ok((n, p)) => g.set_note(trf("Exported {n} rows to {path}", &[("n", &n.to_string()), ("path", &p.display().to_string())]), false, cx),
                Err(e) => g.set_note(first_line(&e), true, cx),
            });
        })
        .detach();
    }

    /// Ctrl+B on a table or view: its DDL in an editor tab (a file in the config folder).
    pub fn jump_to_ddl(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(self.selected) else { return };
        let (di, si, ti) = match row.kind {
            RowKind::Table(d, s, t) | RowKind::Column(d, s, t, _) => (d, s, t),
            _ => return self.toast(tr("Select a table or view to jump to its DDL").into(), false, cx),
        };
        let Some(live) = self.live(di) else { return };
        let Some((schema, table)) = live.schemas.get(si).and_then(|s| Some((s.name.clone(), s.tables.get(ti)?.name.clone()))) else { return };
        let conn = live.conn.clone();
        let ds = self.sources[di].clone();
        let path = db::config_dir().join("ddl").join(db::safe_id(&ds.id)).join(format!("{}.sql", sanitize(&format!("{schema}.{table}"))));
        let task = cx.background_executor().spawn(async move {
            let ddl = {
                let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
                db::table_ddl(c.as_mut(), &schema, &table)?
            };
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            let text = format!("-- {} · {schema}.{table} (generated by Litebrisk IDE; changes here are not applied)\n\n{ddl}", ds.display_name());
            std::fs::write(&path, text).map_err(|e| e.to_string())?;
            Ok::<_, String>(path)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| match r {
                Ok(p) => cx.emit(DbEvent::OpenFile(p)),
                Err(e) => this.toast(trf("Cannot get the DDL: {e}", &[("e", &first_line(&e))]), true, cx),
            });
        })
        .detach();
    }

    /// Another page of the statement a grid shows (◀ ▶).
    fn page(&mut self, grid: Entity<GridView>, offset: usize, cx: &mut Context<Self>) {
        let GridState::Done { out, .. } = &grid.read(cx).state else { return };
        let stmt = out.statement.clone();
        let Some(id) = grid.read(cx).source.as_ref().map(|s| s.0.clone()) else { return };
        let Some(di) = self.sources.iter().position(|s| s.id == id) else { return };
        // Another page runs the statement again: not one that changes data.
        if !db::safe_to_rerun(&stmt, self.sources[di].driver) {
            let note = tr("This statement changes data: it does not run again for another page").to_string();
            return grid.update(cx, |g, cx| g.set_note(note, true, cx));
        }
        let Some(live) = self.live(di) else {
            return self.toast(tr("Not connected: refresh the results (Ctrl+F5) first").into(), true, cx);
        };
        let conn = live.conn.clone();
        self.running = Some(live.cancel.clone());
        grid.update(cx, |g, cx| g.set_running(&stmt, cx));
        let task = cx.background_executor().spawn(async move {
            let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
            db::run_page(c.as_mut(), &stmt, offset, settings::db_page_size())
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.running = None;
                grid.update(cx, |g, cx| match r {
                    Ok(o) => {
                        let m = o.summary();
                        g.set_output(o, m, cx)
                    }
                    Err(e) => g.set_error(e, cx),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Run `sql` from a console of data source `di`; the output goes to Services.
    pub fn run_console(&mut self, di: usize, sql: String, origin: Option<(PathBuf, usize, usize)>, cx: &mut Context<Self>) {
        if self.asks(di, &sql) {
            return cx.emit(DbEvent::Confirm(self.sources[di].id.clone(), sql, origin));
        }
        self.run_confirmed(di, sql, origin, cx);
    }

    /// The same, once the user has agreed to what it changes.
    pub(super) fn run_confirmed(&mut self, di: usize, sql: String, origin: Option<(PathBuf, usize, usize)>, cx: &mut Context<Self>) {
        let grid = match &self.results {
            Some(g) => g.clone(),
            None => {
                let g = self.new_grid(tr("Output").into(), cx);
                self.results = Some(g.clone());
                g
            }
        };
        let id = self.sources[di].id.clone();
        let title = self.sources[di].display_name();
        grid.update(cx, |g, _| {
            g.title = title;
            g.source = Some((id, sql.clone()));
            g.origin = origin;
            g.fresh_console = true;
        });
        cx.emit(DbEvent::ShowResults);
        self.connect(di, After::Run { grid, sql }, cx);
    }

    /// The console file of data source `di`, created if missing; it connects in the
    /// background when a console opens. `None` (with a toast) when the
    /// file cannot be created.
    pub fn console(&mut self, di: usize, cx: &mut Context<Self>) -> Option<PathBuf> {
        let ds = self.sources.get(di)?.clone();
        let path = console_path(&ds);
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if !path.exists() {
            if let Err(e) = std::fs::write(&path, "") {
                self.toast(trf("Cannot create console: {e}", &[("e", &e.to_string())]), true, cx);
                return None;
            }
        }
        self.last_used = Some(ds.id.clone());
        self.connect(di, After::Nothing, cx);
        Some(path)
    }

    /// F4 / double-click: tables and views open their data; data sources open a console;
    /// the rest expand.
    pub fn open_selected(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(self.selected).cloned() else { return };
        let (di, si, ti) = match row.kind {
            RowKind::Table(d, s, t) | RowKind::Column(d, s, t, _) => (d, s, t),
            RowKind::Source(d) => {
                if let Some(path) = self.console(d, cx) {
                    cx.emit(DbEvent::OpenFile(path));
                }
                return;
            }
            _ => return self.toggle(self.selected, cx),
        };
        let Some(live) = self.live(di) else { return };
        let (Some(schema), driver) = (live.schemas.get(si), self.sources[di].driver) else { return };
        let Some(table) = schema.tables.get(ti) else { return };
        let view = TableView { schema: schema.name.clone(), table: table.name.clone(), ..Default::default() };
        let sql = view.query(driver);
        let id = self.sources[di].id.clone();
        let title = table.name.clone();
        let pk: Vec<String> = table.columns.iter().filter(|c| c.primary_key).map(|c| c.name.clone()).collect();
        let editable = table.kind == TableKind::Table && driver.spec().edit && !self.sources[di].read_only;
        // The catalog of ODBC gives the key of one table at a time.
        let unread = (editable && matches!(driver, Driver::Odbc(_))).then(|| (live.conn.clone(), schema.name.clone(), table.name.clone()));
        // Bring back the tab of the same table, with its sort and filter.
        self.tables.retain(|g| g.upgrade().is_some());
        let same =
            |g: &GridView| g.source.as_ref().is_some_and(|s| s.0 == id) && g.table.as_ref().is_some_and(|t| t.schema == view.schema && t.table == view.table);
        if let Some(g) = self.tables.iter().filter_map(|g| g.upgrade()).find(|g| same(g.read(cx))) {
            cx.emit(DbEvent::ShowGrid(g));
            return;
        }
        let g = self.new_grid(title, cx);
        g.update(cx, |g, cx| {
            g.source = Some((id, sql.clone()));
            g.set_table(view, driver, cx);
            g.pk = if editable { pk } else { Vec::new() };
        });
        if let Some((conn, schema, table)) = unread {
            let task = cx.background_executor().spawn(async move {
                let mut c = conn.lock().unwrap_or_else(|p| p.into_inner());
                db::table_details(c.as_mut(), &schema, &table)
            });
            let g = g.downgrade();
            cx.spawn(async move |_, cx| {
                // Without its key the table is shown, and cannot be edited.
                let key = task.await.ok().and_then(|d| d.keys.into_iter().find(|k| k.kind == KeyKind::Primary));
                let _ = g.update(cx, |g, _| g.pk = key.map(|k| k.columns).unwrap_or_default());
            })
            .detach();
        }
        self.tables.push(g.downgrade());
        cx.emit(DbEvent::ShowGrid(g.clone()));
        self.connect(di, After::Run { grid: g, sql }, cx);
    }

    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix).cloned() else { return };
        if !row.expandable {
            return;
        }
        if self.expanded.contains(&row.key) {
            self.expanded.remove(&row.key);
        } else {
            self.expanded.insert(row.key.clone());
            if let RowKind::Source(di) = row.kind {
                if !matches!(self.states.get(&self.sources[di].id), Some(ConnState::Live(_) | ConnState::Connecting(_))) {
                    self.states.remove(&self.sources[di].id);
                    self.connect(di, After::Nothing, cx);
                }
            }
        }
        self.rebuild();
        self.fetch_details(cx);
        cx.notify();
    }

    /// Keys in the Database tree that the keymap doesn't bind.
    pub fn tree_key(&mut self, k: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let n = self.rows.len();
        if k.key != "delete" {
            self.delete_armed = None;
        }
        match k.key.as_str() {
            "up" => self.selected = self.selected.saturating_sub(1),
            "down" => self.selected = (self.selected + 1).min(n.saturating_sub(1)),
            "pageup" => self.selected = self.selected.saturating_sub(15),
            "pagedown" => self.selected = (self.selected + 15).min(n.saturating_sub(1)),
            "home" => self.selected = 0,
            "end" => self.selected = n.saturating_sub(1),
            "right" => {
                let Some(r) = self.rows.get(self.selected).cloned() else { return true };
                if r.expandable && !self.expanded.contains(&r.key) {
                    self.toggle(self.selected, cx);
                } else if self.rows.get(self.selected + 1).is_some_and(|x| x.depth > r.depth) {
                    self.selected += 1;
                }
            }
            "left" => {
                let Some(r) = self.rows.get(self.selected).cloned() else { return true };
                if r.expandable && self.expanded.contains(&r.key) {
                    self.toggle(self.selected, cx);
                } else if let Some(p) = (0..self.selected).rev().find(|&i| self.rows[i].depth < r.depth) {
                    self.selected = p;
                }
            }
            "enter" => match self.rows.get(self.selected).map(|r| r.kind.clone()) {
                Some(RowKind::Table(..) | RowKind::Column(..)) => self.open_selected(cx),
                _ => self.toggle(self.selected, cx),
            },
            "space" => match self.rows.get(self.selected).map(|r| &r.kind) {
                Some(RowKind::Source(di)) => self.mark(*di),
                _ => return false,
            },
            "delete" => {
                let Some(di) = self.selected_source() else { return true };
                if !matches!(self.rows.get(self.selected).map(|r| &r.kind), Some(RowKind::Source(_))) {
                    return true;
                }
                let id = self.sources[di].id.clone();
                if self.delete_armed.as_deref() == Some(id.as_str()) {
                    self.delete_armed = None;
                    self.disconnect(di, cx);
                    let ds = self.sources.remove(di);
                    db::forget_password(&ds.secret_key());
                    // Saved before passwords were keyed by the server too.
                    db::forget_password(&ds.id);
                    if let Err(e) = db::log::clear(&ds.id) {
                        self.toast(trf("Cannot delete the query history: {e}", &[("e", &e.to_string())]), true, cx);
                    }
                    self.marked.retain(|m| *m != ds.id);
                    if let Err(e) = self.save() {
                        self.toast(e, true, cx);
                    }
                    self.rebuild();
                    self.status(trf("Removed data source {name}", &[("name", &ds.display_name())]), cx);
                } else {
                    let name = self.sources[di].display_name();
                    self.delete_armed = Some(id);
                    self.toast(trf("Press Delete again to remove data source '{name}'", &[("name", &name)]), false, cx);
                }
            }
            _ => return false,
        }
        self.scroll.scroll_to_item(self.selected, gpui::ScrollStrategy::Top);
        cx.notify();
        true
    }

    // --- Data Source dialog --------------------------------------------------------------

    pub fn open_dialog(&mut self, editing: Option<usize>, note: Option<String>, after: Option<After>, cx: &mut Context<Self>) {
        let ds = editing.and_then(|i| self.sources.get(i).cloned()).unwrap_or_else(|| DataSource::new(Driver::Postgres));
        let password = if editing.is_some() { self.password_for(&ds).unwrap_or_default() } else { String::new() };
        let field = if note.is_some() {
            Field::Password
        } else if editing.is_some() {
            Field::Name
        } else {
            Field::Host
        };
        self.dialog = Some(Dialog {
            port: if ds.port == 0 { String::new() } else { ds.port.to_string() },
            ds,
            editing,
            password,
            password_dirty: false,
            field,
            select_all: false,
            testing: false,
            test: None,
            note,
            after,
            scroll: Default::default(),
        });
        self.look_for_odbc(cx);
        cx.emit(DbEvent::FocusKeys);
        cx.notify();
    }

    /// Reads what the system has for ODBC, once a driver in the dialog needs it.
    fn look_for_odbc(&mut self, cx: &mut Context<Self>) {
        let wanted = self.dialog.as_ref().is_some_and(|d| matches!(d.ds.driver, Driver::Odbc(_) | Driver::SqlServer));
        if !wanted || self.installed.is_some() {
            return;
        }
        let task = cx.background_executor().spawn(async { Ok::<_, String>(Installed { drivers: db::odbc_drivers()?, sources: db::odbc_sources()? }) });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                this.installed = Some(r);
                cx.notify();
            });
        })
        .detach();
    }

    /// What this machine needs for the driver in the dialog, with where to get it.
    fn dialog_needs(&self, d: &Dialog) -> Option<(String, Option<&'static str>)> {
        match (d.ds.driver, self.installed.as_ref()) {
            (Driver::DuckDb, _) => Some((tr("Read by the duckdb package of the project's interpreter; when it has none, connecting offers to install it.").into(), None)),
            (Driver::SqlServer | Driver::Odbc(_), Some(Err(e))) => Some((e.clone(), None)),
            (Driver::SqlServer, Some(Ok(i))) if !db::has_mssql_driver(&i.drivers) => {
                Some((tr("Microsoft's ODBC driver is not installed. It is needed: \"ODBC Driver 18 for SQL Server\".").into(), Some(db::MSSQL_DRIVER_LINK)))
            }
            (Driver::Odbc(_), Some(Ok(i))) if i.drivers.is_empty() => Some((tr("No ODBC drivers are installed. Install the one of your database first.").into(), None)),
            _ => None,
        }
    }

    fn dialog_text(d: &mut Dialog, f: Field) -> Option<&mut String> {
        Some(match f {
            Field::Name => &mut d.ds.name,
            Field::Host => &mut d.ds.host,
            Field::Port => &mut d.port,
            Field::User => &mut d.ds.user,
            Field::Password => {
                d.password_dirty = true;
                &mut d.password
            }
            Field::Database => &mut d.ds.database,
            Field::File => &mut d.ds.file,
            Field::AuthDatabase => &mut d.ds.auth_database,
            Field::Connection => &mut d.ds.connection,
            _ => return None,
        })
    }

    fn dialog_toggle(&mut self, f: Field, back: bool, cx: &mut Context<Self>) {
        let sources = self.installed.as_ref().and_then(|i| i.as_ref().ok()).map(Installed::choices).unwrap_or_default();
        let Some(d) = self.dialog.as_mut() else { return };
        let step = |at: Option<usize>, n: usize| match at {
            Some(i) if back => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None => 0,
        };
        match f {
            Field::Driver => {
                let all = Driver::ALL;
                // The quotes ODBC was found to use do not tell it from itself.
                let same = |x: &Driver| std::mem::discriminant(x) == std::mem::discriminant(&d.ds.driver);
                d.ds.set_driver(all[step(all.iter().position(same), all.len())]);
                d.port = if d.ds.port == 0 { String::new() } else { d.ds.port.to_string() };
            }
            Field::Ssl => {
                let all = d.ds.driver.spec().ssl;
                d.ds.ssl = all[step(all.iter().position(|s| *s == d.ds.ssl), all.len())];
            }
            Field::SignIn => d.ds.windows_sign_in = !d.ds.windows_sign_in,
            Field::Kind => d.ds.production = Some(d.ds.production != Some(true)),
            Field::ReadOnly => d.ds.read_only = !d.ds.read_only,
            Field::Source if !sources.is_empty() => {
                let at = sources.iter().position(|s| s.1 == d.ds.connection);
                d.ds.connection = sources[step(at, sources.len())].1.clone();
            }
            Field::SavePassword => d.ds.save_password = !d.ds.save_password,
            _ => {}
        }
        d.test = None;
        self.look_for_odbc(cx);
    }

    fn dialog_commit_fields(d: &mut Dialog) {
        d.ds.port = d.port.trim().parse().unwrap_or(d.ds.driver.default_port());
        d.ds.host = d.ds.host.trim().to_string();
        d.ds.user = d.ds.user.trim().to_string();
        d.ds.database = d.ds.database.trim().to_string();
        d.ds.file = d.ds.file.trim().trim_matches('"').to_string();
        d.ds.auth_database = d.ds.auth_database.trim().to_string();
        d.ds.connection = d.ds.connection.trim().to_string();
        // A password in the string goes to the others, not into the project's file.
        if let Some(p) = d.ds.take_connection_password() {
            d.password = p;
            d.password_dirty = true;
        }
    }

    fn dialog_test(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.dialog.as_mut() else { return };
        Self::dialog_commit_fields(d);
        let python = self.python.take();
        if d.ds.driver.spec().local_code && python.is_none() {
            return cx.emit(DbEvent::WantsPython(None));
        }
        d.testing = true;
        d.test = None;
        let (ds, pw, root) = (d.ds.clone(), d.password.clone(), self.root.clone());
        let task = cx.background_executor().spawn(async move { db::test_connection(&ds, &pw, &root, python.as_ref()) });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = this.dialog.as_mut() {
                    d.testing = false;
                    d.test = Some(r);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn dialog_ok(&mut self, cx: &mut Context<Self>) {
        let Some(mut d) = self.dialog.take() else { return };
        Self::dialog_commit_fields(&mut d);
        let missing = match d.ds.driver.spec().place {
            Place::File => d.ds.file.is_empty().then_some(tr("Specify the database file")),
            Place::Connection => d.ds.connection.is_empty().then_some(tr("Specify the connection string")),
            Place::Server => d.ds.host.is_empty().then_some(tr("Specify the host")),
        };
        if let Some(m) = missing {
            d.test = Some(Err(m.into()));
            self.dialog = Some(d);
            cx.notify();
            return;
        }
        if d.ds.name.trim().is_empty() {
            d.ds.name = d.ds.display_name();
        }
        let id = d.ds.id.clone();
        let key = d.ds.secret_key();
        let before = d.editing.and_then(|i| self.sources.get(i)).cloned();
        // The user saves the one from .env: from now on it is in dataSources.json.
        if self.env_source.as_ref() == Some(&id) {
            self.env_source = None;
        }
        // A password typed here (or the one of a new data source) is the password. Left as
        // "<saved>", it is the one known before this edit (saved, also under the old bare-id
        // key, or entered this session), kept when the user changed the server here; none known
        // stays none, so the next connect asks instead of an empty one replacing it.
        let password = match &before {
            Some(b) if !d.password_dirty => self.password_for(b),
            _ => Some(d.password.clone()),
        };
        if let Some(old) = before.as_ref().map(DataSource::secret_key).filter(|old| *old != key) {
            db::forget_password(&old);
            self.session_passwords.remove(&old);
        }
        // Password storage: "Forever" keeps it encrypted per user; "Never" only for this session.
        if d.ds.has_password() {
            if !d.ds.save_password {
                db::forget_password(&key);
                db::forget_password(&id);
            }
            if let Some(pw) = password {
                if d.ds.save_password && db::load_password(&key).as_deref() != Some(pw.as_str()) {
                    if let Err(e) = db::store_password(&key, &pw) {
                        self.toast(trf("Cannot save password: {e}", &[("e", &e.to_string())]), true, cx);
                    }
                }
                self.session_passwords.insert(key, pw);
            }
        }
        let di = match d.editing {
            Some(i) if i < self.sources.len() => {
                if self.sources[i] != d.ds {
                    self.states.remove(&id);
                }
                self.sources[i] = d.ds.clone();
                i
            }
            _ => {
                self.sources.push(d.ds.clone());
                self.sources.len() - 1
            }
        };
        if let Err(e) = self.save() {
            self.toast(e, true, cx);
        }
        if matches!(self.states.get(&id), Some(ConnState::Failed(_))) {
            self.states.remove(&id);
        }
        self.rebuild();
        self.selected = self.rows.iter().position(|r| r.kind == RowKind::Source(di)).unwrap_or(0);
        cx.emit(DbEvent::ShowWindow);
        self.connect(di, d.after.unwrap_or(After::Nothing), cx);
        cx.notify();
    }

    pub fn dialog_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        let Some(d) = self.dialog.as_mut() else { return };
        let order = fields(&d.ds);
        let pos = order.iter().position(|f| *f == d.field).unwrap_or(0);
        match k.key.as_str() {
            "escape" => {
                self.dialog = None;
                cx.emit(DbEvent::DialogClosed);
            }
            "enter" => return self.dialog_ok(cx),
            "t" if m.alt => return self.dialog_test(cx),
            "tab" | "down" | "up" => {
                let back = (k.key == "tab" && m.shift) || k.key == "up";
                d.field = order[if back { (pos + order.len() - 1) % order.len() } else { (pos + 1) % order.len() }];
                d.select_all = d.field.is_text();
                // What is missing for the driver takes room from the fields.
                d.scroll.scroll_to_item(order.iter().position(|f| *f == d.field).unwrap_or(0));
            }
            "left" | "right" | "space" if !d.field.is_text() => {
                let f = d.field;
                self.dialog_toggle(f, k.key == "left", cx);
            }
            "backspace" => {
                let f = d.field;
                let all = d.select_all || m.control;
                d.select_all = false;
                if let Some(t) = Self::dialog_text(d, f) {
                    if all {
                        t.clear();
                    } else {
                        t.pop();
                    }
                }
                d.test = None;
            }
            "a" if m.control => d.select_all = true,
            "v" if m.control => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let t = t.trim().to_string();
                    let looks_url = t.contains("://") || t.starts_with("jdbc:") || t.starts_with("sqlite:");
                    if looks_url && matches!(d.field, Field::Host | Field::Name | Field::File) {
                        if t.starts_with("mongodb+srv:") {
                            d.note = Some(tr("Addresses with mongodb+srv need a kind of DNS lookup that is not supported. Enter the host and port of one of the servers.").into());
                        } else if let Some(pw) = d.ds.apply_url(&t) {
                            d.port = if d.ds.port == 0 { String::new() } else { d.ds.port.to_string() };
                            if let Some(pw) = pw {
                                d.password = pw;
                                d.password_dirty = true;
                            }
                            d.note = Some(tr("Filled from the pasted URL").into());
                            if !fields(&d.ds).contains(&d.field) {
                                d.field = Field::Name;
                            }
                        }
                    } else {
                        let f = d.field;
                        let all = d.select_all;
                        d.select_all = false;
                        if let Some(s) = Self::dialog_text(d, f) {
                            if all {
                                s.clear();
                            }
                            s.push_str(t.lines().next().unwrap_or(""));
                        }
                    }
                    d.test = None;
                }
            }
            _ => {
                if !(m.control || m.alt || m.platform) {
                    if let Some(ch) = crate::keys::typed_text(k) {
                        if !ch.chars().any(|c| c.is_control()) {
                            let f = d.field;
                            let all = d.select_all;
                            d.select_all = false;
                            if f == Field::Port && !ch.chars().all(|c| c.is_ascii_digit()) {
                                return;
                            }
                            if let Some(s) = Self::dialog_text(d, f) {
                                if all {
                                    s.clear();
                                }
                                s.push_str(ch);
                            }
                            d.test = None;
                        }
                    }
                }
            }
        }
        cx.notify();
    }

    /// What a tree row shows.
    fn row_line(&self, ix: usize, row: &Row) -> RowLine {
        let (icon, icon_color, label, detail, label_color): (String, gpui::Hsla, String, String, gpui::Hsla) = match &row.kind {
            RowKind::Source(di) => {
                let ds = &self.sources[*di];
                let (b, c) = driver_badge(ds.driver);
                let detail = match self.states.get(&ds.id) {
                    Some(ConnState::Live(l)) => l.version.clone(),
                    Some(ConnState::Connecting(_)) => tr("connecting…").into(),
                    Some(ConnState::Failed(_)) => tr("failed").into(),
                    None => match ds.driver.spec().place {
                        Place::File => ds.file.clone(),
                        Place::Connection => String::new(),
                        Place::Server => format!("{}:{}", ds.host, ds.port),
                    },
                };
                let live = matches!(self.states.get(&ds.id), Some(ConnState::Live(_)));
                let marks = [ds.is_production().then(|| tr("production")), ds.read_only.then(|| tr("read-only"))];
                let detail = marks.into_iter().flatten().map(str::to_string).chain([detail]).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                (b.into(), if ds.is_production() { Theme::error() } else { c }, ds.display_name(), detail, if live { Theme::text() } else { Theme::text_muted() })
            }
            // Schema, table and column rows exist only while their data source is live.
            RowKind::Schema(di, si) => match self.live(*di).and_then(|l| l.schemas.get(*si)) {
                Some(s) => ("◇".into(), Theme::text_muted(), s.name.clone(), format!("{}", s.tables.len()), Theme::text()),
                None => (String::new(), Theme::text_muted(), String::new(), String::new(), Theme::text()),
            },
            RowKind::Table(di, si, ti) => match self.live(*di).and_then(|l| l.schemas.get(*si)?.tables.get(*ti)) {
                Some(t) => {
                    let (g, c) = if t.kind == TableKind::View { ("◫", Theme::hues().purple) } else { ("▦", Theme::hues().blue) };
                    (g.into(), c, t.name.clone(), String::new(), Theme::text())
                }
                None => (String::new(), Theme::text_muted(), String::new(), String::new(), Theme::text()),
            },
            RowKind::Column(di, si, ti, ci) => match self.live(*di).and_then(|l| l.schemas.get(*si)?.tables.get(*ti)?.columns.get(*ci)) {
                Some(c) => {
                    let icon = if c.primary_key { "⚷" } else { "▪" };
                    let color = if c.primary_key { Theme::hues().orange } else { Theme::text_dim() };
                    let null = if c.nullable { "" } else { " not null" };
                    (icon.into(), color, c.name.clone(), format!("{}{null}", c.type_name), Theme::text())
                }
                None => (String::new(), Theme::text_muted(), String::new(), String::new(), Theme::text()),
            },
            RowKind::Detail(_, icon, label, detail) => (icon.to_string(), detail_color(icon), label.clone(), detail.clone(), Theme::text()),
            RowKind::Message(_, m, err) => (
                if *err { "!".into() } else { "…".into() },
                Theme::text_muted(),
                m.clone(),
                String::new(),
                if *err { Theme::error() } else { Theme::text_muted() },
            ),
        };
        let marked = matches!(&row.kind, RowKind::Source(di) if self.marked.contains(&self.sources[*di].id));
        RowLine { ix, row: row.clone(), selected: ix == self.selected || marked, open: self.expanded.contains(&row.key), icon, icon_color, label, detail, label_color }
    }
}

/// A tree row as it is drawn.
struct RowLine {
    ix: usize,
    row: Row,
    selected: bool,
    open: bool,
    icon: String,
    icon_color: gpui::Hsla,
    label: String,
    detail: String,
    label_color: gpui::Hsla,
}

/// The Database tool window.
#[cfg(feature = "smoke")]
impl DbModel {
    pub(super) fn connected_for_smoke(&self) -> bool {
        self.states.values().any(|s| matches!(s, ConnState::Live(_)))
    }

    /// The key of the selected row (`ds:…/s:…/t:…`).
    pub(super) fn selected_for_smoke(&self) -> Option<String> {
        self.rows.get(self.selected).map(|r| r.key.clone())
    }

    pub(super) fn password_for_smoke(&mut self, ds: &DataSource, password: &str) {
        self.session_passwords.insert(ds.secret_key(), password.into());
    }

    /// What the dialog says is missing, once it has looked.
    pub(super) fn needs_for_smoke(&self) -> Option<Option<String>> {
        self.installed.as_ref()?;
        Some(self.dialog.as_ref().and_then(|d| self.dialog_needs(d)).map(|n| n.0))
    }

    pub(super) fn dialog_for_smoke(&mut self, driver: Driver, cx: &mut Context<Self>) {
        self.open_dialog(None, None, None, cx);
        if let Some(d) = &mut self.dialog {
            d.ds.set_driver(driver);
            d.port = d.ds.port.to_string();
        }
        self.look_for_odbc(cx);
    }

    pub(super) fn select_source_for_smoke(&mut self, id: &str, cx: &mut Context<Self>) {
        self.selected = self.rows.iter().position(|r| r.key == format!("ds:{id}")).unwrap_or(0);
        cx.notify();
    }
}

impl Render for DbModel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.rows.len();
        // The header buttons run the workspace's actions, with the tool window focused.
        let tool = |id: &'static str, glyph: &'static str, action: Action, cx: &mut Context<Self>| {
            crate::ui_kit::header_action(id)
                .on_click(cx.listener(move |this, _, w, cx| {
                    w.focus(&this.focus);
                    cx.emit(DbEvent::Dispatch(action));
                }))
                .child(crate::icons::glyph(glyph, 14., Theme::text_muted()))
        };
        let header = crate::ui_kit::tool_header()
            .gap(px(2.))
            .child(crate::ui_kit::tool_title(tr("Database")))
            .child(div().flex_1())
            .child(tool("db-new", "+", Action::NewDataSource, cx))
            .child(tool("db-refresh", "⟳", Action::RefreshDatabase, cx))
            .child(tool("db-props", "⚙", Action::DataSourceProperties, cx))
            .child(tool("db-console", "▤", Action::OpenQueryConsole, cx))
            .child(tool("db-disconnect", "⏻", Action::Disconnect, cx));
        let body: gpui::AnyElement = if n == 0 {
            div()
                .p(px(14.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .text_size(ui_px(13.))
                .text_color(Theme::text_muted())
                .child(tr("No data sources"))
                .child(
                    div()
                        .id("db-empty-new")
                        .text_color(Theme::accent())
                        .cursor_pointer()
                        .child(tr("+ New Data Source  (Alt+Insert)"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(DbEvent::Dispatch(Action::NewDataSource)))),
                )
                .child(div().text_size(ui_px(12.)).child(tr("PostgreSQL, MySQL / MariaDB, SQLite, SQL Server, ClickHouse, DuckDB, Redis, MongoDB, and others through ODBC. Paste a connection URL into Host to fill the form.")))
                .into_any_element()
        } else {
            uniform_list(
                "db-tree",
                n,
                cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                    let focused = this.focus.is_focused(window);
                    let lines: Vec<RowLine> = range.filter_map(|ix| this.rows.get(ix).map(|row| this.row_line(ix, row))).collect();
                    lines
                        .into_iter()
                        .map(|RowLine { ix, row, selected, open, icon, icon_color, label, detail, label_color }| {
                            // A click on the arrow folds the node; the row's own click only selects.
                            let chevron = div()
                                .id(("db-fold", ix))
                                .relative()
                                .child(crate::icons::tree_arrow(row.expandable, open, Theme::text_muted()))
                                .when(ix == 0, |d| d.child(track_fold()))
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    window.focus(&this.focus);
                                    this.selected = ix;
                                    this.toggle(ix, cx);
                                    cx.notify();
                                }));
                            let is_source = matches!(row.kind, RowKind::Source(_));
                            div()
                                .id(("db-row", ix))
                                .h(ui_px(24.))
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .pl(px(8. + row.depth as f32 * 16.))
                                .pr(px(8.))
                                .text_size(ui_px(13.))
                                .w_full()
                                .when(selected, |d| d.bg(if focused { Theme::selection_row() } else { Theme::hover_row() }))
                                .when(!selected, |d| d.hover(|s| s.bg(Theme::hover_row())))
                                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                    window.focus(&this.focus);
                                    this.selected = ix;
                                    if let (true, Some(RowKind::Source(di))) = (e.modifiers().control, this.rows.get(ix).map(|r| &r.kind)) {
                                        this.mark(*di);
                                    } else if e.click_count() == 1 {
                                        this.marked.clear();
                                    }
                                    if e.click_count() >= 2 {
                                        this.open_selected(cx);
                                    }
                                    cx.notify();
                                }))
                                .on_mouse_down(
                                    gpui::MouseButton::Right,
                                    cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                                        window.focus(&this.focus);
                                        this.selected = ix;
                                        cx.emit(DbEvent::Menu(e.position));
                                        cx.notify();
                                    }),
                                )
                                .child(chevron)
                                .child(if is_source {
                                    div()
                                        .w(px(20.))
                                        .h(ui_px(16.))
                                        .rounded(px(4.))
                                        .bg(icon_color)
                                        .text_color(Theme::bg())
                                        .text_size(ui_px(9.))
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon)
                                } else {
                                    div().w(px(16.)).text_color(icon_color).child(icon)
                                })
                                .child(div().text_color(label_color).whitespace_nowrap().child(label))
                                .child(div().text_color(Theme::text_dim()).text_size(ui_px(12.)).whitespace_nowrap().overflow_hidden().child(detail))
                        })
                        .collect()
                }),
            )
            .track_scroll(self.scroll.clone())
            .flex_1()
            .into_any_element()
        };
        div().id("database-panel").key_context("DatabaseView").track_focus(&self.focus).flex().flex_col().size_full().child(header).children(self.render_production_guess(cx)).child(body)
    }
}

impl DbModel {
    /// The Data Source dialog, drawn by the workspace over everything.
    pub fn render_dialog(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.dialog.as_ref()?;
        let title = if d.editing.is_some() { tr("Data Source Properties") } else { tr("New Data Source") };
        let field_row = |f: Field, value: gpui::AnyElement, active: bool, cx: &mut Context<Self>| {
            div()
                .id(("ds-field", f as usize))
                .min_h(ui_px(32.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().w(px(90.)).flex_none().text_color(Theme::text_muted()).child(f.label()))
                .child(
                    crate::ui_kit::input_frame(active, false, crate::ui_kit::CONTROL_H)
                        // The drivers take two lines.
                        .h_auto()
                        .min_h(px(crate::ui_kit::CONTROL_H))
                        .min_w_0()
                        .flex_1()
                        .flex_shrink()
                        .px(px(8.))
                        .cursor(if f.is_text() { gpui::CursorStyle::IBeam } else { gpui::CursorStyle::Arrow })
                        .child(value)
                        .when(active, |d| d.child(crate::ui_kit::focus_ring(crate::ui_kit::RADIUS, 0.))),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.dialog.as_ref().is_some_and(|d| d.field == f) && !f.is_text() {
                        this.dialog_toggle(f, false, cx);
                    }
                    if let Some(d) = this.dialog.as_mut() {
                        d.field = f;
                        d.select_all = false;
                    }
                    cx.notify();
                }))
        };
        let caret = || div().w(px(1.5)).h(ui_px(16.)).bg(Theme::caret());
        // One option of a choice field: a button that picks this value.
        fn choice(
            id: (&'static str, usize),
            on: bool,
            label: &'static str,
            cx: &mut Context<DbModel>,
            pick: impl Fn(&mut Dialog) + 'static,
        ) -> gpui::Stateful<gpui::Div> {
            div()
                .id(id)
                .px(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(on, |x| x.bg(Theme::selection_row()))
                .when(!on, |x| x.hover(|s| s.bg(Theme::hover_row())))
                .text_color(if on { Theme::text() } else { Theme::text_muted() })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(d) = this.dialog.as_mut() {
                        pick(d);
                        d.test = None;
                    }
                    this.look_for_odbc(cx);
                    cx.notify();
                }))
        }
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        for f in fields(&d.ds) {
            let active = d.field == f;
            let value: gpui::AnyElement = match f {
                Field::Driver => div()
                    .flex()
                    .flex_wrap()
                    .py(px(2.))
                    .gap(px(4.))
                    .children(Driver::ALL.iter().enumerate().map(|(i, &dr)| {
                        choice(("ds-driver", i), std::mem::discriminant(&dr) == std::mem::discriminant(&d.ds.driver), dr.title(), cx, move |d| {
                            d.ds.set_driver(dr);
                            d.port = if d.ds.port == 0 { String::new() } else { d.ds.port.to_string() };
                        })
                    }))
                    .into_any_element(),
                Field::Ssl => div()
                    .flex()
                    .gap(px(4.))
                    .children(d.ds.driver.spec().ssl.iter().enumerate().map(|(i, &s)| choice(("ds-ssl", i), s == d.ds.ssl, s.title(), cx, move |d| d.ds.ssl = s)))
                    .into_any_element(),
                Field::SignIn => div()
                    .flex()
                    .gap(px(4.))
                    .children(
                        [(false, tr("User and password")), (true, tr("As the Windows user"))]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (v, l))| choice(("ds-signin", i), v == d.ds.windows_sign_in, l, cx, move |d| d.ds.windows_sign_in = v)),
                    )
                    .into_any_element(),
                Field::Kind => div()
                    .flex()
                    .gap(px(4.))
                    .children(
                        [(false, tr("Development")), (true, tr("Production: ask before every change"))]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (v, l))| choice(("ds-kind", i), v == d.ds.is_production(), l, cx, move |d| d.ds.production = Some(v))),
                    )
                    .into_any_element(),
                Field::ReadOnly => {
                    // Who sees to it.
                    let refused = if d.ds.driver.spec().read_only { tr("Refused, also by the server") } else { tr("Refused, by the IDE only") };
                    div()
                        .flex()
                        .gap(px(4.))
                        .children(
                            [(false, tr("Allowed")), (true, refused)]
                                .into_iter()
                                .enumerate()
                                .map(|(i, (v, l))| choice(("ds-read-only", i), v == d.ds.read_only, l, cx, move |d| d.ds.read_only = v)),
                        )
                        .into_any_element()
                }
                Field::Source => {
                    let list = self.installed.as_ref().and_then(|i| i.as_ref().ok()).map(Installed::choices).unwrap_or_default();
                    let text = match list.iter().find(|s| s.1 == d.ds.connection) {
                        Some((name, _)) => name.clone(),
                        None if list.is_empty() => tr("no drivers, no data sources").into(),
                        None => trf("{n} drivers and data sources: ←→ puts one below", &[("n", &list.len().to_string())]),
                    };
                    div().text_color(Theme::text_muted()).one_line().child(text).into_any_element()
                }
                Field::SavePassword => div()
                    .flex()
                    .gap(px(4.))
                    .children(
                        [(true, tr("Forever")), (false, tr("Never"))]
                            .into_iter()
                            .enumerate()
                            .map(|(i, (v, l))| choice(("ds-savepw", i), v == d.ds.save_password, l, cx, move |d| d.ds.save_password = v)),
                    )
                    .into_any_element(),
                _ => {
                    let text = match f {
                        Field::Name => d.ds.name.clone(),
                        Field::Host => d.ds.host.clone(),
                        Field::Port => d.port.clone(),
                        Field::User => d.ds.user.clone(),
                        Field::Password => "•".repeat(d.password.chars().count()),
                        Field::Database => d.ds.database.clone(),
                        Field::File => d.ds.file.clone(),
                        Field::AuthDatabase => d.ds.auth_database.clone(),
                        Field::Connection => d.ds.connection.clone(),
                        _ => String::new(),
                    };
                    let placeholder = match f {
                        Field::Name => d.ds.display_name(),
                        Field::Host => tr("localhost, or paste a URL").into(),
                        Field::File if d.ds.driver == Driver::DuckDb => tr("path/to/data.duckdb (relative to the project)").into(),
                        Field::File => tr("path/to/db.sqlite3 (relative to the project)").into(),
                        Field::AuthDatabase => "admin".into(),
                        Field::Connection => tr("DSN=name, or Driver={name};Server=…;Database=…;UID=…").into(),
                        Field::Password if !d.password_dirty && d.editing.is_some() && d.ds.save_password => tr("<saved>").into(),
                        _ => String::new(),
                    };
                    let sel = active && d.select_all && !text.is_empty();
                    if text.is_empty() {
                        div().flex().when(active, |x| x.child(caret())).child(div().text_color(Theme::text_dim()).child(placeholder)).into_any_element()
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .child(div().when(sel, |x| x.bg(Theme::selection())).child(text))
                            .when(active, |x| x.child(caret()))
                            .into_any_element()
                    }
                }
            };
            rows.push(field_row(f, value, active, cx).into_any_element());
        }
        let needs = self.dialog_needs(d).map(|(text, link)| {
            div().flex().flex_wrap().gap(px(8.)).pt(px(4.)).text_size(ui_px(12.)).text_color(Theme::warning()).child(text).when_some(link, |x, link| {
                x.child(div().id("ds-get-driver").text_color(Theme::accent()).cursor_pointer().child(tr("Where to get it")).on_click(cx.listener(move |this, _, _, cx| {
                    if let Err(e) = crate::links::open_url(cx, link) {
                        this.toast(e, true, cx);
                    }
                })))
            })
        });
        let test_line: gpui::AnyElement = match (&d.test, d.testing) {
            (_, true) => div().text_color(Theme::text_muted()).child(tr("Testing connection…")).into_any_element(),
            (Some(Ok(v)), _) => div().text_color(Theme::file_added()).child(trf("✓ Succeeded: {version}", &[("version", v)])).into_any_element(),
            (Some(Err(e)), _) => div().text_color(Theme::error()).child(format!("✗ {}", first_line(e))).into_any_element(),
            (None, _) => div().text_color(Theme::text_dim()).child(d.ds.url()).into_any_element(),
        };
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .px(px(14.))
                .h(ui_px(28.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .cursor_pointer()
                .when(primary, |b| b.bg(Theme::accent()).text_color(Theme::on_accent()))
                .when(!primary, |b| b.border_1().border_color(Theme::divider()).hover(|s| s.bg(Theme::hover_row())))
                .child(label)
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(40.))
                // A modal dialog with a form: clicks outside do nothing (no lost input), Esc closes it.
                .occlude()
                .child(
                    div()
                        .id("ds-dialog")
                        .w(px(560.))
                        .max_w(gpui::relative(0.95))
                        .max_h(gpui::relative(0.92))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .p(px(16.))
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(10.))
                        .map(crate::ui_kit::floating)
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).pb(px(6.)).child(title))
                        .when_some(d.note.clone(), |x, n| x.child(div().pb(px(4.)).text_color(Theme::modified()).child(n)))
                        .child(div().id("ds-fields").flex_1().min_h_0().track_scroll(&d.scroll).overflow_y_scroll().flex().flex_col().gap(px(4.)).children(rows))
                        .children(needs)
                        .child(div().pt(px(6.)).text_size(ui_px(12.)).child(test_line))
                        .child(
                            div()
                                .pt(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id("ds-test")
                                        .text_color(Theme::accent())
                                        .cursor_pointer()
                                        .child(tr("Test Connection  Alt+T"))
                                        .on_click(cx.listener(|this, _, _, cx| this.dialog_test(cx))),
                                )
                                .child(div().flex_1())
                                .child(button("ds-cancel", tr("Cancel"), false).on_click(cx.listener(|this, _, _, cx| {
                                    this.dialog = None;
                                    cx.emit(DbEvent::FocusEditor);
                                    cx.notify();
                                })))
                                .child(button("ds-ok", tr("OK"), true).on_click(cx.listener(|this, _, _, cx| this.dialog_ok(cx)))),
                        )
                        .child(
                            div()
                                .pt(px(6.))
                                .text_size(ui_px(11.))
                                .text_color(Theme::text_dim())
                                .child(tr("Tab / ↑↓ fields · ←→ or Space switch options · Enter OK · Esc Cancel")),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl Workspace {
    /// The model, when something has used the database already.
    pub(super) fn db_if_open(&self) -> Option<Entity<DbModel>> {
        self.db.model.clone()
    }

    /// The database model, created (and the project's data sources read) on first use.
    pub(super) fn db_model(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<DbModel> {
        if let Some(m) = &self.db.model {
            return m.clone();
        }
        let (model, note) = DbModel::new(self.root.clone(), self.db.focus.clone());
        let m = cx.new(|_| model);
        // The dialog and the Services results are drawn by the workspace.
        cx.observe(&m, |t, _, cx| {
            t.refresh_diagrams(cx);
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&m, window, Self::on_db_event).detach();
        self.db.model = Some(m.clone());
        if let Some(note) = note {
            self.show_toast(note, false, cx);
        }
        m
    }

    fn on_db_event(&mut self, _: &Entity<DbModel>, ev: &DbEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            DbEvent::Toast(msg, error) => self.show_toast(msg.clone(), *error, cx),
            DbEvent::Status(msg) => self.status = msg.clone(),
            DbEvent::OpenFile(path) => self.open_file(path, window, cx),
            DbEvent::ShowGrid(g) => {
                if let Some(i) = self.tabs.iter().position(|t| matches!(t, Tab::Grid(x) if x == g)) {
                    self.active = Some(i);
                    self.focus_editor(window, cx);
                } else {
                    self.add_tab(Tab::Grid(g.clone()));
                    let f = g.read(cx).focus_handle(cx);
                    window.focus(&f);
                }
            }
            DbEvent::Menu(pos) => {
                let entries = self.db_menu(cx);
                self.open_menu(*pos, entries, cx);
            }
            DbEvent::ShowResults => {
                self.db_reports.shown = Default::default();
                self.bottom = Some(BottomTool::Services);
                self.services.selected = Some(super::services_ui::Item::Database);
            }
            DbEvent::ShowWindow => {
                self.db.open = true;
                self.plots.open = false;
                window.focus(&self.db.focus);
            }
            DbEvent::FocusKeys => window.focus(&self.focus),
            DbEvent::DialogClosed => {
                if self.db.open {
                    window.focus(&self.db.focus);
                } else {
                    self.focus_editor(window, cx);
                }
            }
            DbEvent::FocusEditor => self.focus_editor(window, cx),
            DbEvent::Dispatch(action) => self.dispatch_clicked(*action, window, cx),
            DbEvent::WantsPython(id) => {
                let root = self.root.clone();
                let python = self.helper_python(&root, cx).map(|p| db::Python { exe: p.exe, env: p.env });
                let id = id.clone();
                self.db_model(window, cx).update(cx, |m, cx| m.give_python(id, python, cx));
            }
            DbEvent::Explain(di, sql, analyze) => self.explain_now(*di, sql.clone(), *analyze, cx),
            DbEvent::NoDuckDb(id) => self.offer_duckdb(id.clone(), cx),
            DbEvent::Confirm(id, text, origin) => self.confirm_command(id.clone(), text.clone(), origin.clone(), window, cx),
            DbEvent::ConfirmSubmit(grid, stmts) => self.confirm_grid_changes(grid.clone(), stmts.clone(), window, cx),
            DbEvent::ErrorAt(path, line, col) => {
                let ed = self.tabs.iter().find_map(|t| match t {
                    Tab::Editor(e) if e.read(cx).path.as_deref() == Some(path.as_path()) => Some(e.clone()),
                    _ => None,
                });
                if let Some(ed) = ed {
                    ed.update(cx, |e, cx| e.select_on_line(*line, *col..*col + 1, cx));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn db_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        use Action as A;
        let m = self.db_model(window, cx);
        match action {
            A::ToggleDatabaseWindow => {
                if self.db.open && self.db.focus.is_focused(window) {
                    self.db.open = false;
                    self.focus_editor(window, cx);
                } else {
                    self.db.open = true;
                    self.plots.open = false;
                    window.focus(&self.db.focus);
                }
            }
            A::NewDataSource => m.update(cx, |m, cx| m.open_dialog(None, None, None, cx)),
            A::DataSourceProperties => m.update(cx, |m, cx| {
                if let Some(di) = m.selected_source() {
                    m.open_dialog(Some(di), None, None, cx);
                }
            }),
            A::OpenQueryConsole => {
                let di = if self.db.focus.is_focused(window) {
                    m.read(cx).selected_source()
                } else {
                    let path = self.active_editor().and_then(|e| e.read(cx).path.clone());
                    let db = m.read(cx);
                    path.and_then(|p| db.source_for_file(&p)).or_else(|| db.selected_source())
                };
                match di {
                    Some(di) => self.open_console(di, window, cx),
                    None => self.show_toast(tr("No data sources. Add one in the Database tool window (Alt+Insert).").into(), true, cx),
                }
            }
            A::EditTableData => m.update(cx, |m, cx| m.open_selected(cx)),
            A::RefreshDatabase => match self.focused_grid(window, cx) {
                Some(g) => m.update(cx, |m, cx| m.reload(g, cx)),
                None => m.update(cx, |m, cx| {
                    if let Some(di) = m.selected_source() {
                        m.refresh(di, cx);
                    }
                }),
            },
            A::Disconnect => m.update(cx, |m, cx| {
                if let Some(di) = m.selected_source() {
                    m.disconnect(di, cx);
                }
            }),
            A::ExecuteQuery => self.execute_console(window, cx),
            A::JumpToDdl => m.update(cx, |m, cx| m.jump_to_ddl(cx)),
            A::ShowDatabaseDiagram => self.show_db_diagram(window, cx),
            A::ExplainPlan => self.explain_plan(false, window, cx),
            A::ExplainAnalyze => self.explain_plan(true, window, cx),
            A::QueryHistory => self.open_query_history(window, cx),
            A::ImportDataFromFile => self.import_into_table(window, cx),
            A::GenerateSampleData => self.sample_data(window, cx),
            A::CompareDatabases => self.compare_databases(window, cx),
            A::GridAddRow | A::GridDeleteRows | A::GridSetNull | A::GridSubmit | A::GridRevert | A::GridExport => {
                if let Some(g) = self.focused_grid(window, cx).or_else(|| match self.active.and_then(|i| self.tabs.get(i)) {
                    Some(Tab::Grid(g)) => Some(g.clone()),
                    _ => None,
                }) {
                    g.update(cx, |g, cx| g.action(action, window, cx));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// The context menu of the selected row of the Database tree.
    fn db_menu(&self, cx: &App) -> Vec<Entry> {
        use Action as A;
        let entry = |label: &str, a: Action| self.action_entry(label, a, self.db_action_enabled(a, cx), false);
        let mut v = vec![entry(tr("New Data Source"), A::NewDataSource), entry(tr("Jump to Query Console"), A::OpenQueryConsole)];
        if self.db_action_enabled(A::JumpToDdl, cx) {
            v.extend([entry(tr("Edit Data"), A::EditTableData), entry(tr("Jump to DDL"), A::JumpToDdl)]);
        }
        let into = [(tr("Import Data from File…"), A::ImportDataFromFile), (tr("Generate Sample Data…"), A::GenerateSampleData)];
        let into: Vec<Entry> = into.into_iter().filter(|(_, a)| self.db_action_enabled(*a, cx)).map(|(l, a)| entry(l, a)).collect();
        if !into.is_empty() {
            v.push(Entry::Submenu { label: tr("Import/Export").into(), entries: into });
        }
        if self.db_action_enabled(A::CompareDatabases, cx) {
            v.push(entry(tr("Compare Databases…"), A::CompareDatabases));
        }
        v.extend([entry(tr("Query History…"), A::QueryHistory), Entry::Separator]);
        if self.db_action_enabled(A::ShowDatabaseDiagram, cx) {
            v.push(Entry::Submenu { label: tr("Diagrams").into(), entries: vec![entry(tr("Show Diagram…"), A::ShowDatabaseDiagram)] });
        }
        v.extend([
            Entry::Separator,
            entry(tr("Refresh"), A::RefreshDatabase),
            entry(tr("Disconnect"), A::Disconnect),
            entry(tr("Properties"), A::DataSourceProperties),
        ]);
        v
    }

    /// Whether a Database action has something to act on now, for the main menu: grid
    /// actions need a data tab, the tree actions a selected data source.
    pub(super) fn db_action_enabled(&self, action: Action, cx: &App) -> bool {
        use Action as A;
        let grid = matches!(self.active.and_then(|i| self.tabs.get(i)), Some(Tab::Grid(_)));
        let model = self.db.model.as_ref().map(|m| m.read(cx));
        let source = model.and_then(|m| m.selected_source());
        let table = model.and_then(|m| m.rows.get(m.selected)).is_some_and(|r| matches!(r.kind, RowKind::Table(..) | RowKind::Column(..)));
        let spec = model.zip(source).and_then(|(m, d)| m.driver(d)).map(|d| d.spec());
        match action {
            A::ImportDataFromFile => spec.is_some_and(|s| s.sql) && model.is_some_and(|m| m.selected_schema().is_some()),
            A::GenerateSampleData => spec.is_some_and(|s| s.sql) && model.and_then(|m| m.selected_table()).is_some_and(|t| t.2.kind == TableKind::Table),
            A::CompareDatabases => spec.is_some_and(|s| s.sql),
            A::QueryHistory => source.is_some(),
            A::ExplainPlan | A::ExplainAnalyze => {
                let path = self.active_editor().and_then(|e| e.read(cx).path.clone());
                let spec = model.zip(path).and_then(|(m, p)| m.driver(m.source_for_file(&p)?)).map(|d| d.spec());
                spec.is_some_and(|s| if action == A::ExplainPlan { s.plan } else { s.analyze })
            }
            A::GridAddRow | A::GridDeleteRows | A::GridSetNull | A::GridSubmit | A::GridRevert | A::GridExport => grid,
            A::RefreshDatabase => grid || source.is_some(),
            A::DataSourceProperties | A::EditTableData => source.is_some(),
            A::ShowDatabaseDiagram => spec.is_some_and(|s| s.foreign_keys),
            A::Disconnect => model.zip(source).is_some_and(|(m, d)| m.sources.get(d).is_some_and(|s| m.states.contains_key(&s.id))),
            A::JumpToDdl => table && spec.is_some_and(|s| s.ddl),
            A::ExecuteQuery => {
                let path = self.active_editor().and_then(|e| e.read(cx).path.clone());
                model.zip(path).is_some_and(|(m, p)| m.source_for_file(&p).is_some())
            }
            _ => true,
        }
    }

    pub(super) fn focused_grid(&self, window: &Window, cx: &App) -> Option<Entity<GridView>> {
        if let Some(Tab::Grid(g)) = self.active.and_then(|i| self.tabs.get(i)) {
            if g.read(cx).focus_handle(cx).is_focused(window) {
                return Some(g.clone());
            }
        }
        if let Some(g) = self.active_table(cx).map(|v| v.read(cx).grid().clone()) {
            if g.read(cx).focus_handle(cx).is_focused(window) {
                return Some(g);
            }
        }
        self.db.results(cx).filter(|g| g.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Ctrl+Enter in a SQL file: the selection or the statement at the caret.
    fn execute_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((di, sql, origin)) = self.statement_to_run(window, cx) else { return };
        if let Some(ed) = self.focused_editor(window, cx) {
            let _ = ed.update(cx, |e, _| e.save());
        }
        self.db_model(window, cx).update(cx, |m, cx| m.run_console(di, sql, origin, cx));
    }

    /// The data source of the SQL file, the selection or the statement at the caret, and where
    /// it starts.
    #[allow(clippy::type_complexity)]
    pub(super) fn statement_to_run(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<(usize, String, Option<(PathBuf, usize, usize)>)> {
        let ed = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned())?;
        let path = ed.read(cx).path.clone();
        let m = self.db_model(window, cx);
        let Some(di) = path.as_deref().and_then(|p| m.read(cx).source_for_file(p)) else {
            self.show_toast(tr("No data source for this file. Add one in the Database tool window (Alt+Insert).").into(), true, cx);
            return None;
        };
        let driver = m.read(cx).driver(di)?;
        let (sel, text, caret) = ed.update(cx, |e, _| e.sql_to_run());
        let (sql, start) = match sel {
            Some(s) => s,
            None => match db::statement_at(&text, caret, driver) {
                Some(r) => (text[r.clone()].to_string(), r.start),
                None => {
                    self.status = tr("Nothing to execute").into();
                    return None;
                }
            },
        };
        // Where the statement starts, to put the caret on an error in it.
        let before = &text[..start.min(text.len())];
        let origin = path.map(|p| (p, before.matches('\n').count(), before.rsplit('\n').next().unwrap_or("").chars().count()));
        Some((di, sql, origin))
    }

    /// Asks before a command that changes or deletes something runs in Redis or MongoDB.
    fn confirm_command(&mut self, id: String, text: String, origin: Option<(PathBuf, usize, usize)>, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        let Some(name) = m.read(cx).index_of(&id).map(|di| m.read(cx).source_name(di)) else { return };
        if m.read(cx).index_of(&id).is_some_and(|di| m.read(cx).sources[di].is_production()) {
            return self.confirm_production(id, text, origin, window, cx);
        }
        let shown: String = crate::editor::masked_message(&text).chars().take(2000).collect();
        let run = move |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            this.close_form(window, cx);
            let m = this.db_model(window, cx);
            m.update(cx, |m, cx| {
                if let Some(di) = m.index_of(&id) {
                    m.run_confirmed(di, text.clone(), origin.clone(), cx);
                }
            });
        };
        let mut f = super::db_form_ui::Form::new(trf("Run in {source}", &[("source", &name)]), tr("Run"), Vec::new(), run, cx);
        f.code = shown;
        f.warning = Some(tr("This command can change or delete data, and it cannot be taken back.").into());
        f.careful = true;
        self.open_form(f, window, cx);
    }

    /// The project's Python has no `duckdb`: offers to install it, as for the other tools.
    fn offer_duckdb(&mut self, id: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let (Ok(python), Some(m)) = (self.helper_python(&root, cx), self.db.model.clone()) else { return };
        let name = m.read(cx).index_of(&id).map(|di| m.read(cx).source_name(di)).unwrap_or_default();
        self.install_offer = Some(super::install_offer_ui::InstallOffer { package: "duckdb", python: python.exe, then: super::install_offer_ui::Then::Database(id, name) });
        cx.notify();
    }

    /// Open the query console of data source `di` in an editor tab.
    pub(super) fn open_console(&mut self, di: usize, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        if let Some(path) = m.update(cx, |m, cx| m.console(di, cx)) {
            self.open_file(&path, window, cx);
        }
    }

    /// Keys in the Database tree that the keymap doesn't bind.
    pub(super) fn db_tree_key(&mut self, k: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = self.db_model(window, cx);
        m.update(cx, |m, cx| m.tree_key(k, cx))
    }

    pub(super) fn db_dialog_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        m.update(cx, |m, cx| m.dialog_key(e, cx));
    }

    pub(super) fn render_database(&mut self, _cx: &mut Context<Self>) -> gpui::AnyElement {
        match &self.db.model {
            Some(m) => m.clone().into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// The database console's results, on the right of Services.
    pub(super) fn render_db_output(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        match self.db.results(cx) {
            Some(g) => {
                let title = g.read(cx).title.clone();
                let di = g.read(cx).source.as_ref().and_then(|s| self.db.model_ref(cx)?.index_of(&s.0));
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .h_full()
                    .child(Self::panel_header(&trf("{title} · console", &[("title", &title)])))
                    .child(div().flex_1().min_h_0().child(self.production_frame(di, g.into_any_element(), cx)))
                    .into_any_element()
            }
            None => Self::render_placeholder(
                tr("Services"),
                tr("Query results appear here. Open a console from the Database tool window (Ctrl+Shift+F10) and run a statement with Ctrl+Enter."),
            ),
        }
    }

    pub(super) fn render_ds_dialog(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let m = self.db.model.clone()?;
        m.update(cx, |m, cx| m.render_dialog(cx))
    }

    /// Smoke hook: run `sql` in a console of the first data source, print the outcome, open
    /// the first table's data.
    #[cfg(feature = "smoke")]
    pub(super) fn db_smoke(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.db_model(window, cx);
        if m.read(cx).sources.is_empty() {
            eprintln!("smoke-db: no data sources in {}", db::CONFIG_FILE);
            return;
        }
        self.db.open = true;
        self.open_console(0, window, cx);
        if let Some(ed) = self.active_editor().cloned() {
            ed.update(cx, |e, cx| e.set_initial_text(&sql, cx));
        }
        self.execute_console(window, cx);
        let bg = cx.background_executor().clone();
        let t0 = Instant::now();
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..120 {
                bg.timer(std::time::Duration::from_millis(250)).await;
                let done =
                    this.update(cx, |this, cx| this.db.results(cx).is_some_and(|g| !g.read(cx).is_running()) && this.db.running(cx).is_none()).unwrap_or(true);
                if done {
                    break;
                }
            }
            let _ = m.update(cx, |m, cx| {
                let msg = match m.results.as_ref().map(|g| &g.read(cx).state) {
                    Some(crate::grid_view::GridState::Done { message, out }) => format!("{message}; columns {:?}", out.columns),
                    Some(crate::grid_view::GridState::Failed(e)) => format!("error: {e}"),
                    _ => "no result".into(),
                };
                let tables: usize = m.live(0).map_or(0, |l| l.schemas.iter().map(|s| s.tables.len()).sum());
                eprintln!("smoke-db: {msg} (since start {:.1?}, tables {tables}, tree rows {})", t0.elapsed(), m.rows.len());
                // Open the first table's data, as F4 would.
                if let Some(ix) = m.rows.iter().position(|r| matches!(r.kind, RowKind::Table(..))) {
                    m.selected = ix;
                    m.open_selected(cx);
                }
                cx.notify();
            });
            // A real click on the data source's fold arrow folds it, a second one unfolds it.
            for step in ["fold", "unfold"] {
                bg.timer(std::time::Duration::from_millis(400)).await;
                let first = m.read_with(cx, |m, _| m.rows.first().map(|r| r.key.clone())).ok().flatten();
                let _ = this.update_in(cx, |_, window, _| match FOLD_BOUNDS.with(|c| c.get()) {
                    Some(b) => {
                        let s = window.scale_factor();
                        super::smoke::win_input::click(f32::from(b.center().x) * s, f32::from(b.center().y) * s);
                    }
                    None => eprintln!("smoke-db: FAIL the fold arrow of {first:?} was not painted"),
                });
                bg.timer(std::time::Duration::from_millis(400)).await;
                let _ = m.read_with(cx, |m, _| {
                    let open = m.rows.first().is_some_and(|r| m.expanded.contains(&r.key));
                    eprintln!("smoke-db: click the fold arrow ({step}) -> expanded {open}, tree rows {}", m.rows.len());
                });
            }
            if std::env::var("LITEBRISK_IDE_SMOKE_DB_MORE").is_ok() {
                db_smoke_more(this, m, bg, cx).await;
            }
        })
        .detach();
    }
}

/// `LITEBRISK_IDE_SMOKE_DB_MORE=1` (on `examples/demo_project`'s shop.db): the keys and indexes of
/// `orders`, its data tab's pages, sort and WHERE filter, and an error's position in the console.
/// `=tree` and `=grid` stop there, for screenshots.
#[cfg(feature = "smoke")]
async fn db_smoke_more(this: WeakEntity<Workspace>, m: Entity<DbModel>, bg: gpui::BackgroundExecutor, cx: &mut gpui::AsyncWindowContext) {
    let stop = std::env::var("LITEBRISK_IDE_SMOKE_DB_MORE").unwrap_or_default();
    let wait = |ms: u64| bg.timer(std::time::Duration::from_millis(ms));
    let check = |ok: bool, what: &str, got: String| {
        if ok {
            eprintln!("smoke-db: ok {what}");
        } else {
            eprintln!("smoke-db: FAIL {what}: {got}");
        }
    };
    // Keys and indexes, loaded when the table is expanded; every folder opened.
    let _ = m.update(cx, |m, cx| {
        let ix =
            m.rows.iter().position(|r| matches!(r.kind, RowKind::Table(di, si, ti) if m.live(di).is_some_and(|l| l.schemas[si].tables[ti].name == "orders")));
        if let Some(ix) = ix {
            m.selected = ix;
            m.toggle(ix, cx);
        }
    });
    wait(800).await;
    let _ = m.update(cx, |m, cx| {
        while let Some(ix) = m.rows.iter().position(|r| matches!(r.kind, RowKind::Detail(..)) && r.expandable && !m.expanded.contains(&r.key)) {
            m.toggle(ix, cx);
        }
    });
    let tree = m
        .read_with(cx, |m, _| {
            m.rows
                .iter()
                .enumerate()
                .map(|(i, r)| m.row_line(i, r))
                .map(|l| format!("{}{} {}", "  ".repeat(l.row.depth), l.label, l.detail))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let t = tree.join("\n");
    eprintln!("smoke-db: tree\n{t}");
    check(
        t.contains("orders_pk (id) primary")
            && t.contains("orders_customers_fk (customer_id) → customers(id)")
            && t.contains("orders_status (status, total)")
            && t.contains("orders_paid after update of status"),
        "keys, foreign keys and indexes of orders",
        t.clone(),
    );
    if stop == "tree" {
        return;
    }
    // The data tab: 1200 rows in pages of 500.
    let _ = m.update(cx, |m, cx| {
        if let Some(ix) =
            m.rows.iter().position(|r| matches!(r.kind, RowKind::Table(di, si, ti) if m.live(di).is_some_and(|l| l.schemas[si].tables[ti].name == "orders")))
        {
            m.selected = ix;
            m.open_selected(cx);
        }
    });
    let grid = m.read_with(cx, |m, cx| m.tables.iter().filter_map(|g| g.upgrade()).find(|g| g.read(cx).title == "orders")).ok().flatten();
    let Some(g) = grid else { return eprintln!("smoke-db: FAIL no data tab for orders") };
    let settle = async |g: &Entity<GridView>, cx: &mut gpui::AsyncWindowContext| {
        for _ in 0..60 {
            wait(150).await;
            if g.read_with(cx, |g, _| !g.is_running()).unwrap_or(true) {
                break;
            }
        }
        g.read_with(cx, |g, _| match &g.state {
            GridState::Done { out, message } => (out.offset, out.rows.len(), out.truncated, out.rows.first().cloned().unwrap_or_default(), message.clone()),
            GridState::Failed(e) => (0, 0, false, Vec::new(), format!("error: {e}")),
            _ => (0, 0, false, Vec::new(), "no result".into()),
        })
        .unwrap_or_default()
    };
    wait(300).await;
    let p1 = settle(&g, cx).await;
    let _ = g.update(cx, |g, cx| g.next_page(cx));
    let p2 = settle(&g, cx).await;
    let _ = g.update(cx, |g, cx| g.next_page(cx));
    let p3 = settle(&g, cx).await;
    check(
        (p1.0, p1.1, p1.2, p2.0, p2.1, p3.0, p3.1, p3.2) == (0, 500, true, 500, 500, 1000, 200, false),
        "pages 1-500, 501-1000, 1001-1200",
        format!("{p1:?} {p2:?} {p3:?}"),
    );
    // Sort by total, descending (two clicks on its header).
    let total = g.read_with(cx, |g, _| match &g.state {
        GridState::Done { out, .. } => out.columns.iter().position(|c| c == "total"),
        _ => None,
    });
    if let Ok(Some(c)) = total {
        let _ = g.update(cx, |g, cx| g.sort_by(c, cx));
        settle(&g, cx).await;
        let _ = g.update(cx, |g, cx| g.sort_by(c, cx));
    }
    let sorted = settle(&g, cx).await;
    let sql = g.read_with(cx, |g, _| g.source.clone().map(|s| s.1).unwrap_or_default()).unwrap_or_default();
    check(
        sql.ends_with(r#"ORDER BY "total" DESC"#) && sorted.0 == 0 && sorted.3.get(2).cloned().flatten().as_deref() == Some("249.77"),
        "sort by total descending",
        format!("{sql} {sorted:?}"),
    );
    // The WHERE filter, applied once typing pauses.
    if let Ok(Some(f)) = g.read_with(cx, |g, _| g.filter_field()) {
        let _ = f.update(cx, |e, cx| e.set_initial_text("status = 'paid' and total < 10", cx));
    }
    wait(1200).await;
    let filtered = settle(&g, cx).await;
    let sql = g.read_with(cx, |g, _| g.source.clone().map(|s| s.1).unwrap_or_default()).unwrap_or_default();
    check(
        sql == r#"SELECT * FROM "orders" WHERE status = 'paid' and total < 10 ORDER BY "total" DESC"#
            && filtered.1 > 0
            && filtered.1 < 100
            && filtered.3.get(3).cloned().flatten().as_deref() == Some("paid"),
        "WHERE filter",
        format!("{sql} {filtered:?}"),
    );
    if stop == "grid" {
        return;
    }
    // Edits: a cell, a new row, a deleted row; the SQL preview, then the submit.
    use keymap::Action as A;
    let col = |name: &str| g.read_with(cx, |g, _| g.output().and_then(|o| o.columns.iter().position(|c| c == name))).ok().flatten().unwrap_or(0);
    let (c_status, c_total, c_cust) = (col("status"), col("total"), col("customer_id"));
    let ids = |g: &Entity<GridView>, cx: &mut gpui::AsyncWindowContext| {
        g.read_with(cx, |g, _| g.output().map(|o| o.rows.iter().map(|r| r[0].clone().unwrap_or_default()).collect::<Vec<_>>()).unwrap_or_default())
            .unwrap_or_default()
    };
    let before = ids(&g, cx);
    let edit = |r: usize, c: usize, v: &'static str, cx: &mut gpui::AsyncWindowContext| {
        let g = g.clone();
        let _ = this.update_in(cx, |_, window, cx| {
            g.update(cx, |g, cx| {
                g.start_edit(r, c, window, cx);
                if let Some(f) = g.edit_field() {
                    f.update(cx, |e, cx| {
                        e.buffer.set_text(v);
                        cx.notify();
                    });
                }
                g.commit_edit(window, cx);
            })
        });
    };
    let act = |a: A, cx: &mut gpui::AsyncWindowContext| {
        let g = g.clone();
        let _ = this.update_in(cx, |_, window, cx| g.update(cx, |g, cx| g.action(a, window, cx)));
    };
    edit(0, c_status, "shipped", cx);
    act(A::GridAddRow, cx);
    let new_row = g.read_with(cx, |g, _| g.output().map_or(0, |o| o.rows.len())).unwrap_or(0);
    for (c, v) in [(0, "5000"), (c_cust, "1"), (c_total, "1.5"), (c_status, "paid")] {
        edit(new_row, c, v, cx);
    }
    let _ = this.update_in(cx, |_, window, cx| {
        g.update(cx, |g, cx| {
            g.start_edit(1, 0, window, cx);
            g.action(A::GridRevert, window, cx);
        })
    });
    act(A::GridSubmit, cx);
    let preview = g.read_with(cx, |g, _| g.preview_sql().unwrap_or_default()).unwrap_or_default();
    eprintln!("smoke-db: preview {preview:?}");
    check(preview.is_empty(), "Revert drops the changes", format!("{preview:?}"));
    edit(0, c_status, "shipped", cx);
    act(A::GridAddRow, cx);
    for (c, v) in [(0, "5000"), (c_cust, "1"), (c_total, "1.5"), (c_status, "paid")] {
        edit(new_row, c, v, cx);
    }
    let _ = this.update_in(cx, |_, window, cx| {
        g.update(cx, |g, cx| {
            g.select_cell(1, 0, cx);
            g.action(A::GridDeleteRows, window, cx);
        })
    });
    act(A::GridSubmit, cx);
    let preview = g.read_with(cx, |g, _| g.preview_sql().unwrap_or_default()).unwrap_or_default();
    eprintln!("smoke-db: preview {preview:#?}");
    check(
        preview.len() == 3
            && preview[0] == format!(r#"UPDATE "orders" SET "status" = 'shipped' WHERE "id" = '{}'"#, before[0])
            && preview[1] == format!(r#"DELETE FROM "orders" WHERE "id" = '{}'"#, before[1])
            && preview[2] == r#"INSERT INTO "orders" ("id", "customer_id", "total", "status") VALUES ('5000', '1', '1.5', 'paid')"#,
        "the SQL preview of an update, a delete and an insert",
        format!("{preview:?}"),
    );
    if stop == "preview" {
        return;
    }
    act(A::GridSubmit, cx);
    wait(400).await;
    settle(&g, cx).await;
    let after = ids(&g, cx);
    check(
        after.contains(&"5000".to_string()) && !after.contains(&before[0]) && !after.contains(&before[1]) && after.len() == before.len() - 1,
        "submitted: the edited row left the filter, the deleted one is gone, the new one is there",
        format!("{before:?} -> {after:?}"),
    );
    // A change the server refuses: nothing is applied and the edits stay.
    let _ = this.update_in(cx, |_, window, cx| {
        g.update(cx, |g, cx| {
            g.select_cell(0, c_total, cx);
            g.action(A::GridSetNull, window, cx);
        })
    });
    edit(1, c_status, "new", cx);
    act(A::GridSubmit, cx);
    act(A::GridSubmit, cx);
    wait(600).await;
    let (note, pending) = g.read_with(cx, |g, _| (g.note_text().unwrap_or_default().to_string(), g.has_changes())).unwrap_or_default();
    check(note.starts_with("Nothing was changed") && note.contains("NOT NULL") && pending, "a failed submit rolls back and keeps the edits", note);
    act(A::GridRevert, cx);
    let _ = this.update_in(cx, |_, window, cx| g.update(cx, |g, cx| g.action(A::GridRevert, window, cx)));
    // Jump to DDL from the tree.
    let _ = m.update(cx, |m, cx| {
        if let Some(ix) =
            m.rows.iter().position(|r| matches!(r.kind, RowKind::Table(di, si, ti) if m.live(di).is_some_and(|l| l.schemas[si].tables[ti].name == "orders")))
        {
            m.selected = ix;
            m.jump_to_ddl(cx);
        }
    });
    wait(1000).await;
    let ddl = this.update(cx, |t, cx| t.active_editor().map(|e| (e.read(cx).path.clone(), e.read(cx).buffer.text().to_string()))).ok().flatten();
    let ok = ddl.as_ref().is_some_and(|(p, t)| {
        p.as_ref().is_some_and(|p| p.ends_with("main.orders.sql"))
            && t.contains("CREATE TABLE orders")
            && t.contains("CREATE INDEX orders_status")
            && t.contains("CREATE TRIGGER orders_paid")
    });
    check(ok, "Jump to DDL", format!("{ddl:?}"));
    // An error in the second statement of the console: its line and column, and the caret.
    let _ = this.update_in(cx, |t, window, cx| {
        t.open_console(0, window, cx);
        if let Some(ed) = t.active_editor().cloned() {
            ed.update(cx, |e, cx| {
                e.buffer.set_text("select 1;\n\nselect id,\n  total from from orders;");
                let end = e.buffer.rope().len_chars();
                e.buffer.set_caret(end - 3, false);
                cx.notify();
            });
        }
        t.execute_console(window, cx);
    });
    wait(1000).await;
    let (err, caret) = this
        .update(cx, |t, cx| {
            let e = t.db.results(cx).map(|g| match &g.read(cx).state {
                GridState::Failed(e) => e.clone(),
                _ => String::new(),
            });
            let c = t.active_editor().map(|ed| {
                let b = &ed.read(cx).buffer;
                b.pos_to_line_col(b.primary().head)
            });
            (e.unwrap_or_default(), c)
        })
        .unwrap_or_default();
    check(err.contains("(line 4, column 14)") && caret == Some((3, 14)), "the error's line and column, the caret on it", format!("{err:?} {caret:?}"));
    eprintln!("smoke-db: more done");
}

/// The color of a key, index or trigger in the tree, by its icon.
fn detail_color(icon: &str) -> gpui::Hsla {
    let h = Theme::hues();
    match icon {
        "⚷" => h.orange,
        "↗" => h.blue,
        "ϟ" => h.pink,
        _ => h.gray,
    }
}

/// The keys / foreign keys / indexes folders of a table and, when open, their items.
fn detail_rows(rows: &mut Vec<Row>, expanded: &HashSet<String>, di: usize, tk: &str, d: &TableDetails) {
    let cols = |c: &[String]| format!("({})", c.join(", "));
    let keys: Vec<(&'static str, String, String)> = d
        .keys
        .iter()
        .filter(|k| k.kind != KeyKind::Foreign)
        .map(|k| {
            let (icon, what) = if k.kind == KeyKind::Primary { ("⚷", tr("primary")) } else { ("◆", tr("unique")) };
            (icon, k.name.clone(), format!("{} {what}", cols(&k.columns)))
        })
        .collect();
    let fks: Vec<(&'static str, String, String)> = d
        .keys
        .iter()
        .filter(|k| k.kind == KeyKind::Foreign)
        .map(|k| {
            let to = k.references.as_ref().map(|(t, c)| if c.is_empty() { t.clone() } else { format!("{t}{}", cols(c)) }).unwrap_or_default();
            ("↗", k.name.clone(), format!("{} → {to}", cols(&k.columns)))
        })
        .collect();
    let idx: Vec<(&'static str, String, String)> = d
        .indexes
        .iter()
        .map(|i| ("≡", i.name.clone(), format!("{}{}", cols(&i.columns), if i.unique { format!(" {}", tr("unique")) } else { String::new() })))
        .collect();
    let trg: Vec<(&'static str, String, String)> = d.triggers.iter().map(|t| ("ϟ", t.name.clone(), t.when.to_lowercase())).collect();
    for (name, items) in [(mark("keys"), keys), (mark("foreign keys"), fks), (mark("indexes"), idx), (mark("triggers"), trg)] {
        if items.is_empty() {
            continue;
        }
        let gk = format!("{tk}/g:{name}");
        let n = items.len();
        rows.push(Row { depth: 3, kind: RowKind::Detail(di, "▣", tr(name).into(), n.to_string()), key: gk.clone(), expandable: true });
        if expanded.contains(&gk) {
            for (icon, label, detail) in items {
                rows.push(Row { depth: 4, kind: RowKind::Detail(di, icon, label, detail), key: String::new(), expandable: false });
            }
        }
    }
}

/// A file name out of a table name.
fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect()
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").chars().take(200).collect()
}

fn console_path(ds: &DataSource) -> PathBuf {
    let name: String = ds.display_name().chars().map(|c| if c.is_alphanumeric() || "-_.@ ".contains(c) { c } else { '_' }).collect();
    db::config_dir().join("consoles").join(db::safe_id(&ds.id)).join(format!("{}.sql", name.trim()))
}

pub fn driver_badge(d: Driver) -> (&'static str, gpui::Hsla) {
    let h = Theme::hues();
    let color = match d {
        Driver::Postgres | Driver::DuckDb => h.blue,
        Driver::Mysql | Driver::Clickhouse => h.orange,
        Driver::Sqlite | Driver::MongoDb => h.green,
        Driver::SqlServer | Driver::Redis => h.pink,
        Driver::Odbc(_) => h.purple,
    };
    (d.spec().badge, color)
}

thread_local! {
    /// Where the first tree row's fold arrow was painted: the smoke clicks it.
    static FOLD_BOUNDS: std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>> = const { std::cell::Cell::new(None) };
}

/// A canvas filling its parent that records the parent's bounds in `FOLD_BOUNDS`.
fn track_fold() -> impl IntoElement {
    gpui::canvas(|b, _, _| FOLD_BOUNDS.with(|c| c.set(Some(b))), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}
