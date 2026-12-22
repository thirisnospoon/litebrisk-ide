//! `LITEBRISK_IDE_SMOKE_FILEVIEW=1` on an empty folder: CSV files as text and as a table (also
//! one of a million rows), Mermaid diagrams in the Markdown preview, and Copy Code as Picture.
//! Exits with code 1 on a failed check. `=hold`, `=table`, `=mermaid` and `=picture` stop at the
//! CSV text, its table, the diagrams and the picture's dialog, for screenshots.

use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use std::path::Path;
use std::time::{Duration, Instant};

const TOKEN: &str = "ghp_aB3dE5fG7hI9jK1lM3nO5pQ7rS9tU1vW3xY5";
const LONG_ROWS: usize = 150_000;
const BIG_ROWS: usize = 1_000_000;

fn prices() -> String {
    let mut s = String::from("id,product,category,price,stock,updated,note,api key\n");
    let products = ["Desk lamp", "Oak table", "Office chair", "Bookshelf", "Floor mat", "Wall clock", "Coat rack", "Side table"];
    let groups = ["Lighting", "Tables", "Seating", "Storage", "Decor"];
    for i in 0..60usize {
        let note = match i {
            2 => "\"adjustable, black\"".to_string(),
            5 => "\"first line\nsecond line\"".to_string(),
            _ if i % 7 == 0 => "\"says \"\"new\"\"\"".to_string(),
            _ => String::new(),
        };
        let key = if i == 1 { TOKEN } else { "" };
        let price = (i * 7919 % 50000) as f32 / 100.;
        s += &format!("{},{},{},{price:.2},{},2026-{:02}-{:02},{note},{key}\n", i + 1, products[i % 8], groups[i * 3 % 5], i * 31 % 240, i % 12 + 1, i % 28 + 1);
    }
    s + "61,Short row\n"
}

const DIAGRAMS: &str = r#"# Order service

How an order goes through the service.

```mermaid
flowchart LR
    A([Customer]) -->|places| B[Order API]
    B --> C{In stock?}
    C -->|yes| D[[Reserve items]]
    C -->|no| E[/Notify customer/]
    subgraph billing [Billing]
        D --> F[Charge card]
        F -->|declined| G((Retry))
        G -.-> F
    end
    F ==> H[(Orders)]
    E --> A
```

```mermaid
sequenceDiagram
    autonumber
    actor U as User
    participant W as Web app
    participant P as Payments
    U->>+W: Pay for the order
    W->>+P: Charge 42.00 EUR
    alt card accepted
        P-->>W: Receipt
    else declined
        P--xW: Reason
    end
    deactivate P
    W-->>-U: Result page
    Note over U,W: The receipt goes by email
```

```mermaid
stateDiagram-v2
    [*] --> Draft
    Draft --> Paid : pay
    Paid --> Shipped : ship
    Shipped --> [*]
    Draft --> Cancelled : cancel
    Cancelled --> [*]
```

```mermaid
pie title Orders by country
    "Germany" : 42
    "France" : 27
    "Spain" : 18
    "Other" : 13
```

```mermaid
gantt
    title Not drawn yet
```
"#;

const CODE: &str = r#"from dataclasses import dataclass

API_TOKEN = "ghp_aB3dE5fG7hI9jK1lM3nO5pQ7rS9tU1vW3xY5"


@dataclass
class Order:
    """One order of a customer."""

    number: int
    total: float = 0.0

    def add(self, price: float, count: int = 1) -> None:
        # Prices are per piece.
        self.total += price * count
        print(f"order {self.number}: {self.total:.2f}")
"#;

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..600 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(50)).await;
    }
    false
}

/// Whether the active file's table shows what it should.
fn table_ready(t: &Workspace, cx: &gpui::App) -> bool {
    t.active_table(cx).is_some_and(|v| v.read(cx).is_ready() && v.read(cx).grid().read(cx).file().is_some())
}

