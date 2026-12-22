use super::*;

/// An editor of `ROWS` rows without folds; the IDE's requests are kept, undo is done.
struct Desk {
    buffer: Buffer,
    top: usize,
    clip: Option<String>,
    fold: Option<(usize, usize)>,
    asked: Vec<Request>,
    told: Vec<Notice>,
}

const ROWS: usize = 10;

impl Host for Desk {
    fn buffer(&self) -> &Buffer {
        &self.buffer
    }
    fn buffer_mut(&mut self) -> &mut Buffer {
        &mut self.buffer
    }
    fn editable(&self) -> bool {
        !self.buffer.read_only
    }
    fn window(&self) -> (usize, usize) {
        (self.top, (self.top + ROWS - 1).min(View::new(&self.buffer).last_line()))
    }
    fn rows(&self) -> usize {
        ROWS
    }
    fn shown_line(&self, line: usize, rows: isize) -> usize {
        let last = View::new(&self.buffer).last_line();
        let mut l = line;
        for _ in 0..rows.unsigned_abs() {
            let (a, z) = self.fold(l);
            if rows > 0 && z < last {
                l = z + 1;
            } else if rows < 0 && a > 0 {
                l = self.fold(a - 1).0;
            }
        }
        l
    }
    fn fold(&self, line: usize) -> (usize, usize) {
        self.fold.filter(|f| (f.0..=f.1).contains(&line)).unwrap_or((line, line))
    }
    fn display_move(&mut self, pos: usize, rows: isize, goal: Option<usize>) -> (usize, usize) {
        let v = View::new(&self.buffer);
        let col = goal.unwrap_or(v.column(pos));
        let l = self.shown_line(v.line_of(pos), rows);
        (v.at_column(l, col).unwrap_or(v.last_on(l)), col)
    }
    fn display_edge(&self, pos: usize, end: bool) -> usize {
        let v = View::new(&self.buffer);
        let l = v.line_of(pos);
        if end { v.last_on(l) } else { v.start(l) }
    }
    fn scroll(&mut self, how: Scroll, pos: usize) {
        let v = View::new(&self.buffer);
        let l = v.line_of(pos);
        self.top = match how {
            Scroll::Top => l,
            Scroll::Middle => l.saturating_sub(ROWS / 2),
            Scroll::Bottom => (l + 1).saturating_sub(ROWS),
            Scroll::Lines(n) => self.top.saturating_add_signed(n).min(v.last_line()),
        };
    }
    fn clipboard(&mut self) -> Option<String> {
        self.clip.clone()
    }
    fn set_clipboard(&mut self, text: String) {
        self.clip = Some(text);
    }
    fn toggle_comment(&mut self, first: usize, last: usize) {
        let (a, z) = (self.buffer.line_start(first), self.buffer.line_end(last));
        self.buffer.set_selections(vec![Selection { anchor: a, head: z, goal_col: None }]);
        self.buffer.toggle_line_comment();
    }
    fn definition(&mut self, pos: usize, _: bool) -> Option<Definition> {
        // `def` at the first column up to the next one.
        let v = View::new(&self.buffer);
        let first = (0..=v.line_of(pos)).rev().find(|&l| v.line(l).starts_with("def "))?;
        let last = (first + 1..=v.last_line()).take_while(|&l| v.is_blank(l) || v.line(l).starts_with(' ')).filter(|&l| !v.is_blank(l)).last()?;
        Some(Definition { whole: v.start(first)..v.whole(last).end, body: v.start(first + 1)..v.whole(last).end })
    }
    fn text_width(&self) -> Option<usize> {
        None
    }
}

struct Bench {
    vim: Vim,
    desk: Desk,
    shared: Shared,
}

impl Bench {
    /// `|` in the text is the caret.
    fn new(marked: &str) -> Self {
        let at = marked.chars().position(|c| c == '|').expect("a caret");
        let mut buffer = Buffer::new(&marked.replacen('|', "", 1));
        buffer.auto_pairs = false;
        buffer.indent_unit = "    ".into();
        buffer.line_comment = Some("#".into());
        buffer.set_caret(at, false);
        let mut desk = Desk { buffer, top: 0, clip: None, fold: None, asked: Vec::new(), told: Vec::new() };
        let vim = Vim::new(&mut desk);
        Self { vim, desk, shared: Shared::default() }
    }

    fn settle(&mut self) {
        loop {
            for e in std::mem::take(&mut self.shared.events) {
                match e {
                    Event::Ask(Request::Undo(n)) => {
                        self.vim.undo(n, false, &mut self.desk);
                    }
                    Event::Ask(Request::Redo(n)) => {
                        self.vim.undo(n, true, &mut self.desk);
                    }
                    Event::Ask(r) => self.desk.asked.push(r),
                    Event::Tell(n) => self.desk.told.push(n),
                }
            }
            if !self.shared.is_playing() {
                return;
            }
            self.vim.play(&mut self.desk, &mut self.shared);
        }
    }

    fn key(&mut self, key: Key) {
        let typing = self.vim.mode() == Mode::Insert && self.vim.prompt().is_none();
        if let (true, Key::Char { typed, .. }) = (typing, key) {
            if !self.vim.text(&typed.to_string(), &mut self.desk, &mut self.shared) {
                self.desk.buffer.type_char(typed);
            }
        } else if !self.vim.key(key, &mut self.desk, &mut self.shared) && typing {
            let b = &mut self.desk.buffer;
            match key {
                Key::Enter => b.newline(),
                Key::Backspace => b.backspace(),
                Key::Delete => b.delete_forward(),
                Key::Tab => b.indent(),
                Key::Left => b.move_carets(text::Movement::Left, false),
                Key::Right => b.move_carets(text::Movement::Right, false),
                Key::Up => b.move_carets(text::Movement::Up, false),
                Key::Down => b.move_carets(text::Movement::Down, false),
                _ => {}
            }
        }
        self.settle();
    }

    fn keys(&mut self, keys: &str) -> &mut Self {
        for k in Key::parse(keys) {
            self.key(k);
        }
        self
    }

    fn shown(&self) -> String {
        let at = self.vim.caret().unwrap_or(self.desk.buffer.primary().head);
        let text = self.desk.buffer.text();
        let mut out: Vec<char> = text.chars().collect();
        out.insert(at, '|');
        out.into_iter().collect()
    }

    fn text(&self) -> String {
        self.desk.buffer.text()
    }
}

fn check(cases: &[(&str, &str, &str)]) {
    let mut failed = Vec::new();
    for (before, keys, after) in cases {
        let mut b = Bench::new(before);
        b.keys(keys);
        if b.shown() != *after {
            failed.push(format!("{before:?} {keys}\n   got {:?}\n  want {after:?}", b.shown()));
        }
    }
    assert!(failed.is_empty(), "{} of {} cases:\n{}", failed.len(), cases.len(), failed.join("\n"));
}

