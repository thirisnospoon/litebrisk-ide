use super::*;
use scene::pt;

/// Seven pixels a character at size 14.
fn measure(s: &str, size: f32, bold: bool) -> f32 {
    s.chars().count() as f32 * size * if bold { 0.55 } else { 0.5 }
}

fn draw(s: &str) -> Diagram {
    let d = render(s, &measure).unwrap_or_else(|e| panic!("{e:?} in {s}"));
    check(&d, s);
    d
}

fn error(s: &str) -> Error {
    render(s, &measure).expect_err(s)
}

/// Every shape is finite and in the picture.
fn check(d: &Diagram, s: &str) {
    assert!(d.width.is_finite() && d.height.is_finite() && d.width > 0. && d.height > 0., "{s}");
    let mut points = Vec::new();
    for shape in &d.shapes {
        match shape {
            Shape::Rect { rect, .. } => points.extend([pt(rect.x, rect.y), pt(rect.right(), rect.bottom())]),
            Shape::Text { at, align, text, size, bold, .. } => {
                let w = measure(text, *size, *bold);
                let x = if *align == Align::Center { at.x - w / 2. } else { at.x };
                points.extend([pt(x, at.y), pt(x + w, at.y)]);
            }
            Shape::Path { path, .. } => {
                for seg in path {
                    match seg {
                        Segment::Move(p) | Segment::Line(p) | Segment::Curve(_, _, p) => points.push(*p),
                        Segment::Close => {}
                    }
                }
            }
        }
    }
    for p in points {
        assert!(p.x >= -1. && p.y >= -1. && p.x <= d.width + 1. && p.y <= d.height + 1., "{p:?} outside {}x{} in {s}", d.width, d.height);
    }
}

fn text_at(d: &Diagram, what: &str) -> Point {
    let find = |s: &Shape| match s {
        Shape::Text { at, text, .. } if text == what => Some(*at),
        _ => None,
    };
    d.shapes.iter().find_map(find).unwrap_or_else(|| panic!("no text {what:?}"))
}

/// The groups' boxes, not the patches of their color behind texts.
fn frames(d: &Diagram) -> Vec<Rect> {
    let find = |s: &Shape| match s {
        Shape::Rect { rect, fill: Some(Ink::GroupFill), stroke: Some(_), .. } => Some(*rect),
        _ => None,
    };
    d.shapes.iter().filter_map(find).collect()
}

fn has_text(d: &Diagram, what: &str) -> bool {
    d.shapes.iter().any(|s| matches!(s, Shape::Text { text, .. } if text == what))
}

fn rects(d: &Diagram, ink: Ink) -> Vec<Rect> {
    let find = |s: &Shape| match s {
        Shape::Rect { rect, fill: Some(f), .. } if *f == ink => Some(*rect),
        _ => None,
    };
    d.shapes.iter().filter_map(find).collect()
}

/// Filled arrow heads.
fn arrows(d: &Diagram) -> usize {
    d.shapes.iter().filter(|s| matches!(s, Shape::Path { fill: Some(Ink::Line), .. })).count()
}

fn overlap(a: Rect, b: Rect) -> bool {
    a.x < b.right() - 0.5 && b.x < a.right() - 0.5 && a.y < b.bottom() - 0.5 && b.y < a.bottom() - 0.5
}

#[test]
fn directions() {
    let at = |dir: &str| {
        let d = draw(&format!("graph {dir}\n A --> B"));
        (text_at(&d, "A"), text_at(&d, "B"))
    };
    let (a, b) = at("TD");
    assert!(a.y < b.y && (a.x - b.x).abs() < 0.5);
    let (a, b) = at("BT");
    assert!(a.y > b.y);
    let (a, b) = at("LR");
    assert!(a.x < b.x && (a.y - b.y).abs() < 0.5);
    let (a, b) = at("RL;");
    assert!(a.x > b.x);
    assert_eq!(error("graph XX\nA"), Error::Line(1));
}

