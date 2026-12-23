//! A theme from a picture: the colors found in it, and the [`Seed`] mixed from them. The
//! picture only gives hues; how light a color is comes from its role, and the seed's contrast
//! limits hold as for every other theme, so the text is readable whatever the picture.

use crate::{contrast, mix, Code, Rgb, Seed, Theme};

/// Colors of a picture a theme uses at most.
const MAX_COLORS: usize = 6;
/// Weaker colors than this (Oklch chroma) are grays.
const GRAY: f32 = 0.035;
/// Colors of a picture closer than this in hue count as one, in degrees.
const SAME_HUE: f32 = 24.;

/// What a picture's theme is made of. This is what is stored: the theme is mixed again from it
/// when it is loaded, and follows later changes of the mixing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipe {
    pub light: bool,
    /// The color of most of the picture: it tints the backgrounds.
    pub base: Rgb,
    /// The place of the accent in `colors`.
    pub accent: usize,
    /// The picture's clear colors of different hues, the most noticeable first. Empty for a
    /// picture in black and white.
    pub colors: Vec<Rgb>,
}

/// A color as Oklab's lightness (0..1), chroma and hue (degrees): equal steps look equal.
#[derive(Clone, Copy, Debug)]
struct Lch {
    l: f32,
    c: f32,
    h: f32,
}

fn to_lab(c: Rgb) -> [f32; 3] {
    let linear = |shift: u32| {
        let v = ((c >> shift) & 0xff) as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (linear(16), linear(8), linear(0));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn to_lch(c: Rgb) -> Lch {
    let [l, a, b] = to_lab(c);
    Lch { l, c: a.hypot(b), h: b.atan2(a).to_degrees().rem_euclid(360.) }
}

/// The color, with less chroma where the screen cannot show it.
fn color(l: f32, c: f32, h: f32) -> Rgb {
    let rgb = |c: f32| {
        let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
        let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        [
            4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
            -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_38 * s_,
            -0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
        ]
    };
    let shown = |v: &[f32; 3]| v.iter().all(|v| (-0.001..=1.001).contains(v));
    let mut c = c;
    let mut v = rgb(c);
    while !shown(&v) && c > 0. {
        c = (c - 0.004).max(0.);
        v = rgb(c);
    }
    v.iter().fold(0, |out, v| {
        let v = v.clamp(0., 1.);
        let v = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1. / 2.4) - 0.055 };
        out << 8 | (v * 255.).round() as Rgb
    })
}

fn hue_distance(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.);
    d.min(360. - d)
}

