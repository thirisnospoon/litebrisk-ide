use super::*;

fn table(text: &str) -> Table {
    Table::parse(text.into(), detect_delimiter(text)).unwrap()
}

fn rows(t: &Table) -> Vec<Vec<String>> {
    (0..t.len()).map(|r| t.fields(r).map(|f| t.value(f).into_owned()).collect()).collect()
}

fn order(t: &Table, a: Arrange) -> Vec<String> {
    let rows = t.arrange(&a).unwrap_or_else(|| (u32::from(a.header)..t.len() as u32).collect());
    rows.iter().map(|&r| t.fields(r as usize).map(|f| t.value(f).into_owned()).next().unwrap()).collect()
}

/// Repeatable pseudo-random numbers.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % n
    }

    fn text(&mut self, alphabet: &[&str], len: usize) -> String {
        (0..len).map(|_| alphabet[self.below(alphabet.len())]).collect()
    }
}

#[test]
fn delimiters() {
    assert_eq!(detect_delimiter("a,b,c\n1,2,3\n"), b',');
    assert_eq!(detect_delimiter("a;b;c\n1,5;2,5;3,5\n"), b';');
    assert_eq!(detect_delimiter("a\tb\n1, 2\t3\n"), b'\t');
    assert_eq!(detect_delimiter("a|b|c\n1|2|3"), b'|');
    // Commas inside quotes do not count.
    assert_eq!(detect_delimiter("name;note\nx;\"a, b, c\"\ny;\"d, e, f\"\n"), b';');
    assert_eq!(detect_delimiter("one\ntwo\n"), b',');
    assert_eq!(detect_delimiter(""), b',');
    // The row the limit cuts is left out.
    let long = "a;b\n".repeat(20_000);
    assert_eq!(detect_delimiter(&long), b';');
}

#[test]
fn quotes_line_breaks_and_bom() {
    let t = table("\u{feff}id,note\r\n1,\"two\r\nlines, \"\"quoted\"\"\"\r\n\r\n2,\"\"\r\n");
    assert_eq!(rows(&t), [vec!["id", "note"], vec!["1", "two\r\nlines, \"quoted\""], vec!["2", ""]]);
    assert_eq!((t.len(), t.columns()), (3, 2));
}

#[test]
fn uneven_and_empty() {
    let t = table("a,b,c\n1\n1,2,3,4\n,\n");
    assert_eq!(rows(&t), [vec!["a", "b", "c"], vec!["1"], vec!["1", "2", "3", "4"], vec!["", ""]]);
    assert_eq!(t.columns(), 4);
    let t = table("");
    assert!(t.is_empty() && t.columns() == 0 && t.fields(0).next().is_none());
    // No line break at the end.
    assert_eq!(rows(&table("a,b\n1,")), [["a", "b"], ["1", ""]]);
}

#[test]
fn stray_quotes_stay_in_their_field() {
    let t = table("size,name\n6\" pipe,x\n\"8\" pipe,y\n\"open,z\n9,w\n");
    assert_eq!(rows(&t), [["size", "name"], ["6\" pipe", "x"], ["\"8\" pipe", "y"], ["\"open", "z"], ["9", "w"]]);
}

#[test]
fn too_many_columns_stay_in_the_last_one() {
    let line = "x,".repeat(MAX_COLUMNS + 5);
    let t = Table::parse(format!("{line}\nnext\n").into(), b',').unwrap();
    let fields: Vec<_> = t.fields(0).collect();
    assert_eq!((fields.len(), t.columns()), (MAX_COLUMNS, MAX_COLUMNS));
    assert_eq!(t.value(fields[MAX_COLUMNS - 1]), "x,".repeat(6));
}

#[test]
fn previews_are_short() {
    let t = table(&format!("\"{}\",b\n", "é\"\"".repeat(1000)));
    let f = t.fields(0).next().unwrap();
    assert_eq!(t.preview(f, 5), "é\"é\"é");
    assert_eq!(t.preview(t.fields(0).nth(1).unwrap(), 5), "b");
}

#[test]
fn numbers() {
    for (s, n) in [("12", 12.), (" -3.5e2 ", -350.), ("+.5", 0.5), ("1,234.5", 1234.5), ("1,234,567", 1234567.), ("3,25", 3.25), ("0,125", 0.125)] {
        assert_eq!(number(s), Some(n), "{s}");
    }
    for s in ["", "-", "nan", "inf", "12a", "1,2,3", "1,23.5", "2026-12-22", "a1"] {
        assert_eq!(number(s), None, "{s}");
    }
}

#[test]
fn sorts_numbers_as_numbers() {
    let t = table("n,name\n10,b\n9,B\n,none\nx,a\n-1,c\n9,A\n");
    let sort = |column, ascending| order(&t, Arrange { header: true, sort: Some(Sort { column, ascending }), ..Default::default() });
    assert_eq!(sort(0, true), ["-1", "9", "9", "10", "x", ""]);
    // Empty values stay last.
    assert_eq!(sort(0, false), ["x", "10", "9", "9", "-1", ""]);
    assert_eq!(sort(1, true), ["9", "x", "9", "10", "-1", ""], "A, a, B, b, c, none");
}