#[test]
fn motions() {
    check(&[
        ("ab|c", "h", "a|bc"),
        ("|abc", "h", "|abc"),
        ("a|bc\nd", "5l", "ab|c\nd"),
        ("|abc\nx\nlong line", "$jj", "abc\nx\nlong lin|e"),
        ("ab|c\nx\nlong", "jj", "abc\nx\nlo|ng"),
        ("a|b\ncd\nef\ngh", "2j", "ab\ncd\ne|f\ngh"),
        ("ab\ncd\ne|f", "9k", "a|b\ncd\nef"),
        ("ab|\n", "j", "a|b\n"),
        ("|foo bar.baz", "w", "foo |bar.baz"),
        ("|foo bar.baz", "3w", "foo bar.|baz"),
        ("|foo bar.baz qux", "2W", "foo bar.baz |qux"),
        ("|foo\n\n  bar", "w", "foo\n|\n  bar"),
        ("|foo\n\n  bar", "2w", "foo\n\n  |bar"),
        ("foo |bar", "w", "foo ba|r"),
        ("|foo bar", "e", "fo|o bar"),
        ("fo|o bar", "e", "foo ba|r"),
        ("|a.b c", "E", "a.|b c"),
        ("foo bar b|az", "b", "foo bar |baz"),
        ("foo bar |baz", "2b", "|foo bar baz"),
        ("foo\n\nb|ar", "2b", "foo\n|\nbar"),
        ("foo.x |y", "B", "|foo.x y"),
        ("foo bar b|az", "ge", "foo ba|r baz"),
        ("foo.a b|az", "gE", "foo.|a baz"),
        ("  foo b|ar", "0", "|  foo bar"),
        ("  foo b|ar", "^", "  |foo bar"),
        ("|foo bar  ", "g_", "foo ba|r  "),
        ("|foo\nbar", "2$", "foo\nba|r"),
        ("|abcdef", "4|", "abc|def"),
        ("a\nb\n  |c", "gg", "|a\nb\n  c"),
        ("|a\nb\n  c\n", "G", "a\nb\n  |c\n"),
        ("|a\nb\nc", "2G", "a\n|b\nc"),
        ("a\nb\n|c", "2gg", "a\n|b\nc"),
        ("|a\nb\nc\nd", "50%", "a\n|b\nc\nd"),
        ("|a\n  b", "+", "a\n  |b"),
        ("|a\n  b", "<CR>", "a\n  |b"),
        ("  a\n|b", "-", "  |a\nb"),
        ("|a(b, [c])", "%", "a(b, [c]|)"),
        ("a(b, [c]|)", "%", "a|(b, [c])"),
        ("a(b, |[c])", "%", "a(b, [c|])"),
        ("f(a, |b)", "[(", "f|(a, b)"),
        ("{a (|b) c}", "]}", "{a (b) c|}"),
        ("|a b a b", "fb", "a |b a b"),
        ("|a b a b", "2fb", "a b a |b"),
        ("|a b a b", "tb", "a| b a b"),
        ("|a b a b", "tb;", "a b a| b"),
        ("|a b a b", "fb;", "a b a |b"),
        ("|a b a b", "fb;,", "a |b a b"),
        ("a b a |b", "Fa", "a b |a b"),
        ("a b a |b", "Ta", "a b a| b"),
        ("|a\nb", "fb", "|a\nb"),
        ("|one\ntwo\n\nthree\n\nfour", "}", "one\ntwo\n|\nthree\n\nfour"),
        ("|one\ntwo\n\nthree\n\nfour", "3}", "one\ntwo\n\nthree\n\nfou|r"),
        ("one\n\nthree\nf|our", "{", "one\n|\nthree\nfour"),
        ("|One. Two!  Three", ")", "One. |Two!  Three"),
        ("|One. Two!  Three", "2)", "One. Two!  |Three"),
        ("One. Two!  Th|ree", "(", "One. Two!  |Three"),
        ("One. Two!  |Three", "(", "One. |Two!  Three"),
        ("|a b", " ", "a| b"),
        ("|ab\ncd", "2 ", "ab\n|cd"),
        ("ab\n|cd", "<BS>", "a|b\ncd"),
    ]);
}

#[test]
fn delete_and_change() {
    check(&[
        ("a|bc", "x", "a|c"),
        ("ab|c", "x", "a|b"),
        ("|abc", "2x", "|c"),
        ("|abc", "9x", "|"),
        ("ab|c", "X", "a|c"),
        ("|foo bar baz", "dw", "|bar baz"),
        ("|foo bar baz", "d2w", "|baz"),
        ("|foo bar baz", "2dw", "|baz"),
        ("|a b c d e f g", "2d3w", "|g"),
        // `:help w`: the last word of a line does not take the line break along.
        ("foo |bar\nbaz", "dw", "foo| \nbaz"),
        ("|foo\nbar baz", "d2w", "|baz"),
        ("foo |bar", "dw", "foo| "),
        ("|foo bar", "de", "| bar"),
        ("foo b|ar", "db", "foo |ar"),
        ("foo ba|r", "dge", "f|o"),
        ("a|bc def", "D", "|a"),
        ("ab|c\ndef\nghi", "2D", "a|b\nghi"),
        ("ab|c", "d0", "|c"),
        ("a\n|b\nc", "dd", "a\n|c"),
        ("a\n|b", "dd", "|a"),
        ("a\n|b\n", "dd", "|a\n"),
        ("|a", "dd", "|"),
        ("|a\nb\nc\nd", "3dd", "|d"),
        ("|a\nb\nc\nd", "d2d", "|c\nd"),
        ("|a\nb\nc\nd", "dj", "|c\nd"),
        ("a\nb\n|c\nd", "dk", "a\n|d"),
        ("a\n|b\nc", "dG", "|a"),
        ("a\nb|b\nc", "dgg", "|c"),
        ("|one\ntwo\n\nthree", "d}", "|\nthree"),
        ("o|ne\ntwo\n\nthree", "d}", "|o\n\nthree"),
        ("a|(b, c) d", "d%", "a| d"),
        ("|foo.bar", "dt.", "|.bar"),
        ("|foo.bar", "df.", "|bar"),
        ("foo.ba|r", "dF.", "foo|r"),
        ("|foo bar", "d/ba<CR>", "|bar"),
        // `:help exclusive-linewise`: an end at column 1 moves to the line before.
        ("a|b\nfoo", "d/foo<CR>", "|a\nfoo"),
        ("|ab cd", "dvw", "|d"),
        ("ab|cd\nefgh", "dVj", "|"),
        ("|abc\ndef\nghi", "dvj", "|def\nghi"),
        ("a|bcd\nefgh", "d<C-v>l", "a|d\nefgh"),
        ("|foo bar", "cwxy<Esc>", "x|y bar"),
        ("|foo  bar baz", "c2wx<Esc>", "|x baz"),
        ("fo|o bar", "cwx<Esc>", "fo|x bar"),
        ("foo|  bar", "cwx<Esc>", "foo|xbar"),
        ("|foo bar", "ceabc<Esc>", "ab|c bar"),
        ("  f|oo\nbar", "ccx<Esc>", "  |x\nbar"),
        ("  f|oo\nbar", "Sx<Esc>", "  |x\nbar"),
        ("  f|oo\nbar\nbaz", "2ccx<Esc>", "  |x\nbaz"),
        ("a|bc", "Cx<Esc>", "a|x"),
        ("a|bc", "sxy<Esc>", "ax|yc"),
        ("a|bcd", "2sx<Esc>", "a|xd"),
        ("a\n|\nb", "sx<Esc>", "a\n|x\nb"),
        ("a\n|\nb", "x", "a\n|\nb"),
        ("|", "dd", "|"),
        ("|", "x", "|"),
        ("|", "ihi<Esc>", "h|i"),
        ("fo|o", "rx", "fo|x"),
        ("|foo", "2rx", "x|xo"),
        ("|foo", "5rx", "|foo"),
        ("a|bc", "r<CR>", "a\n|c"),
        ("f|oo Bar", "~", "fO|o Bar"),
        ("|foo", "9~", "FO|O"),
        ("|foo Bar", "g~w", "|FOO Bar"),
        ("f|oo Bar", "g~~", "F|OO bAR"),
        ("f|oo Bar", "g~g~", "F|OO bAR"),
        ("|foo Bar", "gUiw", "|FOO Bar"),
        ("|FOO Bar", "guu", "|foo bar"),
        ("|straße", "gUU", "|STRASSE"),
    ]);
}