/// The first column's numbers of the first shown rows.
fn first_rows(t: &Workspace, n: usize, cx: &gpui::App) -> Vec<String> {
    let Some(v) = t.active_table(cx) else { return Vec::new() };
    let g = v.read(cx).grid().read(cx);
    let Some(f) = g.file() else { return Vec::new() };
    (0..n.min(f.len())).filter_map(|r| f.shown(r, 0)).collect()
}

fn write_rows(path: &Path, rows: usize) -> std::io::Result<u64> {
    use std::io::Write;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    writeln!(f, "id;name;amount;city;comment")?;
    for i in 0..rows {
        writeln!(f, "{};customer number {i};{};Port {};\"a longer comment; with a delimiter, for row {i}, to make it wide\"", i + 1, i * 7919 % 100_003, i % 97)?;
    }
    f.flush()?;
    Ok(std::fs::metadata(path)?.len())
}

impl Workspace {
    pub(in crate::workspace) fn file_view_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        for (name, text) in [("prices.csv", prices()), ("orders.md", DIAGRAMS.to_string()), ("order.py", CODE.to_string())] {
            // One that is there already stays: `=mermaid` shows other diagrams too.
            if !root.join(name).exists() {
                let _ = std::fs::write(root.join(name), text);
            }
        }
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_FILEVIEW").unwrap_or_default();
        self.open_file(&root.join("prices.csv"), window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-fileview: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let open = |cx: &mut AsyncWindowContext, name: &str| {
                let path = root.join(name);
                let _ = this.update_in(cx, |t, window, cx| t.open_file(&path, window, cx));
            };
            let press = |cx: &mut AsyncWindowContext, keys: &str| {
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press(keys, window, cx));
            };
            let run = |cx: &mut AsyncWindowContext, a: Action| {
                let _ = this.update_in(cx, |t, window, cx| t.dispatch(a, window, cx));
            };
            // A key as the window gets it, for fields that handle their own.
            let key = |cx: &mut AsyncWindowContext, k: &str| {
                let k = gpui::Keystroke::parse(k).expect("keystroke");
                let _ = cx.update(|window, cx| window.dispatch_keystroke(k, cx));
            };
            pause(800).await;