/// The recipe of a picture's pixels (red, green, blue, alpha; a few thousand spread over it are
/// enough). `light` follows the picture. None when every pixel is transparent.
pub fn recipe(pixels: impl IntoIterator<Item = [u8; 4]>) -> Option<Recipe> {
    // Near colors first: 5 bits of each channel.
    let mut cells: std::collections::HashMap<u32, ([f64; 3], f64)> = std::collections::HashMap::new();
    let mut total = 0.;
    for [r, g, b, a] in pixels {
        if a < 32 {
            continue;
        }
        let c = u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
        let weight = f64::from(a) / 255.;
        let cell = cells.entry(c >> 3 & 0x1f1f1f).or_insert(([0.; 3], 0.));
        for (sum, v) in cell.0.iter_mut().zip([r, g, b]) {
            *sum += f64::from(v) * weight;
        }
        cell.1 += weight;
        total += weight;
    }
    if total == 0. {
        return None;
    }
    let mut cells: Vec<(Rgb, f32)> = cells
        .into_values()
        .map(|(sum, n)| (sum.iter().fold(0, |c, s| c << 8 | (s / n).round() as Rgb), (n / total) as f32))
        .collect();
    cells.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    // Then what looks alike: a cell joins the first group near it.
    let mut groups: Vec<([f32; 3], Rgb, f32)> = Vec::new();
    let mut lightness = 0.;
    for (c, share) in cells {
        let lab = to_lab(c);
        lightness += lab[0] * share;
        let near = |g: &&mut ([f32; 3], Rgb, f32)| g.0.iter().zip(lab).map(|(a, b)| (a - b).powi(2)).sum::<f32>() < 0.08 * 0.08;
        match groups.iter_mut().find(near) {
            Some(g) => g.2 += share,
            None => groups.push((lab, c, share)),
        }
    }
    let base = groups.iter().max_by(|a, b| a.2.total_cmp(&b.2)).map(|g| g.1)?;
    // A small bright spot is noticed more than its share says; a stray pixel is not a color.
    let mut clear: Vec<(Lch, Rgb, f32)> = groups
        .iter()
        .filter(|g| g.2 > 0.002)
        .map(|g| (to_lch(g.1), g.1, g.2))
        .filter(|(c, ..)| c.c >= GRAY && c.l > 0.12)
        .map(|(c, rgb, share)| (c, rgb, c.c * share.powf(0.35)))
        .collect();
    clear.sort_by(|a, b| b.2.total_cmp(&a.2));
    let mut colors: Vec<(Lch, Rgb)> = Vec::new();
    for (c, rgb, _) in clear {
        if colors.len() < MAX_COLORS && colors.iter().all(|(o, _)| hue_distance(o.h, c.h) >= SAME_HUE) {
            colors.push((c, rgb));
        }
    }
    Some(Recipe { light: lightness > 0.62, base, accent: 0, colors: colors.into_iter().map(|c| c.1).collect() })
}

/// The hues of colors that mean something (errors are red, additions green), in the order of
/// the seed's fields: red, orange, yellow, green, teal, blue, purple, pink.
const MEANINGS: [f32; 8] = [25., 55., 90., 145., 190., 250., 305., 350.];