#[test]
fn text_objects() {
    check(&[
        ("foo b|ar baz", "diw", "foo | baz"),
        ("foo b|ar baz", "daw", "foo |baz"),
        ("foo b|ar", "daw", "fo|o"),
        ("  f|oo", "daw", " | "),
        ("foo|  bar baz", "daw", "foo| baz"),
        ("|a b c d", "d2aw", "|c d"),
        ("|a b c d", "d3iw", "| c d"),
        ("x fo|o.bar y", "diW", "x | y"),
        ("x fo|o.bar y", "daW", "x |y"),
        ("f(a, |b)", "di(", "f(|)"),
        ("f(a, |b)", "dib", "f(|)"),
        ("f(a, |b) c", "da(", "f| c"),
        ("f|(a, b)", "di)", "f(|)"),
        ("f(a, (|b))", "d2i(", "f(|)"),
        ("a[x|y]", "di[", "a[|]"),
        ("{ a|b }", "di{", "{|}"),
        ("if {\n  a|b\n  c\n}", "di{", "if {\n|}"),
        ("if {\n  a|b\n  c\n}", "ci{x<Esc>", "if {\n  |x\n}"),
        ("a <x|y> b", "di<", "a <|> b"),
        ("say \"he|llo\" x", "di\"", "say \"|\" x"),
        ("say \"he|llo\" x", "da\"", "say |x"),
        ("|say \"hello\" x", "ci\"a<Esc>", "say \"|a\" x"),
        ("a 'b\\'|c' d", "di'", "a '|' d"),
        ("|a", "di\"", "|a"),
        ("<a><b>x|y</b></a>", "dit", "<a><b>|</b></a>"),
        ("<a><b>x|y</b></a>", "dat", "<a>|</a>"),
        ("<a><b>x|y</b></a>", "d2it", "<a>|</a>"),
        ("<p class=\"a>b\">x|y<br></p>", "dit", "<p class=\"a>b\">|</p>"),
        ("a\n\nb|1\nb2\n\nc", "dip", "a\n\n|\nc"),
        ("a\n\nb|1\nb2\n\nc", "dap", "a\n\n|c"),
        ("a\n\nb|1\nb2", "dap", "|a"),
        ("One. T|wo.  Three.", "dis", "One. |  Three."),
        ("One. T|wo.  Three.", "das", "One. |Three."),
        ("f(a, b|b, c)", "dia", "f(a, |, c)"),
        ("f(a, b|b, c)", "daa", "f(a, |c)"),
        ("f(a, b|b)", "daa", "f(a|)"),
        ("f(|a, g(1, 2))", "daa", "f(|g(1, 2))"),
        ("f(a, g(1, 2)|)", "cia x<Esc>", "f(a,  |x)"),
        ("def a():\n    |x\n    y\n\ndef b():\n    z", "daf", "|def b():\n    z"),
        ("def a():\n    |x\n    y\n\ndef b():\n    z", "dif", "def a():\n|\ndef b():\n    z"),
        ("foo b|ar baz", "viwd", "foo | baz"),
        ("|foo bar baz", "viwiwd", "|bar baz"),
        ("|foo bar baz", "vawawd", "|baz"),
        ("f((a|b))", "vi(i(d", "f(|)"),
        ("a\n\nb|1\nb2\n\nc", "vipd", "a\n\n|\nc"),
        ("|a x b x c", "/x<CR>cgny<Esc>.", "a y b |y c"),
        // Around the end and the start, with and without a line break at the end.
        ("x\nb\n|x x\nc", "/x<CR>n", "|x\nb\nx x\nc"),
        ("|x\nb\nc\nx", "?x<CR>", "x\nb\nc\n|x"),
        ("|x\nb\nc\nx\n", "?x<CR>", "x\nb\nc\n|x\n"),
        ("x\nb\n|c\nx x", "?x<CR>n", "x\nb\nc\nx |x"),
        ("a\n|x\nb", "/x<CR>", "a\n|x\nb"),
        ("a\n|x\nb", "?x<CR>", "a\n|x\nb"),
        ("|a\n\nb", "/^$<CR>", "a\n|\nb"),
    ]);
}

#[test]
fn registers_and_put() {
    check(&[
        ("|foo bar", "yw$p", "foo barfoo| "),
        ("|foo bar", "ywP", "foo| foo bar"),
        ("|a\nb", "yyp", "a\n|a\nb"),
        ("|a\nb", "yyP", "|a\na\nb"),
        ("a\n|b", "yyp", "a\nb\n|b"),
        ("|a\nb", "yy2p", "a\n|a\na\nb"),
        ("|a\nb\nc", "yyjgp", "a\nb\na\n|c"),
        ("|a\nb\nc", "yyjgP", "a\na\n|b\nc"),
        ("|ab", "xp", "b|a"),
        ("|ab", "x3p", "baa|a"),
        ("|ab", "xgp", "b|a"),
        ("|a\nb\nc", "ddp", "b\n|a\nc"),
        ("|foo bar", "\"ayww\"aP", "foo foo| bar"),
        ("|a\nb\nc", "\"ayyj\"AyyG\"ap", "a\nb\nc\n|a\nb"),
        ("|foo bar", "ywdw\"0P", "foo| bar"),
        ("|foo bar", "\"_dwP", "|bar"),
        ("|a\nb\nc\nd", "dddddd\"3p", "d\n|a"),
        ("|a\nb\nc\nd", "dddddd\"1p..", "d\nc\nb\n|a"),
        ("|foo bar", "dw\"-p", "bfoo| ar"),
        // `:help quote1`: a delete over `%` goes to register 1 even when it is short.
        ("|(a) b", "d%\"1p", " (a|)b"),
        ("|a b", "yiwwviwp", "a |a"),
        ("|a b c", "yiwwviwpwviwp", "a a |b"),
        ("|a b c", "yiwwviwPwviwP", "a a |a"),
        ("|a\nb\nc", "yyjVp", "a\n|a\nc"),
        ("|a b\nc", "yiwjVp", "a b\n|a"),
        ("|a\nxyz", "yyjlvp", "a\nx\n|a\nz"),
        ("|ab\ncd\nxy", "<C-v>jyGp", "ab\ncd\nx|ay\n c"),
        ("|ab\ncd\n12\n34", "<C-v>jd2jP", "b\nd\n|a12\nc34"),
        ("|a\nb", "yyj:put<CR>", "a\nb\n|a"),
        ("|abc", "\"+ylx\"+p", "b|ac"),
        ("a|b", "ylvyp", "ab|b"),
        ("|a\nb", "yjP", "|a\nb\na\nb"),
        ("a\nb|b", "yk", "|a\nbb"),
        ("a\n\nb1\nb|2", "yip", "a\n\n|b1\nb2"),
    ]);
}