#[test]
fn node_forms_and_texts() {
    let d = draw(
        "flowchart LR\n a[Box] --> b(Round) --> c([Stadium]) --> d[[Sub]] --> e[(Data)]\n f((Circle)) --> g(((Double))) --> h>Flag] --> i{Choice} --> j{{Hex}}\n \
         k[/Lean/] --> l[\\Back\\] --> m[/Trap\\] --> n[\\Down/]:::big --> o[\"a (quoted) [text]; <b>x</b> #quot;y#quot;\"]\n p[one<br/>two]\n my-node.v1 --> end-of",
    );
    for t in ["Box", "Round", "Stadium", "Sub", "Data", "Circle", "Double", "Flag", "Choice", "Hex", "Lean", "Back", "Trap", "Down", "one", "two", "my-node.v1", "end-of"] {
        assert!(has_text(&d, t), "{t}");
    }
    assert!(has_text(&d, "a (quoted) [text]; x \"y\""));
}

#[test]
fn links() {
    let d = draw("graph TD\n A-->B\n B---C\n C-- yes -->D\n D-->|no|E\n E-.->F\n F-. dots .->G\n G==>H\n H== thick ==>I\n I --o J\n J --x K\n K<-->L\n L ----> M\n M~~~N");
    for t in ["yes", "no", "dots", "thick"] {
        assert!(has_text(&d, t), "{t}");
    }
    assert_eq!(arrows(&d), 10, "--- and ~~~ have none, <--> has two");
    let dashed = d.shapes.iter().filter(|s| matches!(s, Shape::Path { stroke: Some(s), .. } if s.dashed)).count();
    assert_eq!(dashed, 2);
    let y = |t| text_at(&d, t).y;
    assert!(y("M") - y("L") > 1.9 * (y("B") - y("A")), "a longer arrow");
    let d = draw("graph LR; A & B --> C & D");
    assert_eq!(arrows(&d), 4);
}

#[test]
fn nothing_overlaps() {
    let d = draw(
        "graph TD\n subgraph one [First]\n a1 --> a2 --> a3\n subgraph inner\n x --> y\n end\n a1 --> x\n end\n subgraph two\n b1 --> b2\n end\n \
         a1 --> b2\n b1 --> a3\n c --> a1 & b1 & e\n one --> two\n e -->|back| c\n y --> b2\n z",
    );
    let nodes = rects(&d, Ink::NodeFill);
    assert_eq!(nodes.len(), 10);
    for (i, a) in nodes.iter().enumerate() {
        assert!(nodes[i + 1..].iter().all(|b| !overlap(*a, *b)));
    }
    // The groups come in the order of the source: one, inner, two.
    let groups = frames(&d);
    assert_eq!(groups.len(), 3);
    assert!(!overlap(groups[0], groups[2]) && !overlap(groups[1], groups[2]));
    let inside = |g: Rect| nodes.iter().filter(|n| overlap(g, **n)).count();
    assert_eq!([inside(groups[0]), inside(groups[1]), inside(groups[2])], [5, 2, 2]);
    assert!(groups[0].contains(pt(groups[1].x, groups[1].y)) && groups[0].contains(pt(groups[1].right(), groups[1].bottom())));
}

#[test]
fn tree_is_straight_and_symmetric() {
    let d = draw("graph TD\n A --> B\n A --> C\n B --> D\n C --> D");
    let x = |t| text_at(&d, t).x;
    assert!((x("A") - (x("B") + x("C")) / 2.).abs() < 1.);
    assert!((x("A") - x("D")).abs() < 1.);
}

#[test]
fn loops_and_cycles() {
    let d = draw("graph LR\n A --> A\n A -->|self| A\n A --> B --> C --> A\n B --> A");
    assert_eq!(arrows(&d), 6);
    assert!(has_text(&d, "self"));
}

#[test]
fn what_is_skipped() {
    let d = draw(
        "---\ntitle: The title\n---\n%%{init: {'theme': 'dark'}}%%\n%% comment\ngraph TD\n A[One] --> B\n",
    );
    assert!(text_at(&d, "The title").y < text_at(&d, "One").y);
    let d = draw("graph TD\n A --> B\n click A \"https://example.com\"\n classDef x fill:#f00;\n class A x\n style B fill:#0f0\n linkStyle 0 stroke:red");
    assert!(!d.shapes.iter().any(|s| matches!(s, Shape::Text { text, .. } if text.contains("example"))));
}

