use super::*;
use markdown::{BlockKind, Piece, Rich, Style};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use zip::write::SimpleFileOptions;

/// A folder of the test's own, removed at its end.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("litebrisk-office-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn zip(&self, name: &str, parts: &[(&str, &[u8])]) -> PathBuf {
        let path = self.0.join(name);
        let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (n, b) in parts {
            z.start_file(*n, SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap();
        path
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn names() -> Names {
    Names { slide: "Slide {n}".into(), hidden_slide: "Slide {n} (hidden)".into(), notes: "Notes:".into() }
}

fn rich(r: &Rich) -> String {
    let mut cuts: Vec<(usize, String)> = Vec::new();
    for (s, style) in &r.spans {
        let (a, b) = match style {
            Style::Bold => ("*".to_string(), "*"),
            Style::Italic => ("_".to_string(), "_"),
            Style::Strike => ("~".to_string(), "~"),
            Style::Code => ("`".to_string(), "`"),
            Style::Link(u) => (format!("<{u}:"), ">"),
            Style::Place(_) => unreachable!("only a template's preview has it"),
        };
        cuts.push((s.start, a));
        cuts.push((s.end, b.to_string()));
    }
    cuts.sort_by_key(|(i, _)| *i);
    let (mut out, mut at) = (String::new(), 0);
    for (i, m) in cuts {
        out.push_str(&r.text[at..i]);
        out.push_str(&m);
        at = i;
    }
    out + &r.text[at..]
}

fn show(blocks: &[markdown::Block], indent: usize, out: &mut Vec<String>) {
    let cells = |r: &[Rich]| r.iter().map(rich).collect::<Vec<_>>().join("|");
    for b in blocks {
        let pad = " ".repeat(indent);
        match &b.kind {
            BlockKind::Heading { level, text, .. } => out.push(format!("{pad}h{level} {}", rich(text))),
            BlockKind::Paragraph(p) => out.push(
                pad + &p
                    .iter()
                    .map(|p| match p {
                        Piece::Text(r) => rich(r),
                        Piece::Image(i) => format!("[{}={}]", i.alt, i.src),
                    })
                    .collect::<String>(),
            ),
            BlockKind::List { start, items } => {
                for i in items {
                    let at = out.len();
                    show(&i.blocks, indent + 2, out);
                    out[at] = format!("{pad}{} {}", if start.is_some() { '#' } else { '-' }, out[at].trim_start());
                }
            }
            BlockKind::Table { head, rows, .. } => {
                out.push(format!("{pad}[{}]", cells(head)));
                out.extend(rows.iter().map(|r| format!("{pad}{}", cells(r))));
            }
            k => out.push(format!("{k:?}")),
        }
    }
}

fn lines(t: &Text) -> Vec<String> {
    let mut out = Vec::new();
    show(&t.document.blocks, 0, &mut out);
    out
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

fn off() -> AtomicBool {
    AtomicBool::new(false)
}

fn xlsx(d: &Dir, name: &str, sheet: &str) -> PathBuf {
    d.zip(
        name,
        &[
            ("_rels/.rels", br#"<Relationships><Relationship Id="r1" Type="x/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
            (
                "xl/workbook.xml",
                br#"<?xml version="1.0"?><workbook xmlns:r="r"><sheets><sheet name="A &amp; B" r:id="s1"/><sheet name="Chart" r:id="c1"/><sheet name="Two" r:id="s2"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                br#"<Relationships><Relationship Id="s1" Target="worksheets/sheet1.xml"/><Relationship Id="s2" Target="/xl/worksheets/sheet2.xml"/>
                <Relationship Id="c1" Target="chartsheets/sheet1.xml"/><Relationship Id="t" Target="sharedStrings.xml"/></Relationships>"#,
            ),
            ("xl/chartsheets/sheet1.xml", b"<chartsheet/>"),
            ("xl/sharedStrings.xml", "<sst><si><t>имя</t></si><si><r><t>two </t></r><r><t>\"runs\"</t></r><rPh><t>no</t></rPh></si><si/></sst>".as_bytes()),
            (
                "xl/styles.xml",
                br#"<styleSheet><numFmts><numFmt numFmtId="200" formatCode="0.0%"/></numFmts><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="200"/></cellXfs></styleSheet>"#,
            ),
            ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
            ("xl/worksheets/sheet2.xml", b"<worksheet><sheetData><row><c><v>1</v></c><c><v>2</v></c></row></sheetData></worksheet>"),
        ],
    )
}

#[test]
fn excel_sheets() {
    let d = Dir::new("xlsx");
    let p = xlsx(
        &d,
        "a.xlsx",
        r#"<worksheet><sheetData>
        <row r="2"><c r="A2" t="s"><v>0</v></c><c r="C2" t="s"><v>1</v></c><c r="D2" t="s"><v>99</v></c></row>
        <row r="4"><c r="A4" s="1"><v>46081</v></c><c r="B4" s="2"><f>1/8</f><v>0.125</v></c><c r="C4" t="b"><v>1</v></c><c t="inlineStr"><is><t>a	b
c</t></is></c><c t="e"><v>#DIV/0!</v></c><c s="1"><f>A1&amp;"x"</f></c></row>
        <row r="9"><c r="A9" s="1"/></row></sheetData></worksheet>"#,
    );
    assert_eq!(sheets(&p, &off()).unwrap(), ["A & B", "Two"], "a chart is no sheet of rows");
    let r = rows(&p, 0, 100, &off()).unwrap();
    assert_eq!(r.text, "\"\"\nимя\t\t\"two \"\"runs\"\"\"\n\"\"\n2026-02-28\t12.5%\tTRUE\t\"a\tb\nc\"\t#DIV/0!\t\"=A1&\"\"x\"\"\"\n", "a formula that nobody counted is shown itself");
    assert_eq!((r.rows, r.more), (4, false), "empty rows at the end are not there");
    let r = rows(&p, 0, 2, &off()).unwrap();
    assert_eq!((r.rows, r.more), (2, true));
    assert_eq!(rows(&p, 1, 100, &off()).unwrap().text, "1\t2\n");
    assert_eq!(rows(&p, 7, 100, &off()).unwrap(), SheetRows::default());
    assert_eq!(rows(&p, 0, 100, &AtomicBool::new(true)), Err(Error::Cancelled));
}

#[test]
fn hostile_sheets() {
    let d = Dir::new("hostile");
    // A row at the end of the sheet, a column far right, an entity bomb, a file cut short.
    let far = xlsx(&d, "far.xlsx", r#"<worksheet><row r="1048576"><c r="XFD1048576"><v>1</v></c><c r="B1048576"><v>2</v></c></row></worksheet>"#);
    let r = rows(&far, 0, 1000, &off()).unwrap();
    assert_eq!((r.rows, r.more), (1000, true));
    let bomb = xlsx(&d, "bomb.xlsx", "<!DOCTYPE x [<!ENTITY a \"aaaa\"><!ENTITY b \"&a;&a;\">]><worksheet><row><c t=\"str\"><v>&b;</v></c></row></worksheet>");
    assert_eq!(rows(&bomb, 0, 10, &off()).unwrap().text, "&b;\n");
    let cut = xlsx(&d, "cut.xlsx", "<worksheet><row><c><v>1</v></c></row><row><c><v>2");
    assert_eq!(rows(&cut, 0, 10, &off()).unwrap().rows, 1);
    // A cell of 40 MB is cut to what a cell may have.
    let big = format!("<worksheet><row><c t=\"str\"><v>{}</v></c></row></worksheet>", "x".repeat(40 << 20));
    let big = xlsx(&d, "big.xlsx", &big);
    assert_eq!(rows(&big, 0, 10, &off()).unwrap().text.len(), 32_768);

    assert!(matches!(sheets(&d.file("text.xlsx", b"hello"), &off()), Err(Error::Broken(_))));
    assert!(matches!(sheets(&d.file("empty.xlsx", b""), &off()), Err(Error::Broken(_))));
    assert!(matches!(sheets(&d.zip("none.xlsx", &[("a", b"b")]), &off()), Err(Error::Broken(_))));
    assert_eq!(sheets(&d.file("locked.xlsx", b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1rest"), &off()), Err(Error::Password));
    assert!(matches!(sheets(&d.0.join("missing.xlsx"), &off()), Err(Error::Broken(_))));
}

#[test]
fn opendocument_sheets() {
    let d = Dir::new("ods");
    let content = r#"<office:document-content><office:body><office:spreadsheet><table:table table:name="Лист">
        <table:table-row><table:table-cell office:value-type="float"><office:annotation><text:p>note</text:p></office:annotation><text:p>1,5</text:p></table:table-cell>
        <table:table-cell table:number-columns-repeated="2"><text:p>a<text:s text:c="2"/>b</text:p><text:p>c</text:p></table:table-cell></table:table-row>
        <table:table-row table:number-rows-repeated="3"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>
        <table:table-row table:number-rows-repeated="2"><table:covered-table-cell/><table:table-cell><text:p>x</text:p></table:table-cell></table:table-row>
        <table:table-row table:number-rows-repeated="1048000"><table:table-cell table:number-columns-repeated="16384"/></table:table-row></table:table>
        <table:table table:name="B"><table:table-row table:number-rows-repeated="1000000"><table:table-cell><text:p>y</text:p></table:table-cell></table:table-row></table:table>
        </office:spreadsheet></office:body></office:document-content>"#;
    let p = d.zip("a.ods", &[("content.xml", content.as_bytes())]);
    assert_eq!(sheets(&p, &off()).unwrap(), ["Лист", "B"]);
    let r = rows(&p, 0, 100, &off()).unwrap();
    assert_eq!(r.text, "1,5\t\"a  b\nc\"\t\"a  b\nc\"\n\"\"\n\"\"\n\"\"\n\tx\n\tx\n");
    assert!(!r.more);
    let r = rows(&p, 1, 100, &off()).unwrap();
    assert_eq!((r.rows, r.more), (100, true));
    let locked = d.zip("b.ods", &[("META-INF/manifest.xml", b"<m><encryption-data/></m>"), ("content.xml", b"x")]);
    assert_eq!(sheets(&locked, &off()), Err(Error::Password));
}

#[test]
fn word_documents() {
    let d = Dir::new("docx");
    let run = |t: &str| format!("<w:r><w:t>{t}</w:t></w:r>");
    let item = |level: u32, list: u32, t: &str| {
        format!("<w:p><w:pPr><w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{list}\"/></w:numPr></w:pPr>{}</w:p>", run(t))
    };
    let body = [
        format!("<w:p><w:pPr><w:pStyle w:val=\"Sub\"/></w:pPr>{}</w:p>", run("Head")),
        "<w:p><w:r><w:rPr><w:b/><w:i w:val=\"0\"/></w:rPr><w:t xml:space=\"preserve\">bold </w:t></w:r><w:del><w:r><w:delText>gone</w:delText></w:r></w:del>\
         <w:ins><w:r><w:t>new</w:t><w:br/><w:t>line</w:t></w:r></w:ins><w:hyperlink r:id=\"l1\"><w:r><w:t>link</w:t></w:r></w:hyperlink>\
         <w:r><w:footnoteReference w:id=\"2\"/></w:r></w:p>"
            .to_string(),
        item(0, 1, "one"),
        item(1, 2, "inner"),
        item(0, 1, "two"),
        "<w:p/>".to_string(),
        format!("<w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val=\"2\"/></w:tcPr><w:p>{}</w:p><w:p>{}</w:p></w:tc></w:tr><w:tr><w:tc><w:p>{}</w:p></w:tc></w:tr></w:tbl>", run("a"), run("b"), run("c")),
        "<w:p><w:r><mc:AlternateContent><mc:Choice><w:drawing><wp:inline><wp:docPr descr=\"Logo\"/><a:blip r:embed=\"p1\"/></wp:inline></w:drawing></mc:Choice>\
         <mc:Fallback><w:pict/></mc:Fallback></mc:AlternateContent></w:r></w:p>"
            .to_string(),
        format!("<w:p><w:r><w:pict><v:textbox><w:txbxContent><w:p>{}</w:p></w:txbxContent></v:textbox></w:pict></w:r></w:p>", run("boxed")),
        "<w:p><w:r><w:drawing><wp:inline><wp:docPr name=\"Remote\"/><a:blip r:link=\"x1\"/></wp:inline></w:drawing></w:r></w:p>".to_string(),
    ]
    .concat();
    let ns = "xmlns:w=\"w\" xmlns:r=\"r\" xmlns:mc=\"mc\" xmlns:wp=\"wp\" xmlns:a=\"a\" xmlns:v=\"v\"";
    let doc = format!("<w:document {ns}><w:body>{body}</w:body></w:document>");
    let parts: Vec<(&str, &[u8])> = vec![
        ("word/document.xml", doc.as_bytes()),
        (
            "word/_rels/document.xml.rels",
            br#"<R><R Id="l1" Target="https://e.org" TargetMode="External"/><R Id="p1" Target="media/i.png"/><R Id="x1" Target="http://evil/i.png" TargetMode="External"/></R>"#,
        ),
        ("word/media/i.png", PNG),
        (
            "word/styles.xml",
            br#"<w:styles xmlns:w="w"><w:style w:styleId="H2"><w:name w:val="heading 2"/></w:style><w:style w:styleId="Sub"><w:name w:val="x"/><w:basedOn w:val="H2"/></w:style>
            <w:style w:styleId="L1"><w:basedOn w:val="L2"/></w:style><w:style w:styleId="L2"><w:basedOn w:val="L1"/></w:style></w:styles>"#,
        ),
        (
            "word/numbering.xml",
            br#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="7"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum>
            <w:num w:numId="1"><w:abstractNumId w:val="7"/></w:num></w:numbering>"#,
        ),
        ("word/footnotes.xml", br#"<w:footnotes xmlns:w="w"><w:footnote w:id="2"><w:p><w:r><w:t>the note</w:t></w:r></w:p></w:footnote></w:footnotes>"#),
    ];
    let t = read(&d.zip("a.docx", &parts), &names()).unwrap();
    assert_eq!(
        lines(&t),
        [
            "h2 Head",
            "*bold *new\nline<https://e.org:link>[1]",
            "# one",
            "  - inner",
            "# two",
            "[a\nb|]",
            "c|",
            "[Logo=word/media/i.png]",
            "boxed",
            "[Remote=]",
            "[1] the note"
        ]
    );
    assert_eq!(t.pictures.len(), 1);
}

#[test]
fn hostile_documents() {
    let d = Dir::new("bad");
    let doc = |name: &str, xml: &str| read(&d.zip(name, &[("word/document.xml", xml.as_bytes())]), &names());
    assert!(matches!(doc("dtd.docx", "<!DOCTYPE d [<!ENTITY a \"x\">]><d><body><p>&a;</p></body></d>"), Err(Error::Broken(_))));
    assert_eq!(doc("deep.docx", &("<a>".repeat(100_000) + &"</a>".repeat(100_000))).unwrap_err(), Error::TooLarge);
    assert_eq!(doc("bomb.docx", &" ".repeat(60 << 20)).unwrap_err(), Error::TooLarge);
    assert!(matches!(doc("cut.docx", "<d><body><p>"), Err(Error::Broken(_))));
    assert!(matches!(doc("none.docx", "<d/>"), Err(Error::Broken(_))));
    assert_eq!(doc("empty.docx", "<d><body/></d>").unwrap(), Text::default());
}

#[test]
fn slides() {
    let d = Dir::new("pptx");
    let sp = |ph: &str, body: &str| format!("<p:sp><p:nvSpPr><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:txBody>{body}</p:txBody></p:sp>");
    let slide = format!(
        "<p:sld xmlns:p=\"p\" xmlns:a=\"a\" xmlns:r=\"r\"><p:cSld><p:spTree>{}{}{}<p:pic><p:nvPicPr><p:cNvPr id=\"1\" descr=\"Pic\"/></p:nvPicPr><p:blipFill><a:blip r:embed=\"i\"/></p:blipFill></p:pic>\
         <p:graphicFrame><a:tbl><a:tr><a:tc><a:txBody><a:p><a:r><a:t>1</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl></p:graphicFrame></p:spTree></p:cSld></p:sld>",
        sp("<p:ph type=\"title\"/>", "<a:p><a:r><a:t>Plan</a:t></a:r></a:p>"),
        sp(
            "<p:ph idx=\"1\"/>",
            "<a:p><a:r><a:rPr b=\"1\"/><a:t>first</a:t></a:r></a:p><a:p><a:pPr lvl=\"1\"/><a:r><a:t>deeper</a:t></a:r></a:p><a:p><a:pPr><a:buNone/></a:pPr><a:r><a:t>plain</a:t></a:r></a:p>"
        ),
        sp("<p:ph type=\"sldNum\"/>", "<a:p><a:r><a:t>7</a:t></a:r></a:p>"),
    );
    let notes = format!("<p:notes xmlns:p=\"p\" xmlns:a=\"a\"><p:spTree>{}</p:spTree></p:notes>", sp("<p:ph type=\"body\"/>", "<a:p><a:r><a:t>say hi</a:t></a:r></a:p>"));
    let p = d.zip(
        "a.pptx",
        &[
            ("ppt/presentation.xml", b"<p xmlns:r=\"r\"><sldIdLst><s r:id=\"a\"/><s r:id=\"b\"/><s r:id=\"zz\"/></sldIdLst></p>"),
            ("ppt/_rels/presentation.xml.rels", br#"<R><R Id="a" Target="slides/slide1.xml"/><R Id="b" Target="slides/slide2.xml"/></R>"#),
            ("ppt/slides/slide1.xml", slide.as_bytes()),
            ("ppt/slides/_rels/slide1.xml.rels", br#"<R><R Id="i" Target="../media/x.png"/><R Id="n" Target="../notesSlides/notesSlide1.xml"/></R>"#),
            ("ppt/slides/slide2.xml", b"<sld show=\"0\"/>"),
            ("ppt/notesSlides/notesSlide1.xml", notes.as_bytes()),
            ("ppt/media/x.png", PNG),
        ],
    );
    let t = read(&p, &names()).unwrap();
    assert_eq!(lines(&t), ["h2 Slide 1. Plan", "- *first*", "  - deeper", "plain", "[Pic=ppt/media/x.png]", "[1]", "*Notes: *say hi", "h2 Slide 2 (hidden)"]);
}

#[test]
fn opendocument_text_and_slides() {
    let d = Dir::new("odt");
    let ns = "xmlns:o=\"o\" xmlns:t=\"t\" xmlns:s=\"s\" xmlns:f=\"f\" xmlns:d=\"d\" xmlns:x=\"x\" xmlns:b=\"b\" xmlns:p=\"p\"";
    let styles = "<o:automatic-styles><s:style s:name=\"T1\"><s:text-properties f:font-weight=\"bold\"/></s:style><t:list-style s:name=\"L1\"><t:list-level-style-number t:level=\"1\" s:num-format=\"1\"/></t:list-style></o:automatic-styles>";
    let text = format!(
        "<o:c {ns}>{styles}<o:body><o:text><t:h t:outline-level=\"2\">Head</t:h><t:p>a <t:span t:style-name=\"T1\">b</t:span><t:s t:c=\"3\"/>c <t:a x:href=\"https://e.org\">l</t:a>\
         <t:note><t:note-citation>1</t:note-citation><t:note-body><t:p>note</t:p></t:note-body></t:note></t:p>\
         <t:list t:style-name=\"L1\"><t:list-item><t:p>one</t:p><t:list><t:list-item><t:p>in</t:p></t:list-item></t:list></t:list-item><t:list-item><t:p>two</t:p><t:p>more</t:p></t:list-item></t:list>\
         <b:table><b:table-row><b:table-cell><t:p>x</t:p></b:table-cell><b:covered-table-cell/></b:table-row></b:table>\
         <t:p><d:frame d:name=\"F\"><d:image x:href=\"Pictures/a.png\"/></d:frame></t:p><t:p><d:frame d:name=\"Web\"><d:image x:href=\"http://evil/a.png\"/></d:frame></t:p></o:text></o:body></o:c>"
    );
    let t = read(&d.zip("a.odt", &[("content.xml", text.as_bytes()), ("Pictures/a.png", PNG)]), &names()).unwrap();
    assert_eq!(
        lines(&t),
        ["h2 Head", "a *b*   c <https://e.org:l>[1]", "# one", "  - in", "# two", "  more", "[x|]", "[F=Pictures/a.png]", "[Web=]", "[1] note"]
    );
    let slides = format!(
        "<o:c {ns}><o:body><o:presentation><d:page><d:frame p:class=\"title\"><d:text-box><t:p>T</t:p></d:text-box></d:frame><d:frame><d:text-box><t:p>body</t:p></d:text-box></d:frame>\
         <p:notes><d:frame p:class=\"notes\"><d:text-box><t:p>n</t:p></d:text-box></d:frame></p:notes></d:page></o:presentation></o:body></o:c>"
    );
    let t = read(&d.zip("a.odp", &[("content.xml", slides.as_bytes())]), &names()).unwrap();
    assert_eq!(lines(&t), ["h2 Slide 1. T", "body", "*Notes: *n"]);
}

#[test]
fn rich_text() {
    // From memory: virus scanners refuse to open files with such broken text.
    let of = |s: &[u8]| lines(&crate::rtf::parse(s).unwrap());
    let head = br"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0\fcharset0 Arial;}{\f1\fcharset204 Arial;}}{\stylesheet{\s0 Normal;}{\s1 heading 1;}}{\info{\title hidden}}{\*\generator X;}";
    let with = |s: &[u8]| of(&[head.as_slice(), s, b"}"].concat());
    assert_eq!(with(br"\pard\s1 Title\par\pard a {\b bold} \'e9 {\f1\'cf\'f0\'e8}\u1090?\uc0\u-10179\u-8704 x\line y\par"), ["h1 Title", "a *bold* é Приt😀x\ny".replace('t', "т").as_str()]);
    assert_eq!(
        with(br#"\pard{\listtext\'b7\tab}\ls1\ilvl0 one\par{\listtext 1.\tab}\ls2\ilvl1 two\par\pard {\field{\*\fldinst{HYPERLINK "https://e.org" \\o "t"}}{\fldrslt{link}}} after\par"#),
        ["- one", "  # two", "<https://e.org:link> after"]
    );
    assert_eq!(
        with(br"\trowd\pard\intbl a\cell b\par c\cell\row\pard\intbl 1\cell 2\cell\row\pard after\par{\pict\pngblip 89504e470d0a}\par{\pict\wmetafile8 0102}"),
        ["[a|b\nc]", "1|2", "after", "[=picture 1]"]
    );
    // Broken ones end.
    for s in [&br"{\rtf1"[..], br"{\rtf1}}}}x", br"{\rtf1\'", br"{\rtf1\bin99999999 x", br"{\rtf1\u-10179", br"{\rtf1\", br"{\rtf1 {\*\fldinst"] {
        of(s);
    }
    let deep = [&br"{\rtf1 "[..], "{".repeat(100_000).as_bytes(), b"x"].concat();
    assert_eq!(of(&deep), ["x"]);
    assert!(matches!(crate::rtf::parse(b"plain"), Err(Error::Broken(_))));
}

#[test]
fn kinds() {
    let k = |n: &str| kind(Path::new(n));
    assert_eq!(k("a.XLSX"), Some(Kind::Sheets));
    assert_eq!(k("a.docx"), Some(Kind::Text));
    for n in ["a.xls", "a.doc", "a.ppt", "a.pdf", "xlsx", "a.csv"] {
        assert_eq!(k(n), None, "{n}");
    }
}