/// A text without a final newline keeps none: what is after its last line break is a line, also
/// when it is empty. After a final newline there is none.
#[test]
fn the_end_of_the_text() {
    check(&[
        ("|a", "o<Esc>", "a\n|"),
        ("|a", "ob<Esc>", "a\n|b"),
        ("  |a", "o<Esc>", "  a\n|"),
        ("|a\n", "o<Esc>", "a\n|\n"),
        ("|a\n", "ob<Esc>", "a\n|b\n"),
        ("|a", "3o<Esc>", "a\n\n\n|"),
        ("|a", "o<Esc>ix<Esc>", "a\n|x"),
        ("|a", "o<Esc>k", "|a\n"),
        ("|a", "o<Esc>kj", "a\n|"),
        ("|a", "o<Esc>ggG", "a\n|"),
        ("|a", "o<Esc>o<Esc>", "a\n\n|"),
        ("|a", "o<Esc>.", "a\n\n|"),
        ("|a", "o<Esc>u", "|a"),
        ("|a", "o<Esc>u<C-r>", "a\n|"),
        ("|a\nb", "yypu<C-r>", "a\n|a\nb"),
        ("|a\nb", "yyjpu<C-r>", "a\nb\n|a"),
        ("a\n|b", "ddu", "a\n|b"),
        ("a|b", "i<CR><Esc>u<C-r>", "|a\nb"),
        ("|a", "O<Esc>", "|\na"),
        ("|a", "Ob<Esc>", "|b\na"),
        ("|a", "o<Esc>Ob<Esc>", "a\n|b\n"),
        ("|a\n", "O<Esc>", "|\na\n"),
        ("|", "o<Esc>", "\n|"),
        ("|", "ob<Esc>", "\n|b"),
        ("|a", "yyp", "a\n|a"),
        ("|a\n", "yyp", "a\n|a\n"),
        ("|a", "yyP", "|a\na"),
        ("|a", "yy2p", "a\n|a\na"),
        ("|a", "o<Esc>yyp", "a\n\n|"),
        ("|a", "o<Esc>kyyjp", "a\n\n|a"),
        ("|a", "o<Esc>kyyjP", "a\n|a\n"),
        ("a|b", "yyo<Esc>pp", "ab\n\nab\n|ab"),
        ("|a\nb", "ddp", "b\n|a"),
        ("|a\nb\n", "ddp", "b\n|a\n"),
        ("a\n|b", "dd", "|a"),
        ("a\n|b\n", "dd", "|a\n"),
        ("|a", "dd", "|"),
        ("|a\n", "dd", "|"),
        ("|a", "o<Esc>dd", "|a"),
        ("|a", "o<Esc>o<Esc>dd", "a\n|"),
        ("|a", "o<Esc>o<Esc>dk", "|a"),
        ("|a", "o<Esc>o<Esc>ykP", "a\n|\n\n\n"),
        ("|a\nb", "J", "a| b"),
        ("|a\nb\n", "J", "a| b\n"),
        ("a\n|b", "J", "a\n|b"),
        ("a\n|b\n", "J", "a\n|b\n"),
        ("|a", "o<Esc>kJ", "|a"),
        ("a\n|b", "x", "a\n|"),
        ("a\n|b", "cc<Esc>", "a\n|"),
        ("a\n|b", "D", "a\n|"),
        ("a\n|b\n", "x", "a\n|\n"),
        ("|a\nb", ":2s/b//<CR>", "a\n|"),
        ("|a", "o<Esc>:t.<CR>", "a\n\n|"),
        ("|a", "o<Esc>:m0<CR>", "|\na"),
        ("|a", "o<Esc>:g/^$/d<CR>", "|a"),
        ("a|b", "a<CR><Esc>", "ab\n|"),
    ]);
}

#[test]
fn insert_and_repeat() {
    check(&[
        ("a|b", "ix<Esc>", "a|xb"),
        ("a|b", "ax<Esc>", "ab|x"),
        ("  a|b", "Ix<Esc>", "  |xab"),
        ("  a|b", "gIx<Esc>", "|x  ab"),
        ("|ab", "Ax<Esc>", "ab|x"),
        ("|ab", "3ix<Esc>", "xx|xab"),
        ("  |a", "ob<Esc>", "  a\n  |b"),
        ("  |a", "Ob<Esc>", "  |b\n  a"),
        ("|a", "3ob<Esc>", "a\nb\nb\n|b"),
        ("|if x:", "ob<Esc>", "if x:\n    |b"),
        ("|f(", "ob<Esc>", "f(\n    |b"),
        // The indentation of a line left empty goes.
        ("  |a\n", "o<Esc>", "  a\n|\n"),
        ("  |a", "ix<CR><CR>y<Esc>", "  x\n  \n  |ya"),
        ("|a\nb", "Ax<Esc>j.", "ax\nb|x"),
        ("|a b c", "cwx<Esc>w.w.", "x x |x"),
        ("|a b c d", "dw.", "|c d"),
        ("|a b c d e", "dw2.", "|d e"),
        ("|a\nb\nc", "dd.", "|c"),
        ("|abc", "x.u", "|bc"),
        ("|a\nb", "ix<BS><BS>y<Esc>j.", "ya\n|yb"),
        ("ab|c ab ", "ix<BS><BS>y<Esc>$.", "ayc a|y "),
        ("|a\nb", "ob<CR>c<Esc>.", "a\nb\nc\nb\n|c\nb"),
        ("|a\nb\nc", "A;<Esc>j.j.", "a;\nb;\nc|;"),
        ("|a b", "viwcx<Esc>w.", "x |x"),
        ("|abc def", "vld w.", "c |f"),
        ("|a\nb\nc\nd\n", "Vjd.", "|"),
        ("|a b\na b", "R12<Esc>j0.", "12b\n1|2b"),
        ("|abcd", "Rxy<BS><Esc>", "|xbcd"),
        ("|ab", "Rxyz<Esc>", "xy|z"),
        ("|ab", "2Rx<Esc>", "x|x"),
        ("|abc\nx", "ihe<Down>y<Esc>", "heabc\nx|y"),
        ("|abc\nx y", "ihe<Down>y<Esc>0.", "heabc\n|yx yy"),
        ("|abc", "ix<Esc>$gi!<Esc>", "x|!abc"),
        ("|x\ny", "yss)j.", "(x)\n|(y)"),
    ]);
}

