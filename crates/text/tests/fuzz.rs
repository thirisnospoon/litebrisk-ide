//! Random editing sessions on the buffer: typing, deleting, line operations, pastes and
//! multi-caret edits in any order, checked after every step. At the end, undoing everything
//! must give back the original text and redoing everything the final one.
//!
//! `LITEBRISK_IDE_FUZZ_SEEDS` sets the number of sessions (default 300) and
//! `LITEBRISK_IDE_FUZZ_SEED` runs one session, for reproducing a failure.

use text::{Buffer, Movement, Selection};

/// xorshift64*: small and the same on every platform.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

const SNIPPETS: &[&str] = &[
    "x",
    " ",
    "def f(a, b):\n    return a + b\n",
    "if x:\n    pass\nelse:\n    y = 1\n",
    "    ",
    "\n",
    "\n\n",
    "\t",
    "# comment",
    "\"string\"",
    "é",
    "日本",
    "👍",
    "(",
    ")",
    "[]",
    "'",
    "\"\"\"",
    "class A:\n    def m(self):\n        pass\n",
    "",
];

const STARTS: &[&str] = &[
    "",
    "a",
    "\n",
    "def main():\n    x = 1\n    if x:\n        print(x)\n    return x\n",
    "line one\nline two\n\nline four",
    "naïve café 日本語 👍\n\ttab\n",
    "    indented\n        more\n    back\n",
];

const CHARS: &[char] = &['a', 'Z', '0', ' ', '(', ')', '[', ']', '{', '}', '"', '\'', ':', '.', ',', '#', '\t', 'é', '日', '👍', '_', '=', '\n'];

fn check(b: &Buffer, step: usize, op: &str, seed: u64) {
    let len = b.len_chars();
    assert!(!b.selections.is_empty(), "seed {seed} step {step} ({op}): no selections");
    for s in &b.selections {
        assert!(s.anchor <= len && s.head <= len, "seed {seed} step {step} ({op}): selection {s:?} past the end ({len})");
    }
    // The primary selection is the last one, so Alt+J may leave them out of text order; they
    // must still not overlap.
    let mut sorted: Vec<_> = b.selections.iter().map(|s| s.range()).collect();
    sorted.sort_by_key(|r| (r.start, r.end));
    for w in sorted.windows(2) {
        assert!(w[0].end <= w[1].start && w[0] != w[1], "seed {seed} step {step} ({op}): overlapping selections: {:?}", b.selections);
    }
    assert_eq!(b.rope().len_chars(), b.text().chars().count());
    let lines = b.len_lines();
    assert!(lines >= 1);
    let last = lines - 1;
    assert!(b.line_start(last) <= b.line_end(last) && b.line_end(last) <= len, "seed {seed} step {step} ({op}): bad last line");
}

fn session(seed: u64, steps: usize) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let start = *rng.pick(STARTS);
    let mut b = Buffer::new(start);
    b.python = rng.below(2) == 0;
    let original = b.text();
    let v0 = b.version();
    let len0 = b.len_chars();
    for step in 0..steps {
        let len = b.len_chars();
        let op = rng.below(32);
        let name = match op {
            0..=5 => {
                let c = *rng.pick(CHARS);
                b.type_char(c);
                "type_char"
            }
            6 => {
                b.newline();
                "newline"
            }
            7 | 8 => {
                b.backspace();
                "backspace"
            }
            9 => {
                b.delete_forward();
                "delete_forward"
            }
            10 => {
                b.delete_word(rng.below(2) == 0);
                "delete_word"
            }
            11 => {
                b.duplicate();
                "duplicate"
            }
            12 => {
                b.delete_lines();
                "delete_lines"
            }
            13 => {
                b.move_lines(rng.below(2) == 0);
                "move_lines"
            }
            14 => {
                b.toggle_line_comment();
                "toggle_line_comment"
            }
            15 => {
                b.indent();
                "indent"
            }
            16 => {
                b.unindent();
                "unindent"
            }
            17 => {
                b.join_lines();
                "join_lines"
            }
            18 => {
                b.toggle_case();
                "toggle_case"
            }
            19 => {
                let s = *rng.pick(SNIPPETS);
                if b.python {
                    b.paste_python(s);
                } else {
                    b.paste(s);
                }
                "paste"
            }
            20 => {
                b.cut();
                "cut"
            }
            21 => {
                let p = rng.below(len + 1);
                b.set_caret(p, rng.below(3) == 0);
                "set_caret"
            }
            22 => {
                let p = rng.below(len + 1);
                b.add_caret(p);
                "add_caret"
            }
            23 => {
                let (a, h) = (rng.below(len + 1), rng.below(len + 1));
                b.set_selections(vec![Selection { anchor: a, head: h, goal_col: None }]);
                "select"
            }
            24 => {
                let m = *rng.pick(&[
                    Movement::Left,
                    Movement::Right,
                    Movement::Up,
                    Movement::Down,
                    Movement::WordLeft,
                    Movement::WordRight,
                    Movement::LineStart,
                    Movement::LineEnd,
                    Movement::DocStart,
                    Movement::DocEnd,
                    Movement::PageUp(5),
                    Movement::PageDown(5),
                ]);
                b.move_carets(m, rng.below(3) == 0);
                "move_carets"
            }
            25 => {
                b.add_next_occurrence();
                "add_next_occurrence"
            }
            26 => {
                b.select_all_occurrences();
                "select_all_occurrences"
            }
            27 => {
                let n = b.selections.len();
                let texts: Vec<String> = (0..n).map(|_| rng.pick(SNIPPETS).to_string()).collect();
                b.insert_each(&texts);
                "insert_each"
            }
            28 => {
                // Edits that do not overlap, in any order.
                let mut cuts: Vec<usize> = (0..rng.below(4) * 2).map(|_| rng.below(len + 1)).collect();
                cuts.sort();
                cuts.dedup();
                let edits: Vec<_> = cuts.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0]..c[1], rng.pick(SNIPPETS).to_string())).collect();
                b.replace_ranges(edits);
                "replace_ranges"
            }
            29 => {
                b.undo();
                "undo"
            }
            30 => {
                b.redo();
                "redo"
            }
            _ => {
                b.break_undo_group();
                b.start_new_line(rng.below(2) == 0);
                "start_new_line"
            }
        };
        check(&b, step, name, seed);
        // Every change since the start is known (fewer than 4096 here): their sizes add up.
        let changes = b.changes_since(v0).expect("changes are kept");
        let expected = changes.iter().fold(len0 as i64, |n, &(_, removed, inserted)| n - removed as i64 + inserted as i64);
        assert_eq!(expected, b.len_chars() as i64, "seed {seed} step {step} ({name}): change log does not add up");
    }
    // Steps undone at the end of the session can still be redone: start from the top.
    while b.redo() {}
    let last = b.text();
    while b.undo() {}
    assert_eq!(b.text(), original, "seed {seed}: undoing everything does not restore the text");
    while b.redo() {}
    assert_eq!(b.text(), last, "seed {seed}: redoing everything does not give the final text");
}

#[test]
fn random_editing_sessions() {
    if let Some(seed) = std::env::var("LITEBRISK_IDE_FUZZ_SEED").ok().and_then(|s| s.parse().ok()) {
        session(seed, 400);
        return;
    }
    let seeds: u64 = std::env::var("LITEBRISK_IDE_FUZZ_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(300);
    for seed in 0..seeds {
        session(seed, 400);
    }
}
