//! Copy Code as Picture: code drawn as a card on a soft backdrop, into pixels and a PNG. The
//! text is shaped on the UI thread (GPUI's layout belongs to a window); drawing the glyphs,
//! the shadow and the PNG happen on a background thread. Nothing is read from the screen.

use crate::editor::PictureLine;
use crate::theme::{ui_font, Theme};
use gpui::{font, px, Hsla, LineLayout, Pixels, Rgba, SharedString, TextRun, TextSystem, Window};
use std::sync::Arc;

/// Pixels of the picture for one of its units.
const SCALE: f32 = 2.;
const CODE: f32 = 14.;
const LINE_H: f32 = 22.;
/// From the picture's edge to the card, and from the card's edge to the code.
const MARGIN: f32 = 40.;
const PAD: f32 = 22.;
const RADIUS: f32 = 12.;
const TITLE_H: f32 = 30.;
const NUMBER_GAP: f32 = 18.;
const MIN_CODE_W: f32 = 300.;
const SIGNATURE: &str = "Litebrisk IDE";

/// What to draw around the code.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Options {
    pub title: bool,
    pub numbers: bool,
    pub signature: bool,
}

/// Text ready to draw: its shape, a color for each byte range, and where its baseline starts.
struct Text {
    line: Arc<LineLayout>,
    colors: Vec<(std::ops::Range<usize>, Rgba)>,
    color: Rgba,
    x: f32,
    baseline: f32,
}

/// Everything the background thread needs.
pub struct Card {
    texts: Vec<Text>,
    fonts: Arc<TextSystem>,
    w: f32,
    h: f32,
    /// The card in the picture: x, y, width, height.
    card: [f32; 4],
    backdrop: [Rgba; 2],
    fill: Rgba,
    border: Rgba,
    /// A card on a dark backdrop needs a deeper shadow to stand out.
    shadow: f32,
}

fn mix(a: Hsla, b: Hsla, t: f32) -> Rgba {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    let m = |x: f32, y: f32| x + (y - x) * t;
    Rgba { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: 1. }
}

impl Card {
    /// Shapes the texts and places them. `first` is the number of the first line.
    pub fn new(lines: &[PictureLine], first: usize, title: Option<&str>, options: Options, window: &Window, cx: &gpui::App) -> Card {
        let system = window.text_system();
        let shape = |text: &str, family: SharedString, size: f32| {
            let run = TextRun { len: text.len(), font: font(family), color: Theme::text(), background_color: None, underline: None, strikethrough: None };
            system.layout_line(text, px(size), &[run], None)
        };
        let mono: SharedString = settings::editor_font().into();
        let ui: SharedString = ui_font().into();
        let title = title.filter(|_| options.title);
        let code: Vec<Arc<LineLayout>> = lines.iter().map(|l| shape(&l.text, mono.clone(), CODE)).collect();
        let numbers: Vec<Arc<LineLayout>> =
            if options.numbers { (first..first + lines.len()).map(|n| shape(&n.to_string(), mono.clone(), CODE)).collect() } else { Vec::new() };
        let width = |v: &[Arc<LineLayout>]| v.iter().map(|l| f32::from(l.width)).fold(0., f32::max);
        let gutter = if options.numbers { width(&numbers).ceil() + NUMBER_GAP } else { 0. };
        let name = title.map(|t| shape(t, ui.clone(), 13.));
        let inner = (gutter + width(&code)).max(name.as_ref().map_or(0., |n| f32::from(n.width))).max(MIN_CODE_W).ceil();
        let top = if name.is_some() { TITLE_H } else { 0. };
        let card = [MARGIN, MARGIN, inner + 2. * PAD, top + lines.len() as f32 * LINE_H + 2. * PAD - 4.];

        let rgb = |c: Hsla| mix(c, c, 0.);
        // The baseline that centers a line of text in a row.
        let baseline = |l: &LineLayout, top: f32, h: f32| top + (h - f32::from(l.ascent) - f32::from(l.descent)) / 2. + f32::from(l.ascent);
        let mut texts = Vec::new();
        let x = card[0] + PAD;
        if let Some(n) = name {
            let y = baseline(&n, card[1] + PAD - 8., 20.);
            texts.push(Text { line: n, colors: Vec::new(), color: rgb(Theme::text_muted()), x, baseline: y });
        }
        let row = |i: usize| card[1] + PAD - 2. + top + i as f32 * LINE_H;
        let dim = rgb(Theme::gutter_fg());
        for (i, n) in numbers.into_iter().enumerate() {
            let left = x + gutter - NUMBER_GAP - f32::from(n.width);
            let y = baseline(&n, row(i), LINE_H);
            texts.push(Text { line: n, colors: Vec::new(), color: dim, x: left, baseline: y });
        }
        for (i, (l, line)) in lines.iter().zip(code).enumerate() {
            let y = baseline(&line, row(i), LINE_H);
            let colors = l.colors.iter().map(|(r, k)| (r.clone(), rgb(Theme::syntax(*k)))).collect();
            texts.push(Text { line, colors, color: rgb(Theme::text()), x: x + gutter, baseline: y });
        }
        let backdrop = [mix(Theme::frame(), Theme::accent(), 0.30), mix(Theme::frame(), Theme::syntax(syntax::Highlight::Constant), 0.30)];
        let (w, h) = (card[2] + 2. * MARGIN, card[3] + 2. * MARGIN);
        if options.signature {
            let l = shape(SIGNATURE, ui, 11.);
            let left = w - MARGIN - f32::from(l.width) - 2.;
            let y = baseline(&l, h - MARGIN + 10., 20.);
            texts.push(Text { line: l, colors: Vec::new(), color: Rgba { a: 0.75, ..rgb(Theme::text_muted()) }, x: left, baseline: y });
        }
        Card {
            texts,
            fonts: cx.text_system().clone(),
            w,
            h,
            card,
            backdrop,
            fill: rgb(Theme::editor_bg()),
            border: rgb(Theme::divider()),
            shadow: if Theme::is_light() { 0.22 } else { 0.5 },
        }
    }