#[test]
fn refused() {
    assert_eq!(error(""), Error::Empty);
    assert_eq!(error("\n%% only\n"), Error::Empty);
    assert_eq!(error("gantt\n title x"), Error::Kind("gantt".into()));
    assert_eq!(error("graph TD\n A --> B\n A -> B"), Error::Line(3));
    assert_eq!(error("graph TD\n A[open"), Error::Line(2));
    assert_eq!(error("graph TD\n A[one] B"), Error::Line(2));
    assert_eq!(error("graph TD\n A@{ shape: cloud }"), Error::Line(2));
    assert_eq!(error("graph TD\n end"), Error::Line(2));
    assert!(matches!(error("graph TD\n subgraph x\n A"), Error::Line(_)));
    assert!(matches!(error("graph TD\n subgraph x\n A\n end\n x --> A"), Error::Line(_)), "a group to its own node");
    assert_eq!(error(&"x".repeat(MAX_SOURCE + 1)), Error::TooBig);
    let many: String = (0..MAX_NODES + 1).map(|i| format!("n{i}\n")).collect();
    assert_eq!(error(&format!("graph TD\n{many}")), Error::TooBig);
    let all = (0..40).map(|i| format!("n{i}")).collect::<Vec<_>>().join(" & ");
    assert_eq!(error(&format!("graph TD\n{all} --> {all}")), Error::TooBig);
    let deep = "subgraph a\n".repeat(MAX_DEPTH + 1);
    assert_eq!(error(&format!("graph TD\n{deep}")), Error::TooBig);
    assert_eq!(error("sequenceDiagram\n A->>B: x\n box Blue\n end"), Error::Line(3));
    assert_eq!(error("sequenceDiagram\n loop x\n A->>B: x"), Error::Line(3));
    assert_eq!(error("sequenceDiagram\n A->>B: x\n deactivate B"), Error::Line(3));
    let d = draw("stateDiagram-v2\n a --> b\n note right of a : hi\n note left of b\n two\n lines\n end note\n b --> c");
    assert_eq!(rects(&d, Ink::NoteFill).len(), 2);
    assert!(has_text(&d, "hi") && has_text(&d, "two") && has_text(&d, "lines"));
    assert_eq!(error("stateDiagram-v2\n a --> b\n note right of a\n no end"), Error::Line(3));
    assert_eq!(error("stateDiagram-v2\n a --> b\n note over a : hi"), Error::Line(3));
    assert_eq!(error("pie\n \"a\" : -1"), Error::Line(2));
}

#[test]
fn sequence() {
    let d = draw(
        "sequenceDiagram\n autonumber\n participant A as Alice\n actor B as Bob\n A->>+B: Hello\n B-->>-A: Hi there, a rather long answer#59; ok\n \
         Note over A,B: Both\n Note right of B: Alone\n loop Every minute\n A-)B: ping\n alt good\n B->>B: think\n else bad\n B--xA: lost\n end\n end\n C<<->>A: new",
    );
    assert!(text_at(&d, "Alice").x < text_at(&d, "Bob").x && text_at(&d, "Bob").x < text_at(&d, "C").x);
    assert!(text_at(&d, "Hello").y < text_at(&d, "Both").y);
    for t in ["loop", "Every minute", "alt", "good", "bad", "think", "lost", "1", "6"] {
        assert!(has_text(&d, t), "{t}");
    }
    assert_eq!(frames(&d).iter().filter(|r| r.h > 60.).count(), 2, "loop and alt");
}

#[test]
fn pie() {
    let d = draw("pie showData title Pets\n \"Dogs\" : 75\n \"Cats\" : 25");
    for t in ["Pets", "Dogs [75]", "Cats [25]", "75%", "25%"] {
        assert!(has_text(&d, t), "{t}");
    }
    let d = draw("pie\n \"All\" : 3");
    assert!(has_text(&d, "100%"));
}

#[test]
fn states() {
    let d = draw(
        "stateDiagram-v2\n [*] --> Idle\n Idle --> Busy : start\n state Busy {\n [*] --> Step\n Step --> [*]\n }\n Busy --> [*]\n state \"Long name\" as L\n \
         state c <<choice>>\n Idle --> c\n c --> L : if so\n Idle : Waits",
    );
    for t in ["Waits", "Busy", "Step", "Long name", "start", "if so"] {
        assert!(has_text(&d, t), "{t}");
    }
    assert_eq!(frames(&d).len(), 1);
}