#[test]
fn visual() {
    check(&[
        ("a|bcd", "vld", "a|d"),
        ("a|bcd", "vhd", "|cd"),
        ("|ab\ncd", "v$d", "|cd"),
        ("|ab\ncd", "vjd", "|d"),
        ("a\n|b\nc", "Vd", "a\n|c"),
        ("|a\nb\nc", "Vjd", "|c"),
        ("a|b\nc", "vVd", "|c"),
        ("a|bcd", "vlohd", "|d"),
        ("|abc\ndef\nghi", "l<C-v>jd", "a|c\ndf\nghi"),
        ("|abc\nd\nghi", "l<C-v>jjIx<Esc>", "a|xbc\nd\ngxhi"),
        ("|abc\nd\nghi", "l<C-v>jjAx<Esc>", "ab|xc\nd x\nghxi"),
        ("|abc\nd\nghi", "<C-v>jj$Ax<Esc>", "abc|x\ndx\nghix"),
        ("|abc\ndef", "<C-v>jcx<Esc>", "|xbc\nxef"),
        ("|abc\ndef", "l<C-v>jD", "|a\nd"),
        ("|abc\ndef", "l<C-v>jrx", "a|xc\ndxf"),
        ("|abc\ndef\nghi\njkl", "<C-v>jd2j.", "bc\nef\n|hi\nkl"),
        ("|a b", "vlrx", "|xxb"),
        ("|aBc", "v$~", "|AbC"),
        ("|abc", "vlU", "|ABc"),
        ("|a\nb\nc", "VjJ", "a| b\nc"),
        ("|a\nb", "Vj>", "    |a\n    b"),
        ("|a\nb", "Vj2>", "        |a\n        b"),
        ("|a b", "viwS)", "|(a) b"),
        ("|a b", "viwS(", "|( a ) b"),
        ("|a\nb", "VS{", "|{\n    a\n}\nb"),
        ("|a b c d", "wvl<Esc>0gvd", "a |c d"),
        ("|abc", "vly<Esc>$p", "abca|b"),
        ("|abc", "v<Esc>x", "|bc"),
        ("a\n|b\nc\nd", "Vj<Esc>gg:'<,'>d<CR>", "a\n|d"),
        ("|a\nb\nc\nd", "Vj:d<CR>", "|c\nd"),
        ("|1\n1\n1", "VG<C-a>", "|2\n2\n2"),
        ("|0\n0\n0", "VGg<C-a>", "|1\n2\n3"),
        ("|a\nb\nc", "Vjy<Esc>Gp", "a\nb\nc\n|a\nb"),
        ("|a\nbb", "vjIx<Esc>", "|xa\nbb"),
    ]);
}

#[test]
fn other_commands() {
    check(&[
        ("|a\nb", "J", "a| b"),
        ("|a\n   b\nc", "3J", "a b| c"),
        ("|f(\n  a\n)", "3J", "f( a|)"),
        ("|a \nb", "J", "a |b"),
        ("|a\n  b", "gJ", "a|  b"),
        ("|a\n\nb", "J", "|a\nb"),
        ("a\n|b", "J", "a\n|b"),
        ("|x = 9", "<C-a>", "x = 1|0"),
        ("|x = 9", "5<C-x>", "x = |4"),
        ("|x-1", "<C-a>", "x|0"),
        ("|0x0f", "<C-a>", "0x1|0"),
        ("|007", "<C-a>", "00|8"),
        ("a1 |b", "<C-a>", "a1 |b"),
        ("|a\n  b", ">>", "    |a\n  b"),
        ("|a\nb\nc", ">j", "    |a\n    b\nc"),
        ("     |a", "<<", " |a"),
        ("if x:\n|y\n    z", "=j", "if x:\n    |y\n        z"),
        ("if x:\n    y\n|z", "==", "if x:\n    y\n|z"),
        ("|a", "gcc", "|# a"),
        ("# |a", "gcc", "|a"),
        ("|a\nb\nc", "gcj", "|# a\n# b\nc"),
        ("|a\nb\n\nc", "gcip", "|# a\n# b\n\nc"),
        ("f|oo bar", "ysiw)", "|(foo) bar"),
        ("f|oo bar", "ysiw(", "|( foo ) bar"),
        ("f|oo bar", "ysaw\"", "|\"foo\" bar"),
        ("f|oo", "ysiw<b class=\"x\"<CR>", "|<b class=\"x\">foo</b>"),
        ("  f|oo bar", "yssb", "  |(foo bar)"),
        ("(f|oo) bar", "ds)", "|foo bar"),
        ("( f|oo ) bar", "ds(", "|foo bar"),
        ("a \"f|oo\" b", "ds\"", "a |foo b"),
        ("a \"f|oo\" b", "cs\"'", "a |'foo' b"),
        ("a (f|oo) b", "csb]", "a |[foo] b"),
        ("<a>f|oo</a>", "dst", "|foo"),
        ("<a>f|oo</a>", "cst(", "|( foo )"),
        ("a \"f|oo\" b", "cs\"<i>", "a |<i>foo</i> b"),
        ("|a\nb\nc", "majj'a", "|a\nb\nc"),
        ("a|b\nc", "majx`a", "a|b\n"),
        ("a|b\nc", "maOx<Esc>`a", "x\na|b\nc"),
        ("a|b\nb\nc", "majd'a", "|c"),
        ("|a\nb\nc", "G``", "|a\nb\nc"),
        ("|a b a b a", "*", "a b |a b a"),
        ("|a b a b a", "*n", "a b a b |a"),
        ("|a b a b a", "#", "a b a b |a"),
        ("|a ab a", "*", "a ab |a"),
        ("|a ab a", "g*", "a |ab a"),
        ("|a b a b", "/b<CR>", "a |b a b"),
        ("|a b a b", "/b<CR>n", "a b a |b"),
        ("|a b a b", "/b<CR>nn", "a |b a b"),
        ("|a b a b", "/b<CR>N", "a b a |b"),
        ("|a b a b", "?b<CR>", "a b a |b"),
        ("|a b a b", "2/b<CR>", "a b a |b"),
        ("|a b", "/zz<Esc>x", "| b"),
        ("|aa bb cc", "2gUl", "|AA bb cc"),
        ("|a b c d", "qaxwq@a", "  |c d"),
        ("|1\n1\n1\n1", "qa<C-a>jq2@a", "2\n2\n2\n|1"),
        ("|1\n1\n1\n1", "qa<C-a>jq@a@@", "2\n2\n2\n|1"),
        ("|a\nb\nc\nd", "qaA;<Esc>jq9@a", "a;\nb;\nc;\nd|;"),
        ("|a\nb\nc", "qaq:let<CR>", "|a\nb\nc"),
        ("|a\nb\nc", "qaqqaA;<Esc>j@aq@a", "a;\nb;\nc|;"),
        ("|a b", "xxu", "| b"),
        ("|a b", "xxuu", "|a b"),
        ("|a b", "xx2u<C-r>", "| b"),
        ("ab|c\nd", "Aone<Esc>u", "ab|c\nd"),
        ("|a", "onew<CR>line<Esc>u", "|a"),
        ("|a\nb\nc", "qaxjq@au", "\n|b\nc"),
        ("|one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen", "gqq",
            "one two three four five six seven eight nine ten eleven twelve thirteen\n|fourteen fifteen"),
        ("|# a\n# b\n\nc\nd", "gqG", "# a b\n\n|c d"),
    ]);
}

