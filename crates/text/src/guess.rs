//! Which encoding a file without a mark is likely to be in: every candidate decodes the
//! bytes, and the text that looks most like writing wins. It only ever suggests: the user
//! picks, with the text of each before the eyes.

use crate::encoding::TextEncoding;
use encoding_rs::Encoding;

/// What a file can be read as, in the order of a list. Unicode first.
pub fn choices() -> Vec<TextEncoding> {
    let plain = |encoding| TextEncoding { encoding, bom: false };
    let marked = |encoding| TextEncoding { encoding, bom: true };
    let mut v = vec![plain(encoding_rs::UTF_8), marked(encoding_rs::UTF_8), marked(encoding_rs::UTF_16LE), marked(encoding_rs::UTF_16BE)];
    v.extend(LEGACY.iter().chain(RARE).copied().map(plain));
    v
}

/// The usual ones: these are guessed.
static LEGACY: &[&Encoding] = &[
    encoding_rs::WINDOWS_1251,
    encoding_rs::KOI8_R,
    encoding_rs::KOI8_U,
    encoding_rs::IBM866,
    encoding_rs::WINDOWS_1252,
    encoding_rs::WINDOWS_1250,
    encoding_rs::SHIFT_JIS,
    encoding_rs::EUC_JP,
    encoding_rs::GBK,
    encoding_rs::BIG5,
    encoding_rs::EUC_KR,
];

/// Offered in the list, never guessed: they differ from the ones above in a few characters.
static RARE: &[&Encoding] = &[
    encoding_rs::GB18030,
    encoding_rs::ISO_8859_2,
    encoding_rs::ISO_8859_5,
    encoding_rs::WINDOWS_1253,
    encoding_rs::WINDOWS_1254,
    encoding_rs::WINDOWS_1255,
    encoding_rs::WINDOWS_1256,
    encoding_rs::WINDOWS_1257,
    encoding_rs::WINDOWS_1258,
    encoding_rs::WINDOWS_874,
];

/// Bytes looked at: enough of a text to tell, little enough to do while a file opens.
const SAMPLE: usize = 32 * 1024;
/// Fewer characters outside ASCII than this say nothing.
const MIN_CHARS: usize = 4;

/// Letters by how often they are written, the first dozen far ahead of the rest.
const CYRILLIC: &str = "оеаинтсрвлкмдпуяыьгзбчйхжшюцщэфъёіїєґў";
/// The characters most Chinese and Japanese text is made of, simplified and traditional.
const HAN: &str = "的一是不了在人有我他这个们中来上大为和国地到以说时要就出会可也你对生能而子那得于着下自之年过发后作里用道行所然家种事成方多经么去法学如都同现当没动面起看定天分还进好小部其些主样理心她本前开但因只从想实日军者意无力它与长把机十民第公此已工使情明性知全三又关点正业外将两高间由问很最重并物手应战向头文体政美相见被利什二等产或新己制身果加西斯月话合回特代内信表化老给世位次度门任常先海通教儿原东声提立及比员解水名真论处走义各入几口认条平系气题活尔更别打女变四神总何电数安少报才结反受目太量再感建务做接必场件计管期市直德资命山金指克许统区保至队形社便空决治展马科司五基眼书非则听白却界达光放强即像难且权思王象完设式色路记南品住告类求据程北边死张该交规万取拉格望觉术领共确传师观清今切院让识候带导争运這個們來為國說時會對著過發後裡學現當沒動還進樣實軍無與長機產話體見點業將兩間問應戰頭東聲員論處義認條氣題爾別變總電數報結務場計資許統區隊決馬書則聽卻達強難權設記類據邊張該規術領確傳師觀讓識帶導爭運語漢字變換試驗測験版圖図対応語読込書文章動作開始終了表示設定";

/// The part of `bytes` to look at: whole lines from the start.
fn sample(bytes: &[u8]) -> &[u8] {
    if bytes.len() <= SAMPLE {
        return bytes;
    }
    let head = &bytes[..SAMPLE];
    head.iter().rposition(|b| *b == b'\n').map_or(head, |i| &head[..=i])
}

/// How much `text` looks like writing: the mean over its characters outside ASCII, about 1 for
/// text and below 0 for a wrong reading. None when there is too little to tell.
fn score(text: &str) -> Option<f32> {
    let (mut sum, mut n) = (0f32, 0usize);
    let mut before = ' ';
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if !c.is_ascii() {
            n += 1;
            sum += value(before, c, it.peek().copied().unwrap_or(' '));
        }
        before = c;
    }
    (n >= MIN_CHARS).then(|| sum / n as f32)
}

