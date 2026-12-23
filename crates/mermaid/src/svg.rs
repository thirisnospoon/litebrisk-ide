//! A [`Diagram`] as an SVG file.

use crate::{Align, Diagram, Ink, Point, Segment, Shape, Stroke};
use std::fmt::Write;

/// `d` as SVG, `scale` times as big. `color` gives each role its CSS color, `font` is the
/// family of the texts.
pub fn svg(d: &Diagram, scale: f32, color: &dyn Fn(Ink) -> String, font: &str) -> String {
    let mut o = String::with_capacity(d.shapes.len() * 120 + 400);
    let _ = write!(
        o,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\" font-family=\"{}, sans-serif\">\n<rect width=\"100%\" height=\"100%\" fill=\"{}\"/>\n",
        num(d.width * scale),
        num(d.height * scale),
        num(d.width),
        num(d.height),
        escape(font),
        color(Ink::Paper)
    );
    let paint = |fill: &Option<Ink>, stroke: &Option<Stroke>| {
        let mut s = format!("fill=\"{}\"", fill.map_or("none".into(), color));
        if let Some(k) = stroke {
            let _ = write!(s, " stroke=\"{}\" stroke-width=\"{}\"", color(k.ink), num(k.width));
            if k.dashed {
                s.push_str(" stroke-dasharray=\"4 4\"");
            }
        }
        s
    };
    for s in &d.shapes {
        let _ = match s {
            Shape::Rect { rect, radius, fill, stroke } => {
                let r = radius.min(rect.w / 2.).min(rect.h / 2.);
                writeln!(o, "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{}\" {}/>", num(rect.x), num(rect.y), num(rect.w), num(rect.h), num(r), paint(fill, stroke))
            }
            Shape::Path { path, fill, stroke } => {
                let p = |p: &Point| format!("{} {}", num(p.x), num(p.y));
                let way: Vec<String> = path
                    .iter()
                    .map(|s| match s {
                        Segment::Move(a) => format!("M{}", p(a)),
                        Segment::Line(a) => format!("L{}", p(a)),
                        Segment::Curve(a, b, c) => format!("C{} {} {}", p(a), p(b), p(c)),
                        Segment::Close => "Z".into(),
                    })
                    .collect();
                writeln!(o, "<path d=\"{}\" {}/>", way.join(""), paint(fill, stroke))
            }
            Shape::Text { at, align, text, size, bold, ink } => {
                let anchor = if *align == Align::Center { " text-anchor=\"middle\"" } else { "" };
                let weight = if *bold { " font-weight=\"600\"" } else { "" };
                // The middle of the line, not its base, is at `at`; a third of the size is
                // about half the height of the letters.
                writeln!(o, "<text x=\"{}\" y=\"{}\" font-size=\"{}\" fill=\"{}\"{anchor}{weight}>{}</text>", num(at.x), num(at.y + size * 0.35), num(*size), color(*ink), escape(text))
            }
        };
    }
    o.push_str("</svg>\n");
    o
}

/// At most two digits after the point.
fn num(v: f32) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // Not allowed in XML at all.
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{boxes, BoxEdge, BoxGraph, BoxNode};

    #[test]
    fn writes_every_shape() {
        let node = |t: &str| BoxNode { title: t.into(), ..Default::default() };
        let g = BoxGraph { nodes: vec![node("a<b>&\"c\"\u{1}"), node("Привіт")], groups: vec![], edges: vec![BoxEdge { from: 0, to: 1, dotted: true, ..Default::default() }] };
        let d = boxes(&g, &|t, s, _| t.len() as f32 * s * 0.5).unwrap().diagram();
        let s = svg(&d, 2., &|_| "#123456".into(), "Inter");
        assert!(s.starts_with("<svg ") && s.ends_with("</svg>\n"));
        assert!(s.contains("a&lt;b&gt;&amp;&quot;c&quot; <") && s.contains(">Привіт<") && s.contains("stroke-dasharray"));
        assert!(s.contains(&format!("width=\"{}\"", num(d.width * 2.))));
        assert_eq!(s.matches("<text").count(), 2);
        assert_eq!(num(1.0), "1");
        assert_eq!(num(100.), "100");
        assert_eq!(num(-0.126), "-0.13");
    }
}