#[test]
fn command_line() {
    check(&[
        ("|a\nb\nc", ":3<CR>", "a\nb\n|c"),
        ("|a\nb\nc", ":$<CR>", "a\nb\n|c"),
        ("|a\nb\nc\nd", ":2,3d<CR>", "a\n|d"),
        ("|a\nb\nc\nd", ":.,+1d<CR>", "|c\nd"),
        ("|a\nb\nc\nd", ":/c/d<CR>", "a\nb\n|d"),
        ("|a\nb\nc", ":%d<CR>", "|"),
        ("|aa ba\naa", ":s/a/x/<CR>", "|xa ba\naa"),
        ("|aa ba\naa", ":s/a/x/g<CR>", "|xx bx\naa"),
        ("|aa ba\naa", ":%s/a/x/g<CR>", "xx bx\n|xx"),
        ("|foo bar", ":s/\\(\\w\\+\\) \\(\\w\\+\\)/\\2 \\1/<CR>", "|bar foo"),
        ("|foo bar", ":s/\\v(\\w+) (\\w+)/\\2 \\u\\1/<CR>", "|bar Foo"),
        ("|foo", ":s/o/[&]/g<CR>", "|f[o][o]"),
        ("|a/b", ":s#/#-#<CR>", "|a-b"),
        ("|a/b", ":s/\\//-/<CR>", "|a-b"),
        ("|a,b", ":s/,/\\r/<CR>", "a\n|b"),
        ("|Foo foo", ":s/foo/x/g<CR>", "|x x"),
        ("|Foo foo", ":s/Foo/x/g<CR>", "|x foo"),
        ("|Foo foo", ":s/foo/x/gI<CR>", "|Foo x"),
        ("|a a\na a", ":s/a/b/<CR>j&", "b a\n|b a"),
        ("|a a\na a", ":s/a/b/<CR>g&", "b b\n|b a"),
        ("|aa\naa\naa", ":%s/a/b/c<CR>ynq", "ba\naa\n|aa"),
        ("|a a a", ":s/a/bb/gc<CR>ya", "|bb bb bb"),
        ("|a\nb\nab\nc", ":g/a/d<CR>", "b\n|c"),
        ("|a\nb\nab", ":g/b/d<CR>", "|a"),
        ("|a\nb\nab\nc", ":v/a/d<CR>", "a\n|ab"),
        ("|a\nb\nab\nc", ":g!/a/d<CR>", "a\n|ab"),
        ("|a1\nb\na2", ":g/a/s/a/x/<CR>", "x1\nb\n|x2"),
        ("|a\nb\nc", ":g/./m0<CR>", "|c\nb\na"),
        ("|a\nb\nc", ":g/./normal A;<CR>", "a;\nb;\nc|;"),
        ("|a\nb\nc", ":g/./t.<CR>", "a\na\nb\nb\nc\n|c"),
        ("|a\nb\nab", ":g/a/normal ddP<CR>u", "|a\nb\nab"),
        ("|a\nb\nc", ":m$<CR>", "b\nc\n|a"),
        ("a\nb\n|c", ":m0<CR>", "|c\na\nb"),
        ("|a\nb\nc", ":t$<CR>", "a\nb\nc\n|a"),
        ("|a\nb\nc", ":1,2j<CR>", "a| b\nc"),
        ("|a\nb", ":>><CR>", "        |a\nb"),
        ("|c\na\nb\na", ":sort<CR>", "|a\na\nb\nc"),
        ("|c\na\nb\na", ":sort! u<CR>", "|c\nb\na"),
        ("|x10\nx9", ":sort n<CR>", "|x9\nx10"),
        ("|a\nb", ":%norm Ax<CR>", "ax\nb|x"),
        ("|a b", ":s/a/c/<CR>u", "|a b"),
        ("|a\nb\nc", "jmajmb:'a,'bd<CR>", "|a"),
        ("|a b", ":s/zz/c/<CR>", "|a b"),
        ("|a b", ":nonsense<CR>", "|a b"),
        ("|a b", ":x<BS><BS>x", "| b"),
        ("|a b", ":s/a/c/<CR>:s/c/d/<CR>:<Up><Up><CR>", "|d b"),
        // By key position: `:ы/a/c/` is `:s`.
        ("|a b", ":ы/a/c/<CR>", "|c b"),
    ]);
}

#[test]
fn unusual_text() {
    check(&[
        ("|e\u{301}a", "l", "e\u{301}|a"),
        ("|e\u{301}a", "x", "|a"),
        ("e\u{301}|a", "h", "|e\u{301}a"),
        ("|日本 語", "w", "日本 |語"),
        ("|日本\nabcd", "lj", "日本\nab|cd"),
        ("|\ta\nabcdef", "lj", "\ta\nabcd|ef"),
        ("|日本\nabcd", "<C-v>jd", "|本\ncd"),
        ("привет |мир", "dw", "привет| "),
        ("|привет мир", "fмx", "привет |ир"),
        ("|a\r\nb\r\n", "dd", "|b\n"),
        ("|\n\n", "dd", "|\n"),
        ("|a\n", "Gox<Esc>", "a\n|x\n"),
        ("|a", "Gox<Esc>", "a\n|x"),
        ("|😀b", "x", "|b"),
    ]);
}

#[test]
fn folds_count_as_one_line() {
    let folded = |keys: &str| {
        let mut b = Bench::new("|a\nb\nc\nd\ne");
        b.desk.fold = Some((1, 3));
        b.keys(keys);
        b.desk.fold = None;
        b.shown()
    };
    assert_eq!(folded("jj"), "a\nb\nc\nd\n|e");
    assert_eq!(folded("jdd"), "a\n|e");
    assert_eq!(folded("dj"), "|e");
    assert_eq!(folded("jyyP"), "a\n|b\nc\nd\nb\nc\nd\ne");
    assert_eq!(folded("yyjp"), "a\nb\nc\nd\n|a\ne");
    assert_eq!(folded("jVd"), "a\n|e");
}

#[test]
fn window_commands() {
    let text: String = (0..50).map(|i| format!("{i}\n")).collect();
    let at = |keys: &str| {
        let mut b = Bench::new(&format!("|{text}"));
        b.keys(keys);
        let v = View::new(&b.desk.buffer);
        (v.line_of(b.vim.caret().unwrap()), b.desk.top)
    };
    assert_eq!(at("<C-d>"), (5, 5));
    assert_eq!(at("<C-d><C-d><C-u>"), (5, 5));
    assert_eq!(at("3<C-d>"), (3, 3));
    assert_eq!(at("<C-f>"), (8, 8));
    assert_eq!(at("<C-f><C-b>"), (0, 0));
    assert_eq!(at("3<C-e>"), (3, 3));
    assert_eq!(at("20Gzt"), (19, 19));
    assert_eq!(at("20Gzz"), (19, 14));
    assert_eq!(at("20Gzb"), (19, 10));
    assert_eq!(at("20GztL"), (28, 19));
    assert_eq!(at("20GztLH"), (19, 19));
    assert_eq!(at("20GztM"), (24, 19));
    assert_eq!(at("20Gzt5<C-y>"), (19, 14));
}