    /// Draws the card. Runs on a background thread.
    pub fn draw(&self) -> Result<image::RgbImage, String> {
        let mut canvas = Canvas::new((self.w * SCALE).ceil() as usize, (self.h * SCALE).ceil() as usize);
        canvas.gradient(self.backdrop[0], self.backdrop[1]);
        let [x, y, w, h] = self.card.map(|v| v * SCALE);
        canvas.shadow([x, y + 10. * SCALE, w, h], RADIUS * SCALE, 22. * SCALE, self.shadow);
        canvas.rounded([x - 1., y - 1., w + 2., h + 2.], RADIUS * SCALE + 1., self.border);
        canvas.rounded([x, y, w, h], RADIUS * SCALE, self.fill);
        for t in &self.texts {
            self.text(&mut canvas, t).map_err(|e| e.to_string())?;
        }
        Ok(canvas.finish())
    }

    fn text(&self, canvas: &mut Canvas, t: &Text) -> gpui::Result<()> {
        for run in &t.line.runs {
            for g in &run.glyphs {
                let at = gpui::point((t.x + f32::from(g.position.x)) * SCALE, (t.baseline + f32::from(g.position.y)) * SCALE);
                let size: Pixels = t.line.font_size;
                let Some(image) = self.fonts.glyph_image(run.font_id, g, size, SCALE, at)? else { continue };
                let color = t.colors.iter().find(|(r, _)| r.contains(&g.index)).map_or(t.color, |c| c.1);
                let step = if g.is_emoji { 4 } else { 1 };
                for (n, p) in image.bytes.chunks_exact(step).enumerate().take(image.width * image.height) {
                    let (x, y) = (image.left + (n % image.width) as i32, image.top + (n / image.width) as i32);
                    let part = |b: u8| b as f32 / 255.;
                    let (c, a) = match p {
                        [b, g, r, a] => (Rgba { r: part(*r), g: part(*g), b: part(*b), a: 1. }, part(*a)),
                        _ => (color, part(p[0]) * color.a),
                    };
                    canvas.blend(x, y, c, a);
                }
            }
        }
        Ok(())
    }
}

/// The picture as a PNG file.
pub fn png(image: &image::RgbImage) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// The picture for the screen, at most `width` pixels wide.
pub fn preview(image: &image::RgbImage, width: u32) -> gpui::RenderImage {
    let (w, h) = image.dimensions();
    let small;
    let shown = if w > width {
        small = image::imageops::resize(image, width.max(1), (h as f32 * width as f32 / w as f32).round().max(1.) as u32, image::imageops::FilterType::Triangle);
        &small
    } else {
        image
    };
    // GPUI's images are BGRA.
    let mut out = image::RgbaImage::new(shown.width(), shown.height());
    for (to, from) in out.pixels_mut().zip(shown.pixels()) {
        *to = image::Rgba([from[2], from[1], from[0], 255]);
    }
    gpui::RenderImage::new(vec![image::Frame::new(out)])
}