            // The text: the column at the caret has a name.
            let _ = this.update(cx, |t, cx| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.go_to_byte("id,product,category,price,stock,updated,note,api key\n1,Desk lamp,Ligh".len(), cx));
                }
            });
            pause(200).await;
            let label = this.update(cx, |t, cx| t.active_editor().and_then(|e| e.read(cx).caret_column())).ok().flatten();
            check(label.as_deref() == Some("Column 3: category"), "the status bar names the column");
            if mode == "hold" {
                return;
            }

            // The table.
            if mode != "mermaid" && mode != "picture" {
                run(cx, Action::ToggleCsvTable);
                check(wait(&this, cx, table_ready).await, "the table is read");
                if mode == "table" {
                    return;
                }
                let _ = this.update_in(cx, |t, window, cx| {
                    let rows = t.active_table(cx).and_then(|v| v.read(cx).grid().read(cx).file().map(|f| (f.len(), f.names.len(), f.header)));
                    check(rows == Some((61, 8, true)), "61 rows, 8 columns and a header");
                    let Some(v) = t.active_table(cx) else { return };
                    let g = v.read(cx).grid().clone();
                    let shown = |r, c| g.read(cx).file().and_then(|f| f.shown(r, c));
                    check(shown(1, 7).is_some_and(|s| !s.contains("ghp_") && s.contains('•')), "a hidden secret is masked");
                    check(shown(60, 5).is_none() && shown(60, 1).as_deref() == Some("Short row"), "a short row has empty cells");
                    check(t.focused_grid(window, cx).is_some(), "the table has the keys");
                    g.update(cx, |_, cx| cx.emit(crate::grid_view::GridEvent::SortFile(3)));
                });
                let by_price = |t: &Workspace, cx: &gpui::App| {
                    t.active_table(cx).is_some_and(|v| v.read(cx).grid().read(cx).file().is_some_and(|f| f.sort.is_some_and(|s| s.column == 3)))
                };
                let sorted = wait(&this, cx, by_price).await;
                let _ = this.update(cx, |t, cx| {
                    let prices: Vec<f64> = t
                        .active_table(cx)
                        .and_then(|v| v.read(cx).grid().read(cx).file().map(|f| (0..60).filter_map(|r| f.shown(r, 3)?.parse().ok()).collect()))
                        .unwrap_or_default();
                    check(sorted && prices.len() == 60 && prices.is_sorted(), "sorted by price as numbers, the empty one last");
                });
                run(cx, Action::Find);
                let _ = this.update_in(cx, |t, window, cx| t.smoke_type("LAMP", window, cx));
                let filtered = |t: &Workspace, cx: &gpui::App| t.active_table(cx).is_some_and(|v| v.read(cx).grid().read(cx).file().is_some_and(|f| f.len() == 8));
                check(wait(&this, cx, filtered).await, "the filter leaves 8 rows");
                key(cx, "enter");
                pause(300).await;
                // Enter in the filter goes to the table, Enter there to the text.
                let place = this.update(cx, |t, cx| t.active_table(cx).and_then(|v| v.read(cx).grid().read(cx).file().and_then(|f| f.shown(0, 0)))).ok().flatten();
                key(cx, "enter");
                pause(300).await;
                let line = this
                    .update(cx, |t, cx| {
                        let text = t.active_table(cx).is_none();
                        t.active_editor().map(|e| e.read(cx)).filter(|_| text).map(|e| e.buffer.line(e.caret_line_col().0).to_string())
                    })
                    .ok()
                    .flatten();
                check(place.is_some_and(|p| line.is_some_and(|l| l.starts_with(&format!("{p},Desk lamp")))), "Enter goes to the cell in the text");

                // The end of a file the editor still takes: its columns are known after a scan in
                // the background.
                let (long, big) = (root.join("long.csv"), root.join("big.csv"));
                let files = [(long.clone(), LONG_ROWS), (big.clone(), BIG_ROWS)];
                let sizes = bg.spawn(async move { files.map(|(p, rows)| write_rows(&p, rows).unwrap_or(0)) }).await;
                open(cx, "long.csv");
                let _ = this.update(cx, |t, cx| {
                    if let Some(e) = t.active_editor().cloned() {
                        e.update(cx, |e, cx| e.go_to_byte(sizes[0] as usize - 4, cx));
                    }
                });
                let named = |t: &Workspace, cx: &gpui::App| t.active_editor().and_then(|e| e.read(cx).caret_column()).as_deref() == Some("Column 5: comment");
                check(wait(&this, cx, named).await, "the column is named at the end of a long file");
                run(cx, Action::CloseTab);

                // A million rows, too large for the editor: the table opens by itself. `worst` is
                // the longest time the UI thread did not answer meanwhile.
                let (mut worst, start) = (Duration::ZERO, Instant::now());
                open(cx, "big.csv");
                let rows = |t: &Workspace, cx: &gpui::App| t.active_table(cx).and_then(|v| v.read(cx).grid().read(cx).file().map(|f| f.len()));
                let mut read = false;
                while !read && start.elapsed() < Duration::from_secs(30) {
                    let t = Instant::now();
                    pause(5).await;
                    read = this.update(cx, |t, cx| table_ready(t, cx) && rows(t, cx) == Some(BIG_ROWS)).unwrap_or(false);
                    worst = worst.max(t.elapsed());
                }
                let loaded = start.elapsed();
                let _ = this.update(cx, |t, cx| {
                    if let Some(v) = t.active_table(cx) {
                        v.read(cx).grid().clone().update(cx, |_, cx| cx.emit(crate::grid_view::GridEvent::SortFile(2)));
                    }
                });
                let start = Instant::now();
                let mut ids = Vec::new();
                while ids != ["1", "100004"] && start.elapsed() < Duration::from_secs(60) {
                    let t = Instant::now();
                    pause(5).await;
                    ids = this.update(cx, |t, cx| first_rows(t, 2, cx)).unwrap_or_default();
                    worst = worst.max(t.elapsed());
                }
                eprintln!(
                    "smoke-fileview: {BIG_ROWS} rows, {} MB: read in {:.0} ms, sorted in {:.0} ms, the UI thread waited {:.0} ms at most, working set {} MB",
                    sizes[1] / 1_000_000,
                    loaded.as_secs_f32() * 1000.,
                    start.elapsed().as_secs_f32() * 1000.,
                    worst.as_secs_f32() * 1000.,
                    platform::process::memory().map_or(0, |m| m.0 >> 20)
                );
                check(read && ids == ["1", "100004"], "a million rows are read and sorted");
                // Loose: other builds run on this machine.
                check(worst < Duration::from_millis(400), "the UI answers meanwhile");
                run(cx, Action::CloseTab);
                for f in [long, big] {
                    let _ = std::fs::remove_file(f);
                }
            }

            // Diagrams.
            if mode != "picture" {
                open(cx, "orders.md");
                let counts = |t: &Workspace, cx: &gpui::App| t.active_editor().and_then(|e| t.markdown_view(e)).map(|v| v.read(cx).diagram_counts());
                check(wait(&this, cx, |t, cx| counts(t, cx).is_some_and(|c| c.0 + c.1 > 0)).await, "the preview is laid out");
                let _ = this.update_in(cx, |t, window, cx| {
                    check(counts(t, cx) == Some((4, 1)), "four diagrams are drawn, the unknown kind is source");
                    if let Some(v) = t.active_editor().and_then(|e| t.markdown_view(e)) {
                        v.update(cx, |v, cx| v.set_mode(crate::markdown_view::Mode::Preview, window, cx));
                    }
                });
                pause(400).await;
                if mode == "mermaid" {
                    return;
                }
            }

            // The picture.
            open(cx, "order.py");
            pause(500).await;
            let _ = this.update(cx, |t, cx| {
                let Some(e) = t.active_editor().cloned() else { return };
                let code = e.update(cx, |e, _| e.picture_code());
                let text: Vec<&str> = code.lines.iter().map(|l| l.text.as_str()).collect();
                check(text.len() == 16 && !code.cut, "the whole file without a selection");
                check(text[2].contains('•') && !text.concat().contains("ghp_"), "a hidden secret is masked in the picture");
                check(!code.lines[0].colors.is_empty(), "the code has its colors");
            });
            run(cx, Action::CopyCodeAsPicture);
            check(wait(&this, cx, |t, _| t.picture_png().is_some()).await, "the picture is drawn");
            if mode == "picture" {
                return;
            }
            let size = this.update(cx, |t, _| t.picture_png()).ok().flatten().and_then(|p| image::load_from_memory(&p).ok()).map(|i| (i.width(), i.height()));
            eprintln!("smoke-fileview: the picture is {size:?}");
            // Two pixels for one: 16 lines of 22, the title and the margins.
            check(size.is_some_and(|(w, h)| w > 900 && h > 800 && h < 1200), "at double resolution");
            if platform::clipboard::TAKES_IMAGES {
                let before = this.update(cx, |_, cx| cx.read_from_clipboard()).ok().flatten();
                press(cx, "enter");
                let copied = this.update(cx, |t, cx| {
                    let item = cx.read_from_clipboard();
                    t.picture.is_none() && item.is_some_and(|i| i.entries().iter().any(|e| matches!(e, gpui::ClipboardEntry::Image(_))))
                });
                check(copied.unwrap_or(false), "Enter copies the picture and closes the dialog");
                // The clipboard is the user's.
                if let Some(item) = before {
                    let _ = this.update(cx, |_, cx| cx.write_to_clipboard(item));
                }
            }
            if failed {
                std::process::exit(1);
            }
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