#[test]
fn requests_reach_the_ide() {
    let asked = |keys: &str| {
        let mut b = Bench::new("|a\nb\nc");
        b.keys(keys);
        std::mem::take(&mut b.desk.asked)
    };
    use Request::*;
    assert_eq!(asked(":w<CR>"), [Save]);
    assert_eq!(asked(":wq<CR>"), [Save, Close { force: false }]);
    assert_eq!(asked(":q!<CR>"), [Close { force: true }]);
    assert_eq!(asked("ZZ"), [Save, Close { force: false }]);
    assert_eq!(asked(":e src/a.py<CR>"), [Open("src/a.py".into())]);
    assert_eq!(asked(":ц<CR>"), [Save]);
    assert_eq!(asked("gd"), [Declaration]);
    assert_eq!(asked("gr"), [Usages]);
    assert_eq!(asked("K"), [Documentation]);
    assert_eq!(asked("gt3gtgT"), [NextTab, Tab(3), PreviousTab]);
    assert_eq!(asked("]d[d"), [NextProblem, PreviousProblem]);
    assert_eq!(asked("zazozczRzM"), [ToggleFold, OpenFold, CloseFold, OpenFolds, CloseFolds]);
    assert_eq!(asked("<C-w>v<C-w><C-w>"), [SplitRight, NextSplit]);
    assert_eq!(asked("G2<C-o><C-i>"), [Jump { from: 0 }, Back(2), Forward(1)]);
    assert_eq!(asked(":set nonumber wrap<CR>"), [LineNumbers(false), SoftWrap(true)]);
    // Between the steps of a macro, in order.
    assert_eq!(asked("qagtjgTq@a"), [NextTab, PreviousTab, NextTab, PreviousTab]);
}

#[test]
fn notices() {
    let told = |keys: &str| {
        let mut b = Bench::new("|a\nb\nc");
        b.keys(keys);
        std::mem::take(&mut b.desk.told)
    };
    assert_eq!(told(":!ls<CR>"), [Notice::Unsupported("!ls".into())]);
    assert_eq!(told(":foo<CR>"), [Notice::UnknownCommand("foo".into())]);
    assert_eq!(told(":9d<CR>"), [Notice::BadRange]);
    assert_eq!(told("/zz<CR>"), [Notice::NotFound("zz".into())]);
    assert_eq!(told("/\\(<CR>"), [Notice::BadPattern("\\(".into())]);
    assert_eq!(told("'x"), [Notice::NoMark('x')]);
    assert_eq!(told("\"xp"), [Notice::EmptyRegister('x')]);
    assert_eq!(told(":set foo<CR>"), [Notice::UnknownOption("foo".into())]);
    assert_eq!(told(":set ic?<CR>"), [Notice::Option("ic".into())]);
    assert_eq!(told("n"), [Notice::NoPattern]);
}

#[test]
fn read_only_text_stays() {
    let mut b = Bench::new("|foo bar\nbaz");
    b.desk.buffer.read_only = true;
    b.keys("dwddxp>>Jocwx<Esc>ix<Esc>Rab<Esc>:s/a/b/<CR>:g/b/d<CR>:m$<CR>ywP~u<C-r><C-a>");
    assert_eq!(b.text(), "foo bar\nbaz");
    assert!(b.desk.told.iter().all(|n| matches!(n, Notice::ReadOnly | Notice::NotFound(_) | Notice::EmptyRegister(_))), "{:?}", b.desk.told);
}

#[test]
fn escape_by_two_letters() {
    let mut b = Bench::new("|a");
    b.shared.options.escape = Some(['j', 'k']);
    b.keys("ifoojk");
    assert_eq!((b.shown().as_str(), b.vim.mode()), ("fo|oa", Mode::Normal));
    // Neither `j` nor `k` is in what `.` repeats.
    b.keys("0.");
    assert_eq!(b.text(), "foofooa");
    // Other letters after `j` are typed.
    b.keys("ijxk");
    assert_eq!(b.vim.mode(), Mode::Insert);
}

#[test]
fn completion_is_repeated_by_its_result() {
    let mut b = Bench::new("|\n\n");
    b.keys("iimp");
    // The editor accepts a completion: it replaces the prefix and adds an import above.
    b.desk.buffer.replace_ranges(vec![(0..3, "import_module".into())]);
    b.desk.buffer.set_caret(13, false);
    b.desk.buffer.type_char('(');
    b.keys("<Esc>");
    assert_eq!(b.shown(), "import_module|(\n\n");
    b.keys("j.");
    assert_eq!(b.shown(), "import_module(\nimport_module|(\n");
    b.keys("uu");
    assert_eq!(b.text(), "\n\n");
}

#[test]
fn edits_elsewhere_are_not_repeated() {
    let mut b = Bench::new("top\n|\nend");
    b.keys("ijoin");
    b.desk.buffer.replace_ranges(vec![(0..0, "import os\n".into())]);
    b.keys("<Esc>j0.");
    assert_eq!(b.text(), "import os\ntop\njoin\njoinend");
}

#[test]
fn selections_of_the_ide_become_visual_mode() {
    let mut b = Bench::new("|foo bar foo");
    let sel = |a, h| Selection { anchor: a, head: h, goal_col: None };
    b.desk.buffer.set_selections(vec![sel(4, 7)]);
    b.keys("d");
    assert_eq!(b.shown(), "foo | foo");
    b.desk.buffer.set_selections(vec![sel(0, 3), sel(5, 8)]);
    b.keys("cx<Esc>");
    assert_eq!(b.text(), "x  x");
    // A match that Find shows is a place, not a selection.
    b.desk.buffer.set_selections(vec![sel(0, 1)]);
    b.vim.sync(&mut b.desk, false);
    assert_eq!((b.vim.mode(), b.shown().as_str()), (Mode::Normal, "|x  x"));
}

#[test]
fn several_carets_type_together() {
    let mut b = Bench::new("|ab\nab");
    b.desk.buffer.set_selections(vec![Selection::caret(0), Selection::caret(3)]);
    b.keys("ix<Esc>");
    assert_eq!(b.text(), "xab\nxab");
    b.keys("u");
    assert_eq!(b.text(), "ab\nab");
}

#[test]
fn cyrillic_keys_are_commands_by_position() {
    let key = |l: Layout, c: char| Key::Char { cmd: l.position(c), typed: c };
    let run = |l: Layout, marked: &str, typed: &str| {
        let mut b = Bench::new(marked);
        for c in typed.chars() {
            b.key(if c == '\u{1b}' { Key::Esc } else { key(l, c) });
        }
        b.shown()
    };
    // dw, ciw + text, f with a Cyrillic argument, $ (Shift+4 types `;`), dd, "ayy"ap.
    assert_eq!(run(Layout::Russian, "|foo bar", "вц"), "|bar");
    assert_eq!(run(Layout::Russian, "|foo bar", "сшцда\u{1b}"), "д|а bar");
    assert_eq!(run(Layout::Russian, "|раз два", "ад"), "раз |два");
    assert_eq!(run(Layout::Russian, "|foo bar", ";"), "foo ba|r");
    assert_eq!(run(Layout::Russian, "a\n|b", "ЭфннЭфз"), "a\nb\n|b");
    assert_eq!(run(Layout::Ukrainian, "(f|oo)", "вши"), "(|)");
    assert_eq!(run(Layout::Ukrainian, "|foo bar", "фч\u{1b}"), "f|чoo bar");
    for l in [Layout::Russian, Layout::Ukrainian, Layout::Belarusian] {
        for (c, us) in [('й', 'q'), ('ц', 'w'), ('Ц', 'W'), ('п', 'g'), ('П', 'G'), ('ж', ';'), ('Ж', ':'), (';', '$'), (':', '^'), ('?', '&'), (',', '?'), ('.', '/'), ('б', ','), ('ю', '.'), ('5', '5'), ('%', '%'), ('(', '(')] {
            assert_eq!(l.position(c), us, "{l:?} {c}");
        }
    }
    assert_eq!(Layout::Ukrainian.position('і'), 's');
    assert_eq!(Layout::Russian.position('ы'), 's');
    assert_eq!(Layout::from_id("00000419"), Layout::Russian);
    assert_eq!(Layout::from_id("Ukrainian (Unicode)"), Layout::Ukrainian);
    assert_eq!(Layout::from_id("English (US)"), Layout::Latin);
    assert_eq!(key::latin_name("ыщке"), "sort");
    assert_eq!(key::latin_name("іуе"), "set");
}