#[test]
fn filters_in_any_case() {
    let t = table("name,city\nAnna,Lviv\nBob,Kyiv\n\"Q\"\"x\",Žilina\n");
    let find = |f: &str| order(&t, Arrange { header: true, filter: f.into(), sort: None });
    assert_eq!(find("LV"), ["Anna"]);
    assert_eq!(find("žil"), ["Q\"x"]);
    assert_eq!(find("q\"X"), ["Q\"x"]);
    // Not across two fields, and not in the header.
    assert!(find("anna,").is_empty() && find("city").is_empty());
    assert_eq!(t.arrange(&Arrange { header: true, ..Default::default() }), None);
}

/// Spans from any place are those of a scan from the start, and agree with the table.
#[test]
fn columns_of_random_text() {
    let mut random = Random(7);
    for round in 0..300 {
        let text = random.text(&["\"", "\"\"", ",", "\n", "a", "é", " ", "\r\n", "\",\"", "bc"], 60);
        let all = ColumnSync::default().spans(&text, b',', 0..text.len());
        for (r, _) in &all {
            assert!(text.get(r.clone()).is_some(), "{round}: {text:?}");
        }
        let t = Table::parse(text.as_str().into(), b',').unwrap();
        let fields: usize = (0..t.len()).map(|r| t.fields(r).filter(|f| !t.value(*f).is_empty()).count()).sum();
        let shown = all.iter().filter(|(r, _)| !matches!(text[r.clone()].trim_end_matches('\r'), "" | "\"\"")).count();
        assert_eq!(fields, shown, "{round}: {text:?}");
        let at = random.below(text.len());
        let part = ColumnSync::default().spans(&text, b',', at..text.len());
        assert!(all.ends_with(&part), "{round}: {text:?} from {at}");
        if let Some((_, column)) = all.iter().find(|(r, _)| r.contains(&at)) {
            assert_eq!(ColumnSync::default().column_at(&text, b',', at), Some(*column), "{round}: {text:?} at {at}");
        }
    }
}

#[test]
fn columns_far_into_a_big_text() {
    let row = "1,\"two\nlines\",three\n";
    let mut text = row.repeat(200_000);
    let end = text.len();
    let mut sync = ColumnSync::default();
    let from = end - row.len() * 3;
    assert!(sync.is_far(&(from..end)));
    sync.adopt(scan(&text, b','));
    assert!(!sync.is_far(&(from..end)));
    let columns = |s: &mut ColumnSync, t: &str, r: Range<usize>| s.spans(t, b',', r).iter().map(|x| x.1).collect::<Vec<_>>();
    assert_eq!(columns(&mut sync, &text, from..end), [0, 1, 2, 0, 1, 2, 0, 1, 2]);
    // A field added at the start of a row in the middle: later points go, earlier ones stay.
    let at = row.len() * 100_000;
    text.insert_str(at, "0,");
    sync.changed_from(at);
    let points = sync.points.len();
    assert!(points > 10);
    assert_eq!(columns(&mut sync, &text, at..at + row.len()), [0, 1, 2, 3]);
}

/// Quotes that never close are looked at once, not once per field.
#[test]
fn stray_quotes_are_linear() {
    let text = "\"a\"b,".repeat(400_000);
    let started = std::time::Instant::now();
    let t = Table::parse(text.as_str().into(), b',').unwrap();
    assert_eq!(t.len(), 1);
    let pairs = format!("\"{}", "\"\",".repeat(400_000));
    assert_eq!(Table::parse(pairs.as_str().into(), b',').unwrap().len(), 1);
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn headers_and_names() {
    let t = |s: &str| Table::parse(s.into(), b',').unwrap();
    assert!(t("id,city\n1,Rome").has_header());
    assert!(!t("1,Rome\n2,Oslo").has_header());
    assert!(!t("id,city").has_header(), "one row is data");
    assert!(!t("").has_header() && !t(",,\n1,2,3").has_header());
    let name = |s: &str, c| column_name(s, b',', c, 5);
    let text = "\u{feff}\n\nid,\"a \"\"b\"\" c\",  last name\r\n1,2,3";
    assert_eq!(name(text, 0).as_deref(), Some("id"));
    assert_eq!(name(text, 1).as_deref(), Some("a \"b\""));
    assert_eq!(name(text, 2).as_deref(), Some("last "));
    assert_eq!(name(text, 3), None);
    assert_eq!(name("1,x\n", 1), None, "a row of data has no names");
    assert_eq!(name("", 0), None);
}

#[test]
fn copied_for_a_spreadsheet() {
    let t = Table::parse("a,\"x\ty\",\"q\"\"r\"\nb".into(), b',').unwrap();
    assert_eq!(t.tsv(&[0, 1], 0..3), "a\t\"x\ty\"\t\"q\"\"r\"\nb\t\t");
    assert_eq!(t.tsv(&[0], 2..3), "q\"r");
}
