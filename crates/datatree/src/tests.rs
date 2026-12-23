use crate::path::{self, Step, Style};
use crate::rows::Rows;
use crate::*;

fn tree(text: &str, format: Format) -> Tree {
    Tree::read(Source::Text(text.into()), format, &Job::default()).unwrap().unwrap()
}

fn json(text: &str) -> Tree {
    tree(text, Format::Json)
}

/// The whole tree in short: `{a:1 b:[2 3]}`, for small ones.
fn show(t: &Tree, n: &Node) -> String {
    let kids = || (0..n.count.div_ceil(PAGE)).flat_map(|p| t.page(n, p)).map(|c| show(t, &c)).collect::<Vec<_>>().join(" ");
    let key = t.key(n).filter(|_| n.kind != Kind::Element).map(|k| format!("{k}:")).unwrap_or_default();
    let v = match n.kind {
        Kind::Root => kids(),
        Kind::Object => format!("{{{}}}", kids()),
        Kind::Array => format!("[{}]", kids()),
        Kind::Element => format!("<{} {}>", t.key(n).unwrap(), kids()),
        Kind::Missing => "?".into(),
        Kind::Text => format!("'{}'", t.value(n, 1000).0),
        _ => t.value(n, 1000).0,
    };
    key + &v
}

fn whole(text: &str, format: Format) -> String {
    let t = tree(text, format);
    show(&t, t.root())
}

