//! Markdown: table columns lined up, one space after `#` of a heading, a blank line around
//! headings and fenced code, single blank lines, no trailing spaces except a hard line break
//! (exactly two). Words, wrapping and list marks stay as written; code, HTML blocks and front
//! matter are not touched.

/// Columns a character takes in a fixed-width font: two for CJK and most emoji.
fn width(s: &str) -> usize {
    s.chars()
        .map(|c| match c as u32 {
            0x300..=0x36F | 0x200B..=0x200F | 0xFE00..=0xFE0F => 0,
            0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF | 0x20000..=0x3FFFD => 2,
            _ => 1,
        })
        .sum()
}

/// The fence that opens on this line: its mark and length.
fn fence(l: &str) -> Option<(char, usize)> {
    let t = l.trim_start();
    let c = t.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let n = t.chars().take_while(|x| *x == c).count();
    // An info string of a backtick fence has no backticks (that would be inline code).
    (n >= 3 && (c == '~' || !t[n..].contains('`'))).then_some((c, n))
}

fn is_heading(l: &str) -> bool {
    let n = l.bytes().take_while(|b| *b == b'#').count();
    (1..=6).contains(&n) && (l.len() == n || l[n..].starts_with([' ', '\t']))
}

/// The cells of a table row; `None` when the line has no `|` outside code and escapes.
fn cells(l: &str) -> Option<Vec<&str>> {
    let t = l.trim();
    let b = t.as_bytes();
    let mut cuts = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'|' => cuts.push(i),
            _ => {}
        }
        i += 1;
    }
    if cuts.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    let mut from = 0;
    for c in cuts {
        out.push(t[from..c].trim());
        from = c + 1;
    }
    out.push(t[from..].trim());
    if t.starts_with('|') {
        out.remove(0);
    }
    if t.ends_with('|') && b.len() > 1 && out.len() > 1 {
        out.pop();
    }
    Some(out)
}

fn is_rule(cells: &[&str]) -> bool {
    cells.iter().all(|c| {
        let d = c.trim_start_matches(':').trim_end_matches(':');
        !d.is_empty() && d.bytes().all(|b| b == b'-')
    })
}

fn table(rows: &[Vec<&str>], indent: &str, out: &mut Vec<String>) {
    let columns = rows[0].len();
    let widths: Vec<usize> =
        (0..columns).map(|c| rows.iter().enumerate().filter(|(i, _)| *i != 1).filter_map(|(_, r)| r.get(c)).map(|s| width(s)).max().unwrap_or(0).max(3)).collect();
    // A table wider than this reads worse lined up than as written.
    let padded = widths.iter().sum::<usize>() <= 200;
    for (i, row) in rows.iter().enumerate() {
        let mut l = format!("{indent}|");
        for (c, cell) in row.iter().enumerate() {
            let w = widths.get(c).copied().filter(|_| padded).unwrap_or(0);
            let rule = rows[1].get(c).copied().unwrap_or("");
            let (left, right) = (rule.starts_with(':'), rule.ends_with(':'));
            l.push(' ');
            if i == 1 {
                let dashes = w.max(3) - left as usize - right as usize;
                l.push_str(&format!("{}{}{}", if left { ":" } else { "" }, "-".repeat(dashes), if right { ":" } else { "" }));
            } else {
                let gap = w.saturating_sub(width(cell));
                let before = match (left, right) {
                    (true, true) => gap / 2,
                    (false, true) => gap,
                    _ => 0,
                };
                l.push_str(&" ".repeat(before));
                l.push_str(cell);
                l.push_str(&" ".repeat(gap - before));
            }
            l.push_str(" |");
        }
        out.push(l);
    }
}

