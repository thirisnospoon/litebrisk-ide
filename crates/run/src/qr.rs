//! QR codes for short addresses (ISO/IEC 18004): bytes, the lowest error correction, versions
//! 1 to 5, which are one block each. That is up to 106 bytes, enough for the address of a site.

/// Code words of data and of error correction per version.
const VERSIONS: [(usize, usize); 5] = [(19, 7), (34, 10), (55, 15), (80, 20), (108, 26)];

/// The dark modules, row by row, without the quiet zone (4 modules on each side are due).
/// None when the text is too long.
pub fn encode(text: &str) -> Option<Vec<Vec<bool>>> {
    let data = text.as_bytes();
    // The mode takes 4 bits and the length 8.
    let version = VERSIONS.iter().position(|(d, _)| data.len() + 2 <= *d)?;
    let (words, ec) = VERSIONS[version];
    let mut bits: Vec<bool> = Vec::with_capacity((words + ec) * 8);
    let mut push = |v: u32, n: u32| bits.extend((0..n).rev().map(|i| v >> i & 1 == 1));
    push(4, 4);
    push(data.len() as u32, 8);
    data.iter().for_each(|b| push(u32::from(*b), 8));
    push(0, 4);
    let mut code: Vec<u8> = bits.chunks(8).map(|c| c.iter().fold(0, |a, b| a << 1 | u8::from(*b))).collect();
    code.extend([0xec, 0x11].iter().cycle().take(words - code.len()));
    let check = correction(&code, ec);
    code.extend(check);
    // Of the eight masks, the one easiest to read.
    (0..8).map(|mask| draw(version + 1, &code, mask)).min_by_key(|m| penalty(m))
}

/// Multiplication in GF(256) with the polynomial 0x11d.
fn mul(a: u8, b: u8) -> u8 {
    let (mut a, mut b, mut r) = (u32::from(a), b, 0);
    while b > 0 {
        if b & 1 == 1 {
            r ^= a;
        }
        a <<= 1;
        if a & 0x100 != 0 {
            a ^= 0x11d;
        }
        b >>= 1;
    }
    r as u8
}

/// The Reed-Solomon code words of `data`.
fn correction(data: &[u8], n: usize) -> Vec<u8> {
    let mut generator = vec![0; n];
    generator[n - 1] = 1;
    let mut root = 1;
    for _ in 0..n {
        for j in 0..n {
            generator[j] = mul(generator[j], root) ^ generator.get(j + 1).copied().unwrap_or(0);
        }
        root = mul(root, 2);
    }
    let mut rest = vec![0; n];
    for b in data {
        let f = b ^ rest.remove(0);
        rest.push(0);
        rest.iter_mut().zip(&generator).for_each(|(r, g)| *r ^= mul(*g, f));
    }
    rest
}

fn draw(version: usize, code: &[u8], mask: u32) -> Vec<Vec<bool>> {
    let size = 17 + 4 * version;
    let mut dark = vec![vec![false; size]; size];
    // Modules that are no data.
    let mut fixed = vec![vec![false; size]; size];
    let mut set = |x: usize, y: usize, d: bool| {
        dark[y][x] = d;
        fixed[y][x] = true;
    };
    for i in 0..size {
        set(6, i, i % 2 == 0);
        set(i, 6, i % 2 == 0);
    }
    for (cx, cy) in [(3i32, 3i32), (size as i32 - 4, 3), (3, size as i32 - 4)] {
        for dy in -4..=4i32 {
            for dx in -4..=4i32 {
                let (x, y) = (cx + dx, cy + dy);
                if (0..size as i32).contains(&x) && (0..size as i32).contains(&y) {
                    set(x as usize, y as usize, !matches!(dx.abs().max(dy.abs()), 2 | 4));
                }
            }
        }
    }
    if version > 1 {
        let c = size - 7;
        for dy in 0..5 {
            for dx in 0..5 {
                set(c - 2 + dx, c - 2 + dy, dx == 0 || dx == 4 || dy == 0 || dy == 4 || (dx == 2 && dy == 2));
            }
        }
    }
    // The format, twice: error correction L (01) and the mask, with their own check bits.
    let data = 1 << 3 | mask;
    let rem = (0..10).fold(data, |r, _| (r << 1) ^ ((r >> 9) * 0x537));
    let format = (data << 10 | rem) ^ 0x5412;
    let bit = |i: usize| format >> i & 1 == 1;
    (0..6).for_each(|i| set(8, i, bit(i)));
    set(8, 7, bit(6));
    set(8, 8, bit(7));
    set(7, 8, bit(8));
    (9..15).for_each(|i| set(14 - i, 8, bit(i)));
    (0..8).for_each(|i| set(size - 1 - i, 8, bit(i)));
    (8..15).for_each(|i| set(8, size - 15 + i, bit(i)));
    set(8, size - 8, true);
    // The data goes up and down in columns two wide, from the right, past the timing column.
    let mut bits = code.iter().flat_map(|b| (0..8).rev().map(move |i| b >> i & 1 == 1));
    let columns = (0..size / 2).map(|i| size - 1 - 2 * i).map(|x| if x <= 6 { x - 1 } else { x });
    for (n, right) in columns.enumerate() {
        for i in 0..size {
            let y = if n % 2 == 0 { size - 1 - i } else { i };
            for x in [right, right - 1] {
                if fixed[y][x] {
                    continue;
                }
                let flip = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => x * y % 2 + x * y % 3 == 0,
                    6 => (x * y % 2 + x * y % 3) % 2 == 0,
                    _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
                };
                dark[y][x] = bits.next().unwrap_or(false) ^ flip;
            }
        }
    }
    dark
}