#[test]
fn patterns() {
    let find = |p: &str, text: &str| {
        let b = Buffer::new(text);
        let v = View::new(&b);
        let p = Pattern::new(p, Case { ignore: true, smart: true }).unwrap_or_else(|e| panic!("{e}"));
        p.matches(&v, 0..v.last_line() + 1).into_iter().map(|r| v.slice(r)).collect::<Vec<_>>().join("|")
    };
    for (p, text, want) in [
        ("a+b", "a+b aab", "a+b"),
        ("a\\+b", "a+b aab", "aab"),
        ("\\va+b", "a+b aab", "aab"),
        ("\\V.*", "a.*b", ".*"),
        ("\\<foo\\>", "foo food foo", "foo|foo"),
        ("a\\{2}", "a aa", "aa"),
        ("a\\{-1,}", "aa", "a|a"),
        ("a\\|b", "abc", "a|b"),
        ("[0-9]*x", "12x", "12x"),
        ("[", "a[b", "["),
        ("a[]]", "a]", "a]"),
        ("^a", "aa\nba", "a"),
        ("a$", "aa", "a"),
        ("a^b$c", "a^b$c", "a^b$c"),
        ("(x)", "(x)", "(x)"),
        ("foo\\zsbar", "foobar bar", "bar"),
        ("foo\\zebar", "foobar foo", "foo"),
        ("Foo", "foo Foo", "Foo"),
        ("foo", "foo Foo", "foo|Foo"),
        ("Foo\\c", "foo Foo", "foo|Foo"),
        ("foo\\C", "foo Foo", "foo"),
        ("a\\nb", "xa\nbc", "a\nb"),
        ("\\d\\d", "1 23", "23"),
        ("\\%(ab\\)\\+", "ababx", "abab"),
        ("x*", "xx", "xx"),
        ("[[:digit:]]\\+", "a12", "12"),
        ("a\\/b", "a/b", "a/b"),
    ] {
        assert_eq!(find(p, text), want, "{p}");
    }
    assert!(Pattern::new("\\(a\\)\\1", Case::default()).is_err());
    assert!(Pattern::new("foo\\@=", Case::default()).is_err());
}

/// xorshift: the same keys on every run.
struct Random(u64);

impl Random {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

const TEXTS: &[&str] = &[
    "|",
    "|\n",
    "|def f(a, b):\n    return \"x\" + a[1]\n\n\nclass A:\n\tpass\n",
    "|e\u{301}\u{302} 日本語 (😀 {мир} [x]).  Next! \n\n  \n\t<b>t</b>",
    "|a\r\nb 10 0xff\r\n\r\n",
];

#[test]
fn random_keys_never_break_the_text() {
    let mut pool: Vec<Key> = "hjklwWbBeE0^$gGfFtT;,%{}()HMLnN*#/?:mdcy><=~JpPrRuxXsSDCYiIaAoOvV.q@&\"'`[]zZ123456789 abJkQ+-_|éя\u{301}".chars().map(Key::char).collect();
    pool.extend("dcyviawpjk<>\"(".chars().cycle().take(60).map(Key::char));
    pool.extend("vdufbeyraxoigwl".chars().map(Key::Ctrl));
    pool.extend([Key::Esc; 24]);
    pool.extend([Key::Enter, Key::Enter, Key::Enter, Key::Tab, Key::Backspace, Key::Delete, Key::Left, Key::Right, Key::Up, Key::Down, Key::Home, Key::End]);
    for seed in 1..=600u64 {
        let mut r = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut b = Bench::new(TEXTS[r.next(TEXTS.len())]);
        let original = b.text();
        let mut typed = Vec::new();
        for _ in 0..120 {
            let k = pool[r.next(pool.len())];
            typed.push(k);
            if b.desk.buffer.len_chars() > 20_000 {
                break;
            }
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| b.key(k)));
            assert!(run.is_ok(), "seed {seed}: {}", typed.iter().map(|k| k.label()).collect::<String>());
            let text = b.text();
            assert_eq!(text.chars().count(), b.desk.buffer.len_chars());
            if let Some(c) = b.vim.caret() {
                assert!(c <= b.desk.buffer.len_chars(), "seed {seed}: the caret at {c}");
            }
        }
        // Out of everything, and back to the text it began with.
        for _ in 0..3 {
            b.key(Key::Esc);
        }
        while b.vim.undo(1, true, &mut b.desk) {}
        let end = b.text();
        while b.vim.undo(1, false, &mut b.desk) {}
        assert_eq!(b.text(), original, "seed {seed}: undo of {}", typed.iter().map(|k| k.label()).collect::<String>());
        while b.vim.undo(1, true, &mut b.desk) {}
        assert_eq!(b.text(), end, "seed {seed}: redo");
    }
}

#[test]
fn large_texts_are_quick() {
    let text: String = (0..200_000).map(|i| format!("    value_{i} = {i}\n")).collect();
    let mut b = Bench::new(&format!("|{text}"));
    let start = Instant::now();
    b.keys(":g/7/d<CR>u:%s/value/x/g<CR>u/value_199999<CR>gg>Gu:g/99/normal A;<CR>ggd}");
    assert_eq!(b.text(), "    \n");
    assert!(start.elapsed() < Duration::from_secs(30), "{:?}", start.elapsed());
}

#[test]
fn endless_macros_stop() {
    let mut b = Bench::new("|a");
    b.shared.registers.record('q', Key::parse("ix<Esc>@q").into_iter().map(Step::Key).collect());
    b.keys("@q");
    assert_eq!(b.desk.told, [Notice::Stopped]);
    assert!(b.text().len() > text::UNDO_LIMIT);
    b.keys("u");
    assert_eq!(b.text(), "a");
}

#[test]
fn a_macro_stopped_at_any_step_is_one_step_of_undo() {
    for steps in 1..12 {
        let mut b = Bench::new("|a");
        b.shared.registers.record('q', Key::parse("ix<Esc>@q").into_iter().map(Step::Key).collect());
        b.shared.play_steps = Some(steps);
        b.keys("@q");
        assert_eq!(b.desk.told, [Notice::Stopped], "{steps}");
        assert_eq!(b.vim.mode(), Mode::Normal, "{steps}");
        if b.text() != "a" {
            b.keys("u");
        }
        assert_eq!(b.text(), "a", "{steps}");
    }
}

#[test]
fn long_commands_are_one_step_of_undo() {
    let text = "a b\n".repeat(3 * text::UNDO_LIMIT);
    let mut b = Bench::new(&format!("|{text}"));
    b.keys(":%normal xAc<CR>");
    assert_eq!(b.text(), " bc\n".repeat(3 * text::UNDO_LIMIT));
    b.keys("u");
    assert_eq!(b.text(), text);
}
