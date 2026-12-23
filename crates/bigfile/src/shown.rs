//! Bytes of a file as text on the screen: decoded, tabs as spaces, control characters made
//! visible, ANSI color codes taken out. Keeps the way back from a place on the screen to
//! the byte in the file.

use text::encoding::encoding_rs::{Encoding, UTF_16BE, UTF_16LE, UTF_8};

pub const TAB: usize = 4;

/// Colors and weight set by ANSI codes (SGR), from a place in the shown text on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Ansi {
    /// 0–7, plus 8 for the bright ones.
    pub color: Option<u8>,
    pub bold: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Shown {
    pub text: String,
    /// (byte in `text`, byte in the source) at every character and at the end; none when they
    /// are all equal.
    map: Option<Vec<(u32, u32)>>,
    pub ansi: Vec<(usize, Ansi)>,
}

impl Shown {
    /// The byte in the source for a byte in the shown text.
    pub fn source_at(&self, shown: usize) -> usize {
        match &self.map {
            None => shown,
            Some(m) => m[m.partition_point(|p| p.0 as usize <= shown).saturating_sub(1)].1 as usize,
        }
    }

    /// The byte in the shown text for a byte in the source.
    pub fn shown_at(&self, source: usize) -> usize {
        match &self.map {
            None => source.min(self.text.len()),
            // The last one: codes that show nothing share the place of what follows them.
            Some(m) => m[m.partition_point(|p| p.1 as usize <= source).saturating_sub(1)].0 as usize,
        }
    }
}

/// Calls `f` with every character of `bytes` and its length in them. Bytes that are not
/// valid in the encoding come as U+FFFD.
pub fn chars(bytes: &[u8], encoding: &'static Encoding, mut f: impl FnMut(char, usize)) {
    if encoding == UTF_8 {
        for c in bytes.utf8_chunks() {
            c.valid().chars().for_each(|ch| f(ch, ch.len_utf8()));
            if !c.invalid().is_empty() {
                f('\u{fffd}', c.invalid().len());
            }
        }
    } else if encoding == UTF_16LE || encoding == UTF_16BE {
        let unit = |p: &[u8; 2]| if encoding == UTF_16LE { u16::from_le_bytes(*p) } else { u16::from_be_bytes(*p) };
        for c in char::decode_utf16(bytes.as_chunks::<2>().0.iter().map(unit)) {
            match c {
                Ok(c) => f(c, c.len_utf16() * 2),
                Err(_) => f('\u{fffd}', 2),
            }
        }
        if bytes.len() % 2 == 1 {
            f('\u{fffd}', 1);
        }
    } else if encoding.is_single_byte() {
        for b in bytes {
            let (t, _) = encoding.decode_without_bom_handling(std::slice::from_ref(b));
            f(t.chars().next().unwrap_or('\u{fffd}'), 1);
        }
    } else {
        // CJK code pages: the length of a character is the length of its encoding.
        let (t, _) = encoding.decode_without_bom_handling(bytes);
        let mut left = bytes.len();
        let mut buf = [0u8; 4];
        for c in t.chars() {
            let n = if c == '\u{fffd}' { 1 } else { encoding.encode(c.encode_utf8(&mut buf)).0.len() }.min(left);
            left -= n;
            f(c, n);
        }
    }
}