/// What the character `c` between two others says for (or against) the text.
fn value(before: char, c: char, after: char) -> f32 {
    let latin = |c: char| c.is_ascii_alphabetic();
    let cyrillic = |c: char| matches!(c, '\u{400}'..='\u{4ff}');
    let accented = |c: char| matches!(c, '\u{c0}'..='\u{24f}') && c.is_alphabetic();
    // KOI8 and windows-1251 swap the cases of each other's letters: `пРИВЕТ`.
    let shouts = c.is_uppercase() && before.is_lowercase();
    match c {
        '\u{80}'..='\u{9f}' | '\u{fffd}' | '\u{e000}'..='\u{f8ff}' => -4.,
        '\u{2500}'..='\u{259f}' => -2.,
        _ if cyrillic(c) => {
            let lower = c.to_lowercase().next().unwrap_or(c);
            match CYRILLIC.chars().position(|x| x == lower) {
                _ if latin(before) || latin(after) || shouts => -1.5,
                None => -0.5,
                Some(_) if c.is_uppercase() => 0.3,
                Some(i) if i < 12 => 1.5,
                Some(_) => 0.8,
            }
        }
        _ if accented(c) => match () {
            // Whole words of them: another alphabet read as this one.
            _ if accented(before) && accented(after) || shouts => -1.,
            _ if accented(before) || accented(after) => 0.4,
            _ if latin(before) || latin(after) => 1.,
            _ => 0.,
        },
        // Half-width kana: rare in writing, common in a wrong reading.
        '\u{ff61}'..='\u{ff9f}' => -1.,
        '\u{3040}'..='\u{30ff}' => 1.5,
        '\u{ac00}'..='\u{d7a3}' => 1.4,
        '\u{4e00}'..='\u{9fff}' if HAN.contains(c) => 1.6,
        '\u{4e00}'..='\u{9fff}' => 0.2,
        '\u{3000}'..='\u{303f}' | '\u{ff01}'..='\u{ff5e}' => 0.8,
        '\u{2010}'..='\u{2026}' | '«' | '»' | '№' | '€' | '\u{a0}' | '©' | '°' => 0.3,
        _ if before.is_alphabetic() && after.is_alphabetic() => -1.5,
        _ => -0.3,
    }
}