/// An opaque picture being painted.
struct Canvas {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

/// The distance from `p` to the edge of a rounded rectangle, negative inside.
fn distance(p: (f32, f32), [x, y, w, h]: [f32; 4], radius: f32) -> f32 {
    let qx = (p.0 - x - w / 2.).abs() - w / 2. + radius;
    let qy = (p.1 - y - h / 2.).abs() - h / 2. + radius;
    qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - radius
}

impl Canvas {
    fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![0; w * h * 3] }
    }

    fn blend(&mut self, x: i32, y: i32, c: Rgba, a: f32) {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h || a <= 0. {
            return;
        }
        let i = (y as usize * self.w + x as usize) * 3;
        for (p, c) in self.px[i..i + 3].iter_mut().zip([c.r, c.g, c.b]) {
            *p = (*p as f32 + (c * 255. - *p as f32) * a.min(1.)).round() as u8;
        }
    }

    /// From the top left to the bottom right corner, with a little noise against bands.
    fn gradient(&mut self, a: Rgba, b: Rgba) {
        let (w, h) = (self.w as f32, self.h as f32);
        for (i, p) in self.px.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let (x, y) = (i % self.w, i / self.w);
            let t = (x as f32 / w + y as f32 / h) / 2.;
            let noise = ((x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77)).wrapping_mul(0xC2B2_AE3D) >> 24;
            let noise = noise as f32 / 255. - 0.5;
            for (p, (a, b)) in p.iter_mut().zip([(a.r, b.r), (a.g, b.g), (a.b, b.b)]) {
                *p = ((a + (b - a) * t) * 255. + noise).round().clamp(0., 255.) as u8;
            }
        }
    }

    /// Runs `f` with the distance to the rectangle's edge for the pixels up to `out` around it.
    fn around(&mut self, r: [f32; 4], radius: f32, out: f32, mut f: impl FnMut(&mut Self, i32, i32, f32)) {
        let [x, y, w, h] = r;
        let range = |from: f32, to: f32, max: usize| (from.floor().max(0.) as usize).min(max)..(to.ceil().max(0.) as usize).min(max);
        for py in range(y - out, y + h + out, self.h) {
            for px in range(x - out, x + w + out, self.w) {
                let d = distance((px as f32 + 0.5, py as f32 + 0.5), r, radius);
                f(self, px as i32, py as i32, d);
            }
        }
    }

    fn rounded(&mut self, r: [f32; 4], radius: f32, c: Rgba) {
        self.around(r, radius, 1., |s, x, y, d| s.blend(x, y, c, (0.5 - d).clamp(0., 1.)));
    }

    fn shadow(&mut self, r: [f32; 4], radius: f32, blur: f32, strength: f32) {
        let black = Rgba { r: 0., g: 0., b: 0., a: 1. };
        self.around(r, radius + blur / 2., blur, |s, x, y, d| {
            let t = ((blur - d) / (2. * blur)).clamp(0., 1.);
            s.blend(x, y, black, strength * t * t * (3. - 2. * t));
        });
    }

    fn finish(self) -> image::RgbImage {
        image::RgbImage::from_raw(self.w as u32, self.h as u32, self.px).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba = Rgba { r: 1., g: 0., b: 0., a: 1. };

    #[test]
    fn rounded_corners_are_smooth_and_clipped() {
        let mut c = Canvas::new(40, 40);
        c.rounded([10., 10., 20., 20.], 6., RED);
        let im = c.finish();
        assert_eq!(im.get_pixel(20, 20).0, [255, 0, 0]);
        assert_eq!(im.get_pixel(20, 10).0, [255, 0, 0]);
        assert_eq!(im.get_pixel(10, 10).0, [0, 0, 0], "the corner is cut");
        assert_eq!(im.get_pixel(9, 20).0, [0, 0, 0]);
        // Partly outside the picture.
        let mut c = Canvas::new(8, 8);
        c.rounded([-5., -5., 100., 100.], 3., RED);
        c.blend(-1, 3, RED, 1.);
        c.blend(3, 8, RED, 1.);
        assert_eq!(c.finish().get_pixel(7, 7).0, [255, 0, 0]);
    }

    #[test]
    fn shadow_fades_out() {
        let mut c = Canvas::new(100, 100);
        c.gradient(RED, RED);
        c.shadow([30., 30., 40., 40.], 4., 20., 0.5);
        let im = c.finish();
        let red = |x, y| im.get_pixel(x, y).0[0];
        assert!(red(50, 50) < red(50, 75) && red(50, 75) < red(50, 85) && red(50, 95) >= 254);
    }

    #[test]
    fn png_and_preview() {
        let mut im = image::RgbImage::new(64, 32);
        im.put_pixel(0, 0, image::Rgb([1, 2, 3]));
        assert!(png(&im).unwrap().starts_with(b"\x89PNG"));
        let p = preview(&im, 100);
        assert_eq!(p.as_bytes(0).unwrap()[..4], [3, 2, 1, 255]);
        assert_eq!(preview(&im, 16).size(0).height.0, 8);
    }
}