impl Recipe {
    /// The theme of the recipe.
    pub fn theme(&self, id: &'static str, name: &'static str) -> Theme {
        let light = self.light;
        let base = to_lch(self.base);
        // Backgrounds keep a breath of the picture's color and never more.
        let tint = if base.c < GRAY / 2. { 0. } else { (base.c * 0.4).min(if light { 0.012 } else { 0.022 }) };
        let back = |l: f32| color(l, tint, base.h);
        let found: Vec<Lch> = self.colors.iter().map(|&c| to_lch(c)).collect();
        let pick = |dark: f32, bright: f32| if light { bright } else { dark };
        let strongest = found.iter().map(|c| c.c).fold(0., f32::max);
        // The signal colors are as strong as the picture's own, within what is told apart.
        let strength = if found.is_empty() { 0.085 } else { (strongest * 0.8).clamp(0.09, 0.14) };
        let ink = pick(0.76, 0.50);
        let signal = |hue: f32| {
            let near = found.iter().filter(|c| hue_distance(c.h, hue) <= 12.).min_by(|a, b| hue_distance(a.h, hue).total_cmp(&hue_distance(b.h, hue)));
            color(ink, near.map_or(strength, |c| c.c.clamp(0.09, 0.16)), near.map_or(hue, |c| c.h))
        };
        let [red, orange, yellow, green, teal, blue, purple, pink] = MEANINGS.map(signal);
        let accent_from = found.get(self.accent).or(found.first());
        let accent = match accent_from {
            Some(c) => color(pick(0.72, 0.52), c.c.clamp(0.07, 0.17), c.h),
            None => color(pick(0.72, 0.45), tint, base.h),
        };
        let text = color(pick(0.90, 0.27), tint.min(0.012), base.h);
        let editor = back(pick(0.205, 0.985));
        let (black, white) = (0x101010, 0xffffff);
        let seed = Seed {
            light,
            editor,
            panel: back(pick(0.24, 0.958)),
            chrome: back(pick(0.225, 0.94)),
            raised: back(pick(0.275, 0.975)),
            border: back(pick(0.165, 0.87)),
            divider: back(pick(0.32, 0.885)),
            text,
            muted: color(pick(0.74, 0.46), tint, base.h),
            dim: color(pick(0.63, 0.58), tint, base.h),
            accent,
            on_accent: if contrast(accent, black) > contrast(accent, white) { black } else { white },
            line: back(pick(0.245, 0.96)),
            selection: mix(editor, accent, pick(36., 24.) as u32),
            caret: accent,
            gutter: color(pick(0.48, 0.70), tint, base.h),
            red,
            orange,
            yellow,
            green,
            teal,
            blue,
            purple,
            pink,
        };
        // The code takes the picture's colors, the accent first; signal colors of hues it
        // lacks fill in.
        let mut inks: Vec<Lch> = accent_from.into_iter().chain(found.iter().enumerate().filter(|(i, _)| *i != self.accent).map(|(_, c)| c)).copied().collect();
        for c in [blue, green, orange, purple, teal, yellow, pink, red].map(to_lch) {
            if inks.iter().all(|i| hue_distance(i.h, c.h) >= SAME_HUE) {
                inks.push(c);
            }
        }
        let ink_at = |i: usize| {
            let c = inks[i % inks.len()];
            color(pick(0.78, 0.47), c.c.clamp(0.06, 0.15), c.h)
        };
        let code = Code {
            keyword: ink_at(0),
            function: ink_at(1),
            builtin: ink_at(1),
            class: ink_at(4),
            string: ink_at(2),
            escape: ink_at(3),
            comment: color(pick(0.58, 0.60), tint, base.h),
            number: ink_at(3),
            constant: ink_at(3),
            property: mix(text, ink_at(4), 45),
            decorator: ink_at(5),
            operator: mix(text, ink_at(0), 35),
            self_param: ink_at(5),
            call: text,
            argument: mix(text, ink_at(3), 60),
        };
        let bright = |c: Rgb| mix(c, if light { 0x000000 } else { 0xffffff }, 18);
        let ansi = [
            back(pick(0.30, 0.25)),
            red,
            green,
            yellow,
            blue,
            purple,
            teal,
            color(pick(0.82, 0.42), tint, base.h),
            color(pick(0.60, 0.55), tint, base.h),
            bright(red),
            bright(green),
            bright(yellow),
            bright(blue),
            bright(purple),
            bright(teal),
            text,
        ];
        Theme {
            id,
            name,
            light,
            ui: seed.ui(),
            syntax: seed.syntax(code),
            hues: seed.hues(),
            ansi: seed.ansi(ansi),
            lanes: seed.lanes(),
            brackets: seed.brackets(),
            brand_icons: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{luminance_agrees, unreadable};

    fn leaked(r: &Recipe) -> &'static Theme {
        Box::leak(Box::new(r.theme("test", "Test")))
    }

    /// Both forms of the recipe, with each of its colors as the accent, hold every limit the
    /// built-in themes hold.
    fn assert_readable(r: &Recipe, what: &str) {
        for light in [false, true] {
            for accent in 0..r.colors.len().max(1) {
                let t = leaked(&Recipe { light, accent, ..r.clone() });
                let bad = unreadable(t);
                assert!(bad.is_empty(), "{what}, light {light}, accent {accent}, {r:?}:\n{}", bad.join("\n"));
                assert!(luminance_agrees(t), "{what}, light {light}");
                for (i, b) in t.brackets.iter().enumerate() {
                    assert!(!t.brackets[i + 1..].contains(b), "{what}: bracket {b:06x} twice");
                }
                let n = t.notes();
                assert!(n.important != n.question && n.question != n.todo && n.important != n.todo, "{what}: notes");
            }
        }
    }

    fn solid(c: Rgb) -> Vec<[u8; 4]> {
        vec![[(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]; 64]
    }

    #[test]
    fn colors_survive_the_round_trip() {
        for c in [0x000000, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0x123456, 0xfedcba, 0x808080] {
            let o = to_lch(c);
            let back = color(o.l, o.c, o.h);
            for shift in [0, 8, 16] {
                assert!((c >> shift & 0xff).abs_diff(back >> shift & 0xff) <= 1, "{c:06x} came back as {back:06x}");
            }
        }
    }

    #[test]
    fn single_colors_are_readable() {
        for c in [0x000000, 0xffffff, 0x808080, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0x00ffff, 0xff00ff, 0x000001, 0xfffffe, 0x3a0000] {
            let r = recipe(solid(c)).expect("opaque pixels");
            assert!(r.colors.len() <= 1, "{c:06x}: {r:?}");
            assert_readable(&r, &format!("{c:06x}"));
        }
    }

    #[test]
    fn black_and_white_stays_gray() {
        let pixels: Vec<[u8; 4]> = (0..=255u8).map(|v| [v, v, v, 255]).collect();
        let r = recipe(pixels).unwrap();
        assert!(r.colors.is_empty());
        assert_readable(&r, "grays");
        let t = r.theme("t", "T");
        for c in [t.ui.editor_bg, t.ui.panel, t.ui.accent, t.ui.selection] {
            assert!(to_lch(c).c < 0.01, "{c:06x} is not gray");
        }
    }

    #[test]
    fn any_mix_of_colors_is_readable() {
        // A linear congruential generator: the same pictures on every run.
        let mut state = 7u64;
        let mut next = move || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        for n in 0..300 {
            let pixels: Vec<[u8; 4]> = (0..1 + next() % 12)
                .flat_map(|_| {
                    let c = next();
                    vec![[c as u8, (c >> 8) as u8, (c >> 16) as u8, 255]; 1 + (next() % 200) as usize]
                })
                .collect();
            let r = recipe(pixels).unwrap();
            assert!(r.colors.len() <= MAX_COLORS);
            assert_readable(&r, &format!("picture {n}"));
        }
    }

    #[test]
    fn the_accent_is_the_picture_s_clear_color() {
        // A dark blue-gray wallpaper with a small orange sun.
        let mut pixels = vec![[24, 30, 44, 255]; 950];
        pixels.extend(vec![[240, 120, 30, 255]; 50]);
        let r = recipe(pixels).unwrap();
        assert!(!r.light);
        assert_eq!(r.base, 0x181e2c);
        assert!(hue_distance(to_lch(r.colors[0]).h, to_lch(0xf0781e).h) < 3., "{r:?}");
        let t = r.theme("t", "T");
        assert!(hue_distance(to_lch(t.ui.accent).h, to_lch(0xf0781e).h) < 15., "{:06x}", t.ui.accent);
    }

    #[test]
    fn transparent_pixels_do_not_count() {
        assert_eq!(recipe(vec![[255, 0, 0, 0]; 10]), None);
        assert_eq!(recipe(Vec::new()), None);
        let mut logo = vec![[0, 0, 0, 0]; 1000];
        logo.extend(vec![[30, 90, 220, 255]; 10]);
        let r = recipe(logo).unwrap();
        assert_eq!((r.base, r.colors.len()), (0x1e5adc, 1));
        assert_readable(&r, "logo");
    }

    #[test]
    fn a_bright_picture_gives_a_light_theme() {
        assert!(recipe(solid(0xf4f0e8)).unwrap().light);
        assert!(!recipe(solid(0x202830)).unwrap().light);
    }

    /// Stored recipes come from files: an accent that is not there is not a crash.
    #[test]
    fn a_wrong_accent_is_the_first_color() {
        let r = Recipe { light: false, base: 0x202020, accent: 9, colors: vec![0x3366cc] };
        assert_readable(&Recipe { accent: 0, ..r.clone() }, "ok");
        assert!(unreadable(leaked(&r)).is_empty());
    }
}