/// What `bytes`, which are not valid UTF-8, are likely to be, the best first: encodings that
/// decode all of the sample to different texts that look like writing.
pub fn guesses(bytes: &[u8]) -> Vec<(&'static Encoding, f32)> {
    let head = sample(bytes);
    if head.is_ascii() || std::str::from_utf8(head).is_ok() {
        return Vec::new();
    }
    let mut found: Vec<(&'static Encoding, f32, String)> = Vec::new();
    for &e in LEGACY {
        let (text, lossy) = e.decode_without_bom_handling(head);
        // A sample cut in a character may end in one bad byte; a line does not.
        if lossy {
            continue;
        }
        let Some(mut s) = score(&text).filter(|s| *s > 0.) else { continue };
        let japanese = e == encoding_rs::SHIFT_JIS || e == encoding_rs::EUC_JP;
        // The Chinese and Korean sets have kana in the same place as EUC-JP.
        if !japanese && text.chars().filter(|c| matches!(c, '\u{3040}'..='\u{30ff}')).take(MIN_CHARS).count() == MIN_CHARS {
            s -= 0.5;
        }
        // KOI8-R and KOI8-U differ in eight characters: the same text is one suggestion.
        if !found.iter().any(|(_, _, t)| *t == text) {
            found.push((e, s, text.into_owned()));
        }
    }
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    found.into_iter().map(|(e, s, _)| (e, s)).collect()
}

/// A clearly better encoding than `now` for `bytes`; None when `now` is right or nobody can
/// tell. `lossy`: `now` cannot read them all.
pub fn better(bytes: &[u8], now: &'static Encoding, lossy: bool) -> Option<&'static Encoding> {
    let guesses = guesses(bytes);
    let &(best, s) = guesses.first()?;
    if best == now || s < 0.6 {
        return None;
    }
    let (text, _) = now.decode_without_bom_handling(sample(bytes));
    let mine = if lossy { 0. } else { score(&text)? };
    (s - mine > 0.5).then_some(best)
}

/// `bytes` read as `e`, and whether some of them mean nothing in it.
pub fn decode_as(bytes: &[u8], e: TextEncoding) -> (String, bool) {
    let body = match Encoding::for_bom(bytes) {
        Some((mark, n)) if mark == e.encoding => &bytes[n..],
        _ => bytes,
    };
    let (text, lossy) = e.encoding.decode_without_bom_handling(body);
    (text.into_owned(), lossy)
}

/// The first lines of `bytes` read as `e` that have more than ASCII in them, as they tell the
/// encodings apart; the first lines when there are none.
pub fn preview(bytes: &[u8], e: TextEncoding, lines: usize, width: usize) -> Vec<String> {
    let (text, _) = decode_as(sample(bytes), e);
    let cut = |l: &str| l.trim_end().chars().take(width).map(|c| if c.is_control() && c != '\t' { '\u{fffd}' } else { c }).collect::<String>();
    let telling: Vec<String> = text.lines().filter(|l| !l.is_ascii()).take(lines).map(cut).collect();
    if telling.is_empty() {
        text.lines().take(lines).map(cut).collect()
    } else {
        telling
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RU: &str = "# Настройки программы\nимя = \"Привет, мир\"  # комментарий к строке\n";
    const UK: &str = "Це текст українською: її об'єкт, ґанок, їжак і євро.\n";
    const PL: &str = "Zażółć gęślą jaźń. Wartość domyślna, proszę podać imię.\n";
    const FR: &str = "Le système a été arrêté : vérifiez la configuration à côté.\n";
    const JA: &str = "これは日本語のテキストです。設定ファイルを開いてください。\n";
    const ZH: &str = "这是一个中文的文件，我们可以在这里说明程序的使用方法。\n";
    const TW: &str = "這是一個中文的檔案，我們可以在這裡說明程式的使用方法。\n";
    const KO: &str = "이것은 한국어 텍스트입니다. 설정 파일을 열어 주세요.\n";

    fn first(text: &str, e: &'static Encoding) -> &'static Encoding {
        let (bytes, _, bad) = e.encode(text);
        assert!(!bad, "{} cannot write the sample", e.name());
        let g = guesses(&bytes);
        eprintln!("{}: {:?}", e.name(), g.iter().map(|(e, s)| (e.name(), *s)).collect::<Vec<_>>());
        g[0].0
    }

    #[test]
    fn the_usual_encodings_are_told_apart() {
        use encoding_rs::*;
        for (text, e) in [
            (RU, WINDOWS_1251),
            (RU, KOI8_R),
            (RU, IBM866),
            (UK, WINDOWS_1251),
            (UK, KOI8_U),
            (PL, WINDOWS_1250),
            (FR, WINDOWS_1252),
            (JA, SHIFT_JIS),
            (JA, EUC_JP),
            (ZH, GBK),
            (TW, BIG5),
            (KO, EUC_KR),
        ] {
            assert_eq!(first(text, e).name(), e.name());
        }
    }

    #[test]
    fn a_right_reading_is_left_alone() {
        use encoding_rs::*;
        for (text, e) in [(RU, WINDOWS_1251), (UK, WINDOWS_1251), (FR, WINDOWS_1252), (PL, WINDOWS_1250), (JA, SHIFT_JIS), (ZH, GBK), (KO, EUC_KR)] {
            assert_eq!(better(&e.encode(text).0, e, false), None, "{}", e.name());
        }
        // A cp1251 file on a machine whose code page is 1252, and the other way round.
        assert_eq!(better(&WINDOWS_1251.encode(RU).0, WINDOWS_1252, false), Some(WINDOWS_1251));
        assert_eq!(better(&WINDOWS_1252.encode(FR).0, WINDOWS_1251, false), Some(WINDOWS_1252));
        assert_eq!(better(&SHIFT_JIS.encode(JA).0, WINDOWS_1251, false), Some(SHIFT_JIS));
        // Nothing to tell by: ASCII, UTF-8, two odd bytes, an empty file.
        for bytes in [&b"x = 1\n"[..], RU.as_bytes(), &b"caf\xe9 \xe0\n"[..], b""] {
            assert_eq!(better(bytes, WINDOWS_1251, false), None);
        }
    }

    #[test]
    fn long_and_random_bytes() {
        let long = encoding_rs::KOI8_R.encode(RU).0.repeat(5000);
        assert_eq!(guesses(&long)[0].0, encoding_rs::KOI8_R);
        // A two-byte character cut by the end of the sample does not rule its encoding out.
        let line = encoding_rs::SHIFT_JIS.encode(JA).0.repeat(5000);
        assert_eq!(guesses(&line)[0].0, encoding_rs::SHIFT_JIS);
        let noise: Vec<u8> = (0..60_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8 | 1).collect();
        guesses(&noise);
        for e in choices() {
            preview(&noise, e, 5, 80);
        }
    }

    #[test]
    fn previews_show_the_telling_lines() {
        let bytes = encoding_rs::WINDOWS_1251.encode("x = 1\ny = 2\n# привет\n").0.into_owned();
        let p = |e| preview(&bytes, TextEncoding { encoding: e, bom: false }, 3, 40);
        assert_eq!(p(encoding_rs::WINDOWS_1251), ["# привет"]);
        assert_eq!(preview(b"a\nb\nc\n", TextEncoding::default(), 2, 40), ["a", "b"]);
        assert!(decode_as(&bytes, TextEncoding::default()).1);
        // A mark is no part of the text.
        assert_eq!(decode_as(b"\xef\xbb\xbfx", TextEncoding { encoding: encoding_rs::UTF_8, bom: true }), ("x".to_string(), false));
    }
}