/// One SGR sequence's numbers applied to `a`.
fn sgr(params: &str, mut a: Ansi) -> Ansi {
    let mut it = params.split([';', ':']).map(|p| p.parse::<u32>().unwrap_or(0));
    while let Some(p) = it.next() {
        match p {
            0 => a = Ansi::default(),
            1 => a.bold = true,
            22 => a.bold = false,
            30..=37 => a.color = Some((p - 30) as u8),
            90..=97 => a.color = Some((p - 82) as u8),
            39 => a.color = None,
            38 | 48 => {
                // 38;5;n and 38;2;r;g;b: only the first 16 of the palette have a theme color.
                match it.next() {
                    Some(5) => {
                        let n = it.next().unwrap_or(0);
                        if p == 38 {
                            a.color = (n < 16).then_some(n as u8);
                        }
                    }
                    Some(2) => {
                        it.by_ref().take(3).for_each(drop);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    a
}

/// `bytes` for the screen. `ansi`: color codes are taken out and returned as styles;
/// otherwise the escape character is visible like any other control character.
pub fn show(bytes: &[u8], encoding: &'static Encoding, ansi: bool) -> Shown {
    if encoding == UTF_8 && !bytes.iter().any(|b| *b < b' ' || *b == 0x7f) {
        if let Ok(t) = std::str::from_utf8(bytes) {
            return Shown { text: t.to_string(), map: None, ansi: Vec::new() };
        }
    }
    let mut out = Shown::default();
    let mut map = Vec::with_capacity(bytes.len() + 1);
    let (mut at, mut column) = (0usize, 0usize);
    // An escape sequence being read: `None` before its `[`.
    let mut escape: Option<Option<String>> = None;
    let mut style = Ansi::default();
    chars(bytes, encoding, |c, n| {
        let here = at;
        at += n;
        if let Some(seq) = &mut escape {
            match (seq.as_mut(), c) {
                (None, '[') => *seq = Some(String::new()),
                (Some(p), '0'..='9' | ';' | ':' | '?') => p.push(c),
                (Some(p), _) => {
                    if c == 'm' {
                        style = sgr(p, style);
                        out.ansi.push((out.text.len(), style));
                    }
                    escape = None;
                }
                (None, _) => escape = None,
            }
            return;
        }
        if ansi && c == '\x1b' {
            escape = Some(None);
            return;
        }
        map.push((out.text.len() as u32, here as u32));
        match c {
            '\t' => {
                let n = TAB - column % TAB;
                out.text.extend(std::iter::repeat_n(' ', n));
                column += n;
            }
            '\0'..='\x1f' => {
                out.text.push(char::from_u32(0x2400 + c as u32).unwrap_or(' '));
                column += 1;
            }
            '\x7f' => {
                out.text.push('\u{2421}');
                column += 1;
            }
            c => {
                out.text.push(c);
                column += 1;
            }
        }
    });
    map.push((out.text.len() as u32, at as u32));
    out.map = Some(map);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use text::encoding::encoding_rs::WINDOWS_1251;

    #[test]
    fn tabs_controls_and_back() {
        let s = show("a\tї\x01!".as_bytes(), UTF_8, false);
        assert_eq!(s.text, "a   ї␁!");
        assert_eq!(s.source_at(4), 2);
        assert_eq!(s.source_at(2), 1);
        assert_eq!(s.shown_at(2), 4);
        assert_eq!(s.source_at(s.text.len()), 6);
        assert_eq!(s.shown_at(100), s.text.len());
        let plain = show("просто".as_bytes(), UTF_8, false);
        assert_eq!((plain.source_at(4), plain.shown_at(99)), (4, 12));
    }

    #[test]
    fn encodings() {
        let (b, _, _) = WINDOWS_1251.encode("Рядок");
        let s = show(&b, WINDOWS_1251, false);
        assert_eq!((s.text.as_str(), s.source_at(4), s.shown_at(3)), ("Рядок", 2, 6));
        let b: Vec<u8> = "a🎉b".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let s = show(&b, UTF_16LE, false);
        assert_eq!((s.text.as_str(), s.source_at(5)), ("a🎉b", 6));
        let s = show(b"a\xffb\xe2\x82", UTF_8, false);
        assert_eq!(s.text, "a\u{fffd}b\u{fffd}");
        assert_eq!(s.source_at(4), 2);
    }

    #[test]
    fn ansi_codes() {
        let s = show(b"\x1b[1;31mERR\x1b[0m ok \x1b[38;5;200mx\x1b[2K", UTF_8, true);
        assert_eq!(s.text, "ERR ok x");
        assert_eq!(s.ansi[0], (0, Ansi { color: Some(1), bold: true }));
        assert_eq!(s.ansi[1], (3, Ansi::default()));
        assert_eq!(s.source_at(0), 7);
        assert!(show(b"\x1b[1mx", UTF_8, false).text.starts_with('␛'));
    }
}