/// How hard a code is to read: long runs, blocks, what looks like a corner, too much of one.
fn penalty(m: &[Vec<bool>]) -> usize {
    let size = m.len();
    let mut p = 0;
    let turned: Vec<Vec<bool>> = (0..size).map(|x| m.iter().map(|r| r[x]).collect()).collect();
    for line in m.iter().chain(&turned) {
        p += line.chunk_by(|a, b| a == b).filter(|r| r.len() >= 5).map(|r| r.len() - 2).sum::<usize>();
        let corner = [true, false, true, true, true, false, true];
        let light = |r: std::ops::Range<i32>| r.into_iter().all(|i| usize::try_from(i).ok().and_then(|i| line.get(i)) != Some(&true));
        for (i, w) in line.windows(7).enumerate() {
            let i = i as i32;
            if w == corner && (light(i - 4..i) || light(i + 7..i + 11)) {
                p += 40;
            }
        }
    }
    for y in 1..size {
        p += (1..size).filter(|&x| m[y][x] == m[y - 1][x] && m[y][x] == m[y][x - 1] && m[y][x] == m[y - 1][x - 1]).count() * 3;
    }
    let dark = m.iter().flatten().filter(|d| **d).count();
    p + (dark * 20).abs_diff(size * size * 10) / (size * size) * 10
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_words_of_the_standard() {
        // The example of ISO/IEC 18004 Annex I: version 1-M of "01234567".
        let data = [0x10, 0x20, 0x0c, 0x56, 0x61, 0x80, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11];
        assert_eq!(correction(&data, 10), [0xa5, 0x24, 0xd4, 0xc1, 0xed, 0x36, 0xc7, 0x87, 0x2c, 0x55]);
    }

    #[test]
    fn sizes() {
        assert_eq!(encode("").map(|m| m.len()), Some(21));
        assert_eq!(encode(&"x".repeat(17)).map(|m| m.len()), Some(21));
        assert_eq!(encode(&"x".repeat(18)).map(|m| m.len()), Some(25));
        assert_eq!(encode(&"x".repeat(106)).map(|m| m.len()), Some(37));
        assert_eq!(encode(&"x".repeat(107)), None);
    }

    /// Read back by OpenCV's `QRCodeDetector` when this was written.
    #[test]
    fn a_known_code() {
        let m = encode("https://a-b-c.trycloudflare.com").unwrap();
        let hash = m.iter().flatten().fold(0xcbf2_9ce4_8422_2325u64, |h, d| (h ^ u64::from(*d)).wrapping_mul(0x100_0000_01b3));
        assert_eq!((m.len(), hash), (25, 17_228_860_094_608_539_231));
    }

    #[test]
    #[ignore = "writes codes for another program to read: set LITEBRISK_QR_OUT to a folder"]
    fn write_codes() {
        let dir = std::path::PathBuf::from(std::env::var("LITEBRISK_QR_OUT").unwrap());
        for (i, t) in ["a", "https://a-b-c.trycloudflare.com", "http://example.com:8080", &"xyz/".repeat(18), &"0123456789".repeat(10)].iter().enumerate() {
            let rows: Vec<String> = encode(t).unwrap().iter().map(|r| r.iter().map(|d| if *d { '1' } else { '0' }).collect()).collect();
            std::fs::write(dir.join(format!("{i}.txt")), format!("{t}\n{}", rows.join("\n"))).unwrap();
        }
    }
}