#[test]
fn json_as_it_is() {
    assert_eq!(whole(r#"{"a": 1, "b": [2, "x\ny", {"c": null}], "": true}"#, Format::Json), "{a:1 b:[2 x\ny {c:null}] :true}");
    // Repeated keys, long numbers and other ways to write it stay.
    let t = json("// note\n{a: 1, 'a': 12345678901234567890123.4500, /* x */ \"n\": NaN, b: +.5,}");
    assert_eq!(show(&t, t.root()), "{a:1 a:12345678901234567890123.4500 n:NaN b:+.5}");
    assert_eq!((t.problems.count, t.stats.comments), (0, 2));
    assert_eq!(whole("{\"id\":1}\n{\"id\":2}\n", Format::JsonLines), "{id:1} {id:2}");
    assert_eq!(whole("", Format::Json), "");
    assert_eq!(whole("\u{feff}[1]", Format::Json), "[1]");
    assert_eq!(whole("\"\\ud83d\\ude00 \\ud83d \\u12 \\q é\"", Format::Json), "😀 \u{fffd} \\u12 \\q é");
}

#[test]
fn broken_json_gives_what_is_there() {
    for (text, want) in [
        (r#"{"a": 1, "b": [1, 2"#, "{a:1 b:[1 2]}"),
        (r#"{"a": , "b"  "c": 3 "d": 4}"#, "{a:? b:? c:3 d:4}"),
        (r#"{"a": [1, {"b": 2 ] , "c": 3}"#, "{a:[1 {b:2}] c:3}"),
        ("[1, 2]]", "[1 2]"),
        (r#"{"a" "b", "c": tru}"#, "{a:b c:tru}"),
        ("}{", "{}"),
        ("[\"open\n, 2]", "[open 2]"),
        ("[1,,2,]", "[1 2]"),
        ("{[1]: 2}", "{[1] 2:?}"),
        ("[tru, 'a\\", "[tru a\\]"),
        ("/*", ""),
    ] {
        let t = json(text);
        assert_eq!(show(&t, t.root()), want, "{text}");
        assert!(t.problems.count > 0, "{text}");
    }
}

#[test]
fn xml_as_it_is() {
    let text = "<?xml version=\"1.0\"?>\n<!DOCTYPE a [<!ENTITY x \"y>\">]>\n<a x='1' ns:y=\"&lt;2&gt;\">\n  <b/>text &amp; <i>mixed</i> tail\n <![CDATA[<raw>]]><!-- note --></a>\n";
    let t = tree(text, Format::Xml);
    assert_eq!(t.problems.count, 0);
    assert_eq!(show(&t, &t.page(t.root(), 0)[1]), "<a x:1 ns:y:<2> <b > 'text &' <i 'mixed'> 'tail' <raw> note>");
    let i = &t.page(&t.page(t.root(), 0)[1], 0)[4];
    assert_eq!((t.value(i, 100).0.as_str(), i.opens()), ("mixed", false));
    for (text, want) in [
        ("<a><b>x</a>", "<a <b 'x'>>"),
        ("<a><b></c></b></a>", "<a <b >>"),
        ("<a x=1 y>", "<a x:1 y:>"),
        ("<a b='1' <c/>", "<a b:1 <c >>"),
        ("a < b", "'a' '< b'"),
        ("<a>1</a></a>", "<a '1'>"),
    ] {
        let t = tree(text, Format::Xml);
        assert_eq!(show(&t, t.root()), want, "{text}");
        assert!(t.problems.count > 0, "{text}");
    }
}

#[test]
fn yaml_and_toml() {
    let t = tree("a: 1\nb:\n  - x: 'it''s'\n  - 0x1F\nc: |\n  two\n  lines\nd:\n", Format::Yaml);
    assert_eq!(show(&t, t.root()), "{a:1 b:[{x:it's} 0x1F] c:two\nlines\n d:?}");
    let t = tree("a.b = 1_000\n[[l]]\nd = 1979-05-27\n[[l]]\ns = \"\\u0041\"\n", Format::Toml);
    assert_eq!(show(&t, t.root()), "{a:{b:1_000} l:[{d:1979-05-27} {s:A}]}");
    let chain = t.locate(text_at(&t, "\"\\u0041"));
    assert_eq!(path::write(&path::steps(&t, &chain), Style::Path), "$.l[1].s");
    assert!(Tree::read(Source::Text("a: [".into()), Format::Yaml, &Job::default()).unwrap().is_err());
    // A hostile one is refused, not a stack overflow.
    assert!(Tree::read(Source::Text("[".repeat(100_000).as_str().into()), Format::Yaml, &Job::default()).unwrap().is_err());
    assert!(Tree::read(Source::Text("- ".repeat(100_000).as_str().into()), Format::Yaml, &Job::default()).unwrap().is_err());
    assert_eq!(whole("# only this\n", Format::Yaml), "");
}

fn text_at(t: &Tree, what: &str) -> usize {
    t.source().text(0..t.source().len()).find(what).unwrap()
}

/// Large enough for the index: 30,000 records and a long list of numbers.
fn large() -> String {
    let mut s = String::from("{\"items\": [");
    for i in 0..30_000 {
        s.push_str(&format!("{}\n  {{\"id\": {i}, \"name\": \"имя {i}\", \"tags\": [\"a\", {{\"deep\": [{i}]}}]}}", if i > 0 { "," } else { "" }));
    }
    s.push_str("], \"numbers\": [");
    s.push_str(&(0..100_000).map(|i| i.to_string()).collect::<Vec<_>>().join(","));
    s.push_str("], \"last\": true}");
    s
}

#[test]
fn large_ones_are_read_in_pieces() {
    let text = large();
    let t = json(&text);
    let top = t.top();
    assert_eq!((top.count, t.problems.count), (3, 0));
    let kids = t.page(&top, 0);
    assert_eq!((kids[0].count, kids[1].count), (30_000, 100_000));
    let last = t.page(&kids[0], 29_999 / PAGE).pop().unwrap();
    assert_eq!((last.index, show(&t, &last).as_str()), (29_999, "{id:29999 name:имя 29999 tags:[a {deep:[29999]}]}"));
    assert_eq!(t.value(&t.page(&kids[1], 77_777 / PAGE)[77_777 % PAGE], 99).0, "77777");
    // There and back by the place in the text.
    for i in [0, 63, 64, 12_345, 29_999] {
        let at = text.find(&format!("\"deep\": [{i}]")).unwrap() + 9;
        let chain = t.locate(at);
        let steps = path::steps(&t, &chain);
        assert_eq!(path::write(&steps, Style::Path), format!("$.items[{i}].tags[1].deep[0]"));
        assert_eq!(path::follow(&t, &steps).unwrap(), chain);
    }
    let q = |text: &str, keys, values| find::find(&t, &find::Query { text: text.into(), keys, values, case: false }, &Job::default()).unwrap();
    let hits = q("ИМЯ 1234", true, true);
    assert_eq!(hits.count, 11);
    assert_eq!(path::write(&path::steps(&t, &t.locate(hits.at[1])), Style::Path), "$.items[12340].name");
    assert_eq!((q("name", true, false).count, q("name", false, true).count), (30_000, 0));
}

#[test]
fn places_in_the_text() {
    let text = "{\"a\": [1, {\"b\": 2}], \"c\": {}}";
    let t = json(text);
    let at = |i: usize| path::write(&path::steps(&t, &t.locate(i)), Style::Path);
    let f = |s: &str| text.find(s).unwrap();
    assert_eq!([at(0), at(f("\"a")), at(f("[")), at(f("1") + 1), at(f("2")), at(f("}"))], ["$", "$.a", "$.a", "$.a[0]", "$.a[1].b", "$.a[1].b"]);
    assert_eq!([at(f("}") + 1), at(f("{}") + 1), at(text.len())], ["$.a[1]", "$.c", "$"]);
    let text = "<r><b/><b id='1'>x<!--c-->y</b><c/></r>";
    let t = tree(text, Format::Xml);
    let at = |s: &str| path::write(&path::steps(&t, &t.locate(text.find(s).unwrap())), Style::XPath);
    assert_eq!([at("<b/"), at("id"), at("x"), at("y"), at("<c"), at("</r")], ["/r/b[1]", "/r/b[2]/@id", "/r/b[2]/text()[1]", "/r/b[2]/text()[2]", "/r/c", "/r"]);
}

#[test]
fn paths_in_every_style() {
    let steps = [Step::Key("a b".into()), Step::Index(3), Step::Key("x/y~\"".into()), Step::Key("ok".into())];
    let t = |s| path::write(&steps, s);
    assert_eq!(t(Style::Path), r#"$["a b"][3]["x/y~\""].ok"#);
    assert_eq!(t(Style::Pointer), "/a b/3/x~1y~0\"/ok");
    assert_eq!(t(Style::Python), r#"data["a b"][3]["x/y~\""]["ok"]"#);
    let read = |s: &str| path::read(s, Format::Json);
    assert_eq!(read(&t(Style::Path)).unwrap(), steps);
    assert_eq!(read(&t(Style::Python)).unwrap(), steps);
    let token = |s: &str| Step::Token(s.into());
    assert_eq!(read("/a b/3/x~1y").unwrap(), [token("a b"), token("3"), token("x/y")]);
    assert_eq!(read("orders[2].id").unwrap(), read("$.orders[2].id").unwrap());
    for no in ["name", "a word", "$.", "$[", "$[\"a]", "a[x]", "3.14", ""] {
        assert_eq!(read(no), None, "{no}");
    }
    assert_eq!(path::read("/a/b[2]/@id", Format::Xml).unwrap(), [Step::Element("a".into(), None), Step::Element("b".into(), Some(2)), Step::Attribute("id".into())]);
    let j = json(r#"{"a": [0, {"3": "x", "3": "y"}]}"#);
    let chain = path::follow(&j, &read("/a/1/3").unwrap()).unwrap();
    assert_eq!(j.value(chain.last().unwrap(), 9).0, "y");
    assert_eq!(path::follow(&j, &read("$.a[7].b").unwrap()), Err(1));
}

#[test]
fn very_deep_ones() {
    let n = 150_000;
    let text = format!("{}1{}", "[".repeat(n), "]".repeat(n));
    let t = json(&text);
    assert_eq!((t.stats.depth, t.problems.count), (n + 1, 0));
    assert_eq!(t.locate(n).len(), n + 1);
    // Deeper than what is read: said, and no crash.
    let t = json(&"{\"a\":[".repeat(MAX_DEPTH));
    assert!(t.problems.first.iter().any(|p| p.message.contains("deep")));
    let t = tree(&"<a>".repeat(100_000), Format::Xml);
    let mut rows = Rows::new(t.top());
    assert!(rows.reveal(&t.locate(300)).is_some());
}

#[test]
fn rows_of_what_is_open() {
    let t = json(r#"{"a": {"x": 1, "y": {"z": 2}}, "b": 3, "c": [4, [5, 6]]}"#);
    let mut r = Rows::new(t.top());
    let keys = |r: &mut Rows| {
        let places = r.places(0..r.len());
        assert_eq!(places.len(), r.len());
        places.into_iter().map(|p| format!("{}{}", "-".repeat(p.depth), r.node(&t, p).map(|n| t.key(&n).unwrap_or(n.index.to_string())).unwrap())).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(keys(&mut r), "a b c");
    let at = |r: &Rows, i| r.place(i).unwrap();
    let p = at(&r, 2);
    r.set_open(&t, p, true);
    let p = at(&r, 0);
    r.set_open(&t, p, true);
    let p = at(&r, 2);
    r.set_open(&t, p, true);
    let p = at(&r, 3);
    assert_eq!(path::write(&path::steps(&t, &r.chain(&t, p)), Style::Path), "$.a.y.z");
    assert_eq!(keys(&mut r), "a -x -y --z b c -0 -1");
    assert_eq!((r.parent_row(at(&r, 3)), r.parent_row(at(&r, 7)), r.parent_row(at(&r, 4))), (Some(2), Some(5), None));
    // Every part of the list is what the whole of it has there.
    let all = r.places(0..99);
    for from in 0..8 {
        for to in from..9 {
            assert_eq!(r.places(from..to), all[from..to.min(8)], "{from}..{to}");
        }
    }
    // Folded with what was open in it, and back.
    let p = at(&r, 0);
    r.set_open(&t, p, false);
    assert_eq!(keys(&mut r), "a b c -0 -1");
    r.set_open(&t, p, true);
    assert_eq!(keys(&mut r), "a -x -y --z b c -0 -1");
    let open = r.opened(&t);
    // Another text: what is still there is open again.
    let t2 = json(r#"{"new": 0, "c": [4, [5, 6]], "a": {"y": {"z": 2}}}"#);
    let mut r2 = Rows::new(t2.top());
    r2.reopen(&t2, &open);
    let names: Vec<String> = r2.places(0..99).into_iter().map(|p| r2.node(&t2, p).map(|n| t2.key(&n).unwrap_or(n.index.to_string())).unwrap()).collect();
    assert_eq!(names.join(" "), "new c 0 1 a y z");
    r.fold_all();
    assert!(r.open_all(&t, None, usize::MAX));
    assert_eq!(keys(&mut r), "a -x -y --z b c -0 -1 --0 --1");
    r.fold_all();
    assert_eq!(r.reveal(&t.locate(text_at(&t, "6"))), Some(6));
    assert_eq!(keys(&mut r), "a b c -0 -1 --0 --1");
    let one = json("42");
    let mut only = Rows::new(one.top());
    let p = only.place(0).unwrap();
    assert_eq!(only.chain(&one, p), [one.top()]);
    assert_eq!(Rows::new(one.top()).len(), 1);
}

fn apply(t: &Tree, mut edits: Vec<edit::Edit>) -> String {
    let mut text = t.source().text(0..t.source().len());
    edits.sort_by_key(|e| std::cmp::Reverse(e.0.start));
    for (r, s) in edits {
        text.replace_range(r, &s);
    }
    text
}

fn node(t: &Tree, p: &str) -> (Node, Node) {
    let mut chain = path::follow(t, &path::read(p, t.format).unwrap()).unwrap();
    let n = chain.pop().unwrap();
    (chain.pop().unwrap_or(t.root().clone()), n)
}

#[test]
fn edits_touch_only_their_value() {
    use edit::Typed::*;
    let text = "{\n  // first\n  \"a\": \"x\", // about a\n  \"b\": 1.50,\n  \"c\": [1, 2, 3]\n}\n";
    let t = json(text);
    let set = |p: &str, v| edit::set(&t, &node(&t, p).1, v).map(|e| apply(&t, e));
    assert_eq!(set("$.a", Text("say \"hi\"\n")).unwrap(), text.replace("\"x\"", r#""say \"hi\"\n""#));
    assert_eq!(set("$.b", Literal("2.50")).unwrap(), text.replace("1.50", "2.50"));
    assert_eq!(set("$.b", Literal("{\"n\": []}")).unwrap(), text.replace("1.50", "{\"n\": []}"));
    assert!(set("$.b", Literal("2.5.0")).is_err() && set("$.b", Literal("1, 2")).is_err() && set("$.c", Literal("1")).is_err());
    let remove = |p: &str| {
        let (parent, n) = node(&t, p);
        apply(&t, edit::remove(&t, &parent, &n).unwrap())
    };
    assert_eq!(remove("$.b"), text.replace("  \"b\": 1.50,\n", ""));
    assert_eq!(remove("$.c"), text.replace("1.50,", "1.50").replace("  \"c\": [1, 2, 3]\n", ""));
    assert_eq!([remove("$.c[0]"), remove("$.c[2]")], [text.replace("1, 2", "2"), text.replace(", 3", "")]);
    let copy = |p: &str| apply(&t, edit::duplicate(&t, &node(&t, p).1).unwrap());
    assert_eq!([copy("$.c[1]"), copy("$.b")], [text.replace("2,", "2, 2,"), text.replace("1.50,", "1.50,\n  \"b copy\": 1.50,")]);
    let renamed = edit::rename(&t, &node(&t, "$.a").1, "имя").unwrap();
    assert_eq!(apply(&t, renamed), text.replace("\"a\"", "\"имя\""));
    let missing = json("{\"a\": }");
    let n = node(&missing, "$.a").1;
    assert_eq!(apply(&missing, edit::set(&missing, &n, Literal("1")).unwrap()).replace(' ', ""), "{\"a\":1}");
}

#[test]
fn edits_of_the_other_formats() {
    use edit::Typed::*;
    let text = "<r>\n  <b id='1'>x</b>\n  <c/>\n  <d></d>\n</r>";
    let t = tree(text, Format::Xml);
    let set = |p: &str, v: &str| edit::set(&t, &node(&t, p).1, Text(v)).map(|e| apply(&t, e));
    assert_eq!(set("/r/b", "a<b").unwrap(), text.replace("x<", "a&lt;b<"));
    assert_eq!(set("/r/b/@id", "it's").unwrap(), text.replace("'1'", "'it&apos;s'"));
    assert_eq!([set("/r/c", "1").unwrap(), set("/r/d", "1").unwrap()], [text.replace("<c/>", "<c>1</c>"), text.replace("<d></d>", "<d>1</d>")]);
    assert!(set("/r", "x").is_err());
    let renamed = edit::rename(&t, &node(&t, "/r/b").1, "ns:q").unwrap();
    assert_eq!(apply(&t, renamed), text.replace("<b ", "<ns:q ").replace("</b>", "</ns:q>"));
    let (parent, n) = node(&t, "/r/c");
    assert_eq!(apply(&t, edit::remove(&t, &parent, &n).unwrap()), text.replace("  <c/>\n", ""));
    let yaml = "a: x # note\nb: 'y'\nn: 3\n";
    let t = tree(yaml, Format::Yaml);
    let set = |p: &str, v| edit::set(&t, &node(&t, p).1, v).map(|e| apply(&t, e));
    assert_eq!(set("$.a", Text("plain text")).unwrap(), yaml.replace("x #", "plain text #"));
    assert_eq!(set("$.a", Text("no")).unwrap(), yaml.replace("x #", "\"no\" #"));
    assert_eq!(set("$.n", Literal("4")).unwrap(), yaml.replace('3', "4"));
    assert!(set("$.n", Literal("four")).is_err());
    let t = tree("a = 1\n", Format::Toml);
    assert_eq!(apply(&t, edit::set(&t, &node(&t, "$.a").1, Text("x\"y")).unwrap()), "a = \"x\\\"y\"\n");
    assert!(edit::is_literal(&t, "2025-12-23") && !edit::is_literal(&t, "word"));
}

#[test]
fn lists_as_tables() {
    let t = json("[{\"id\": 1, \"name\": \"a\\tb\"}, {\"name\": \"Zoë\", \"at\": {\"x\": [1, 2]}}, 7, {\"id\": null, \"id\": \"\\\"q\\\"\"}]");
    assert!(table::fits(&t, &t.top()));
    let b = table::build(&t, &t.top(), &Job::default()).unwrap();
    assert_eq!(b.columns, ["id", "name", "at", "(value)"]);
    assert_eq!(b.text, "id\tname\tat\t(value)\n1\t\"a\tb\"\t\t\n\tZoë\tx: [2]\t\n\t\t\t7\n\"\"\"q\"\"\"\t\t\t");
    assert_eq!(b.rows, 4);
    let (item, cell) = table::at(&t, &t.top(), 1, "at").unwrap();
    assert_eq!((item.index, cell.unwrap().kind), (1, Kind::Object));
    assert!(table::at(&t, &t.top(), 1, "id").unwrap().1.is_none() && table::at(&t, &t.top(), 9, "id").is_none());
    let numbers = json("[1, 2]");
    assert!(!table::fits(&numbers, &numbers.top()));
    let x = tree("<l v='2'><!-- c --><p id='1'><n>A</n></p><p id='2'><n>B</n><n>C</n></p></l>", Format::Xml);
    assert!(table::fits(&x, &x.top()));
    let b = table::build(&x, &x.top(), &Job::default()).unwrap();
    assert_eq!(b.text, "@id\tn\n1\tA\n2\tC");
    assert_eq!(x.value(&table::at(&x, &x.top(), 1, "@id").unwrap().1.unwrap(), 9).0, "2");
}

#[test]
fn differences_by_path() {
    let a = json(r#"{"v": 1, "list": [{"id": 1, "n": "a"}, {"id": 2, "n": "b"}], "gone": [1], "s": "\u0041", "k": {"x": 1}}"#);
    let b = json(r#"{"s": "A", "list": [{"id": 2, "n": "b"}, {"n": "c", "id": 1}, {"id": 3}], "v": 1.0, "k": [1], "new": null}"#);
    let d = diff::compare(&a, &b, &Job::default()).unwrap();
    let shown: Vec<String> = d.list.iter().map(|d| format!("{:?} {}", d.change, path::write(&d.path, Style::Path))).collect();
    assert_eq!(shown, ["Changed $.v", "Removed $.gone", "Changed $.k", "Added $.new", "Added $.list[2]", "Changed $.list[0].n"]);
    assert_eq!(diff::compare(&a, &a, &Job::default()).unwrap().count, 0);
    let (x, y) = (tree("<a k='1'>t</a>", Format::Xml), tree("<a k=\"1\"> t </a>", Format::Xml));
    assert_eq!(diff::compare(&x, &y, &Job::default()).unwrap().count, 0);
}

#[test]
fn converted() {
    use convert::{convert, Loss};
    let c = |t: &str, a, b| convert(t, a, b).unwrap();
    let json = r#"{"a": 1, "b": [true, null, {"x": "yes", "y": 1.50}], "t": "one\ntwo\n", "e": [], "big": 12345678901234567890123, "d": {"k 1": "a: b"}}"#;
    let y = c(json, Format::Json, Format::Yaml);
    assert_eq!(y.text, "a: 1\nb:\n  - true\n  - null\n  - x: \"yes\"\n    \"y\": 1.50\nt: |\n  one\n  two\ne: []\nbig: 12345678901234567890123\nd:\n  \"k 1\": \"a: b\"\n".replace("\"k 1\"", "k 1"));
    assert!(y.losses.is_empty());
    let t = c(json, Format::Json, Format::Toml);
    assert_eq!(t.text, "a = 1\nb = [true, { x = \"yes\", y = 1.50 }]\nt = \"one\\ntwo\\n\"\ne = []\nbig = \"12345678901234567890123\"\n\n[d]\n\"k 1\" = \"a: b\"\n");
    assert_eq!(t.losses, [(Loss::Nulls, 1), (Loss::Numbers, 1)]);
    let y = c("# c\nbase: &b {x: 1}\nuse: *b\nv: !t 2\nv: 3\n---\nz: 1\n", Format::Yaml, Format::Json);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&y.text).unwrap(), serde_json::json!({"base": {"x": 1}, "use": {"x": 1}, "v": 3}));
    let lost: Vec<Loss> = y.losses.iter().map(|l| l.0).collect();
    assert_eq!(lost, [Loss::Comments, Loss::Tags, Loss::Anchors, Loss::Documents]);
    let t = c("n = 0x1F\nd = 2025-12-23\nf = inf\n[[p]]\nm = '''\nraw'''\n", Format::Toml, Format::Json);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&t.text).unwrap(), serde_json::json!({"n": 31, "d": "2025-12-23", "f": "inf", "p": [{"m": "raw"}]}));
    assert_eq!(t.losses, [(Loss::Dates, 1), (Loss::NotFinite, 1)]);
    let x = c("<r v='1'><i>1</i><i>2</i><e/>tail<!--c--></r>", Format::Xml, Format::Json);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&x.text).unwrap(), serde_json::json!({"r": {"@v": "1", "i": ["1", "2"], "e": null, "#text": "tail"}}));
    assert_eq!(x.losses, [(Loss::Comments, 1), (Loss::Mixed, 1)]);
    assert!(convert("[1]", Format::Json, Format::Toml).is_err());
    assert_eq!(convert("{\n\"a\": }", Format::Json, Format::Yaml).unwrap_err(), "Line 2: A value is missing after the key");
    assert_eq!(c("[{\"a\": 1}, 2]", Format::Json, Format::JsonLines).text, "{\"a\": 1}\n2\n");
}

/// Whatever a text of YAML or TOML is made of, reading it back gives the same.
#[test]
fn texts_come_back() {
    let texts = ["", "yes", "1", "1.5", "0x10", "1e5", "- a", "a: b", "a #b", "'q'", "\"q\"", " lead", "trail ", "x\ny", "x\ny\n", "\n", "x\n\n", " x\ny", "x \ny", "tab\there", "\u{1}", "é, [x]", "3 apples", "2025-12-23", "~", "null", "a:", "*x", "&x", "!x", "%x", "@x", "`x", "|", ">", "?", "a\\nb", "\u{7f}", "12:30", ".5", "...", "---", "x\ty\nz"];
    for t in texts {
        let json = serde_json::to_string(&serde_json::json!({ "k": t, "l": [t], t: 1 })).unwrap();
        for to in [Format::Yaml, Format::Toml] {
            let there = convert::convert(&json, Format::Json, to).unwrap();
            let back = convert::convert(&there.text, to, Format::Json).unwrap_or_else(|e| panic!("{t:?} {e}\n{}", there.text));
            assert_eq!(serde_json::from_str::<serde_json::Value>(&back.text).unwrap(), serde_json::from_str::<serde_json::Value>(&json).unwrap(), "{t:?}\n{}", there.text);
        }
    }
}

#[test]
fn decoded() {
    use decode::*;
    assert_eq!(date(1_766_491_200_000_000_000).unwrap(), "2025-12-23 12:00:00 UTC");
    assert_eq!([unix_time("1766491200"), unix_time("1766491200.25"), unix_time("1766491200000"), unix_time("x")], [Some(1_766_491_200_000_000_000), Some(1_766_491_200_250_000_000), Some(1_766_491_200_000_000_000), None]);
    assert_eq!(date(unix_time("-1").unwrap()).unwrap(), "1969-12-31 23:59:59 UTC");
    for (s, want) in [("2025-12-23T12:00:00Z", Some(1_766_491_200)), ("2025-12-23 14:00+02:00", Some(1_766_491_200)), ("1970-01-01", Some(0)), ("2025-02-29", None), ("2025-12-23T25:00", None), ("2025-12-23x", None), ("12", None), ("2025-12-23 12:00:00 UTC", Some(1_766_491_200)), ("ééééé", None)] {
        assert_eq!(parse_date(s).map(|n| n / 1_000_000_000), want, "{s}");
    }
    assert!(looks_like_time("created_at", "1766491200").is_some() && looks_like_time("id", "1766491200").is_none() && looks_like_time("time", "12").is_none());
    assert!(looks_like_time("format", "1766491200").is_none() && looks_like_time("updatedAt", "1766491200000").is_some());
    let token = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ6b2UiLCJleHAiOjE3NjY0OTEyMDB9.c2ln";
    let j = jwt(token).unwrap();
    assert_eq!((j.payload["sub"].as_str(), j.expires, j.times()[0].1.as_str()), (Some("zoe"), Some(1_766_491_200), "2025-12-23 12:00:00 UTC"));
    assert!(jwt("a.b.c").is_err() && jwt("abc").is_err());
    assert_eq!([from_hex("48 65"), from_hex("0x48,0x65"), from_hex("\\x48\\x65"), from_hex("4865")], [Ok(b"He".to_vec()), Ok(b"He".to_vec()), Ok(b"He".to_vec()), Ok(b"He".to_vec())]);
    assert!(from_hex("486").is_err() && from_hex("zz").is_err() && from_hex("").is_err() && from_hex("éé").is_err());
    let id = uuid("0193f2a0-5c00-7abc-8def-0123456789ab").unwrap();
    assert!(id[1].1.starts_with('7') && id.iter().any(|f| f.0 == "Time" && f.1.starts_with("2024-12-2")), "{id:?}");
    let one = uuid("{c232ab00-9414-11ec-b3c8-9f6bdeced846}").unwrap();
    assert!(one.contains(&("Time", "2022-02-22 19:22:22 UTC".into())), "{one:?}");
    assert!(uuid("nope").is_err() && uuid("00000000-0000-0000-0000-000000000000").unwrap()[1].1.starts_with("nil"));
    assert_eq!(html_decode("a &lt;b&gt; caf&eacute; &#8364; &#x20AC; &no; & &amp;amp;"), "a <b> café € € &no; & &amp;");
    assert_eq!(html_decode(&html_encode("<a href=\"x\">'&'</a>")), "<a href=\"x\">'&'</a>");
    assert_eq!([color("#f80"), color("#ff8800"), color("#ff880080"), color("#ff88")], [Some(0xFF88_00FF), Some(0xFF88_00FF), Some(0xFF88_0080), None]);
    assert_eq!(picture("data:image/gif;base64,R0lGODlh").unwrap(), (Picture::Gif, b"GIF89a".to_vec()));
    assert!(picture("plain").is_none() && is_picture("R0lGOD").is_none());
    assert_eq!([base64("Zg=="), base64("Zm8"), base64("-_8="), base64("Zg==Zg"), base64("Z")], [Ok(vec![b'f']), Ok(b"fo".to_vec()), Ok(vec![0xfb, 0xff]), Err("Not valid Base64"), Err("Not valid Base64")]);
}

/// Texts cut and mixed anywhere: no panic, and every page and place agrees with the others.
#[test]
fn any_text_is_read() {
    let pieces = ["{", "}", "[", "]", ",", ":", "\"a\"", "\"", "1", "tru", " ", "\n", "//", "/*", "*/", "\\", "é", "'", "<", ">", "</a>", "<a", "<b x='1'>", "/>", "<!--", "-->", "&", "<![CDATA[", "<?p", "="];
    let mut seed = 7u64;
    let mut below = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for _ in 0..4000 {
        let text: String = (0..below(40)).map(|_| pieces[below(pieces.len())]).collect();
        for f in [Format::Json, Format::JsonLines, Format::Xml] {
            let t = tree(&text, f);
            let mut left = vec![t.root().clone()];
            while let Some(n) = left.pop() {
                let kids: Vec<Node> = (0..n.count.div_ceil(PAGE)).flat_map(|p| t.page(&n, p)).collect();
                assert_eq!(kids.len(), n.count, "{f:?} {text:?} {n:?}");
                let mut at = n.start;
                for k in &kids {
                    let e = k.extent();
                    assert!(at <= e.start && e.end <= n.end, "{f:?} {text:?} {k:?}");
                    at = e.end;
                }
                left.extend(kids);
            }
            for i in 0..=text.len() {
                t.locate(i);
            }
        }
    }
}