pub fn format(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    // Front matter.
    let mark = |l: &str| matches!(l.trim_end(), "---" | "+++");
    if mark(lines[0]) {
        if let Some(end) = lines[1..].iter().position(|l| l.trim_end() == lines[0].trim_end()) {
            out.extend(lines[..end + 2].iter().map(|l| l.to_string()));
            i = end + 2;
        }
    } else if lines[0].trim().is_empty() && lines.iter().find(|l| !l.trim().is_empty()).is_some_and(|l| mark(l)) {
        // On the first line it would begin front matter: it stays below an empty one.
        out.push(String::new());
    }
    let start = out.len();
    let blank_before = |out: &mut Vec<String>| {
        if out.len() > start && out.last().is_some_and(|l| !l.is_empty()) {
            out.push(String::new());
        }
    };
    while i < lines.len() {
        let l = lines[i];
        let t = l.trim_end();
        if t.is_empty() {
            if out.last().is_some_and(|p| !p.is_empty()) {
                out.push(String::new());
            }
            i += 1;
            continue;
        }
        let prev_blank = out.last().is_none_or(|p| p.is_empty());
        let indent = l.len() - l.trim_start_matches(' ').len();
        if let Some((mark, n)) = fence(l) {
            // Inside a list the fence goes with its item; at the margin it stands alone.
            if indent == 0 {
                blank_before(&mut out);
            }
            out.push(t.into());
            i += 1;
            while i < lines.len() {
                let end = fence(lines[i]).is_some_and(|(m, k)| m == mark && k >= n && lines[i].trim().chars().all(|c| c == mark));
                out.push(if end { lines[i].trim_end().into() } else { lines[i].into() });
                i += 1;
                if end {
                    if indent == 0 && lines.get(i).is_some_and(|l| !l.trim().is_empty()) {
                        out.push(String::new());
                    }
                    break;
                }
            }
            continue;
        }
        // Indented code, and HTML up to the next blank line, as written.
        if (prev_blank && (indent >= 4 || l.starts_with('\t'))) || (prev_blank && t.trim_start().starts_with('<')) {
            while i < lines.len() && !lines[i].trim().is_empty() {
                out.push(lines[i].into());
                i += 1;
            }
            continue;
        }
        if is_heading(t) {
            let n = t.bytes().take_while(|b| *b == b'#').count();
            blank_before(&mut out);
            out.push(format!("{} {}", &t[..n], t[n..].trim_start()).trim_end().into());
            i += 1;
            if lines.get(i).is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            continue;
        }
        if let (true, Some(head), Some(rule)) = (indent < 4, cells(t), lines.get(i + 1).and_then(|l| cells(l))) {
            if head.len() == rule.len() && is_rule(&rule) {
                let mut rows = vec![head, rule];
                i += 2;
                while let Some(row) = lines.get(i).filter(|l| !l.trim().is_empty()).and_then(|l| cells(l)) {
                    rows.push(row);
                    i += 1;
                }
                table(&rows, &l[..indent], &mut out);
                continue;
            }
        }
        // Two or more spaces before a line that goes on are a line break.
        let goes_on = lines.get(i + 1).is_some_and(|n| !n.trim().is_empty() && !is_heading(n.trim_end()) && (n.starts_with(' ') || fence(n).is_none()));
        out.push(if goes_on && l.ends_with("  ") { format!("{t}  ") } else { t.into() });
        i += 1;
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    out.push(String::new());
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Rng;

    fn f(t: &str) -> String {
        let once = format(t);
        assert_eq!(format(&once), once, "twice differs: {t:?}");
        once
    }

    #[test]
    fn tables_line_up() {
        let t = "|a|long name|кількість|\n|-|:-:|--:|\n|1|`x\\|y`|漢字|\n| 22 | z |";
        let want = "| a   | long name | кількість |\n| --- | :-------: | --------: |\n| 1   |  `x\\|y`   |      漢字 |\n| 22  |     z     |\n";
        assert_eq!(f(t), want);
        // A pipe in prose is not a table.
        assert_eq!(f("a | b\nc | d\n"), "a | b\nc | d\n");
    }

    #[test]
    fn headings_code_and_breaks() {
        let t = "#   Title  \ntext   \nmore \n\n\n\n## Two\n```py\nx = 1   \n\n\n#   not a heading\n```\nafter\n\n    code   \n\n<div>  \n #  raw\n</div>\n#hash\n";
        let want = "# Title\n\ntext  \nmore\n\n## Two\n\n```py\nx = 1   \n\n\n#   not a heading\n```\n\nafter\n\n    code   \n\n<div>  \n #  raw\n</div>\n#hash\n";
        assert_eq!(f(t), want);
    }

    #[test]
    fn front_matter_and_edges() {
        assert_eq!(f("---\ntitle:   x\n---\n# A"), "---\ntitle:   x\n---\n# A\n");
        assert_eq!(f("\n\n- a\n  ```\n  b  \n  ```\n- c"), "- a\n  ```\n  b  \n  ```\n- c\n");
        assert_eq!(f("\n\n---\n# A\n---\n"), "\n---\n\n# A\n\n---\n");
        // A fence that never closes runs to the end.
        assert_eq!(f("```\na\n\n\nb"), "```\na\n\n\nb\n");
    }

    #[test]
    fn random_lines() {
        const L: [&str; 18] = [
            "# h", "##   h2  ", "text", "text  ", "", "", "```", "~~~~", "|a|b|", "|-|:-|", "|1|2|", "    code ", "- item", "  - sub", "<b>", "\t tab", "| ї | 漢 | x", "---",
        ];
        let mut rng = Rng::new(5);
        for _ in 0..20_000 {
            let t: Vec<&str> = (0..rng.below(12)).map(|_| L[rng.below(L.len())]).collect();
            let t = t.join("\n");
            let once = f(&t);
            let words = |s: &str| s.chars().filter(|c| !c.is_whitespace() && !matches!(c, '-' | '|')).collect::<String>();
            assert_eq!(words(&once), words(&t), "{t:?}");
        }
    }
}