/// Random statements from pieces of the syntax: an error or a sound picture, never a panic,
/// and never slow.
#[test]
fn random_sources() {
    const PIECES: &[&str] = &[
        "A", "B", "C", "D", "é1", "x-y", " --> ", " --- ", "-.->", "==>", "-- t -->", "|l|", "[a b]", "(r)", "((c))", "{d}", "{{h}}", "[/s/]", ">f]", "[\"q\n;\"]", "\n", "\n", ";", " & ", "subgraph s\n",
        "subgraph t [T]\n", "end\n", "[*]", " : text", "state S {\n", "}\n", "->>", "-->>+", "-)", "loop l\n", "alt a\n", "else b\n", "Note over A,B: n\n", "activate A\n", "deactivate A\n", "\"p\" : 3\n",
        "<br>", "#35;", "%%", "---", "\\n", "\u{0}", "ß\u{301}", "&", "<", "o--o", "x--x", "~~~",
    ];
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let mut drawn = 0;
    for round in 0..30_000 {
        let mut s = ["graph TD\n", "graph LR\n", "graph BT\n", "stateDiagram-v2\n", "sequenceDiagram\n", "pie\n"][round % 6].to_string();
        for _ in 0..next(14) {
            s.push_str(PIECES[next(PIECES.len())]);
        }
        if let Ok(d) = render(&s, &measure) {
            check(&d, &s);
            drawn += 1;
        }
    }
    assert!(drawn > 1000, "{drawn}");
}

/// Random graphs with groups: boxes never overlap.
#[test]
fn random_graphs() {
    let mut seed = 77u64;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 33) % n as u64) as usize
    };
    for round in 0..400 {
        let nodes = 2 + next(16);
        let mut s = format!("graph {}\n", ["TD", "LR", "BT", "RL"][round % 4]);
        for g in 0..next(4) {
            s += &format!("subgraph g{g} [Group {g}]\n");
            for _ in 0..1 + next(4) {
                s += &format!("n{}\n", next(nodes));
            }
            if g % 2 == 0 {
                s += "end\n";
            }
        }
        while s.matches("subgraph").count() > s.matches("end\n").count() {
            s += "end\n";
        }
        for _ in 0..next(nodes * 2) {
            s += &format!("n{} -->{} n{}\n", next(nodes), ["", "|text|"][next(2)], next(nodes));
        }
        let d = draw(&s);
        let boxes = rects(&d, Ink::NodeFill);
        for (i, a) in boxes.iter().enumerate() {
            assert!(boxes[i + 1..].iter().all(|b| !overlap(*a, *b)), "{s}");
        }
        for (i, a) in frames(&d).iter().enumerate() {
            for b in &frames(&d)[i + 1..] {
                let within = a.contains(pt(b.x, b.y)) && a.contains(pt(b.right(), b.bottom()));
                assert!(within || !overlap(*a, *b), "{s}");
            }
        }
    }
}

/// The largest graphs that are allowed stay well under a second in a debug build.
/// An edge that leaves a group next to one that goes back must not stretch the drawing.
#[test]
fn groups_stay_near_their_neighbours() {
    let d = draw("graph LR\nA -->|places| B --> C{In stock}\nC -->|yes| D\nC -->|no| E\nsubgraph billing\nD --> F\nF -->|declined| G((Retry))\nG -.-> F\nend\nF ==> H\nE --> A");
    assert!(d.height < 400., "{}x{}", d.width, d.height);
    let d = draw("graph TD\nA --> B & C\nB --> D & E\nC --> F & G");
    let x = |n| text_at(&d, n).x;
    assert!((x("A") - (x("D") + x("G")) / 2.).abs() < 3., "a tree stands on its middle");
}

#[test]
fn big_graphs_are_bounded() {
    let start = std::time::Instant::now();
    let mut s = String::from("graph TD\n");
    for i in 0..MAX_EDGES {
        s += &format!("n{} --> n{}\n", i * 7919 % MAX_NODES, i * 104729 % 499);
    }
    let _ = render(&s, &measure);
    let chain = (0..MAX_NODES).map(|i| format!("n{i}")).collect::<Vec<_>>().join(" --> ");
    draw(&format!("graph LR\n{chain}"));
    let _ = render(&format!("graph LR\n{chain}\n{}", (0..400).map(|i| format!("n0 --> n{i}\n")).collect::<String>()), &measure);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}
