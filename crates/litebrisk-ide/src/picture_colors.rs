//! The colors of a picture file, for a theme made from it (workspace/picture_theme_ui.rs).
//! The decoders are the ones gpui shows pictures with.

use i18n::{tr, trf};
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageReader};
use std::path::Path;
use themes::picture::{recipe, Recipe};

/// A picture that takes more than this decoded (some 85 megapixels) is refused: the whole of
/// it is in memory for a moment.
const MAX_BYTES: u64 = 256 << 20;
/// Pixels looked at in each direction, evenly over the picture.
const SAMPLES: u32 = 160;

/// What a theme is made of, from the picture at `path`. Slow for a large picture: not for the
/// UI thread.
pub fn read(path: &Path) -> Result<Recipe, String> {
    let bad = |e: &dyn std::fmt::Display| trf("Cannot read the picture: {error}", &[("error", &e.to_string())]);
    let reader = ImageReader::open(path).and_then(ImageReader::with_guessed_format).map_err(|e| bad(&e))?;
    if reader.format().is_none() {
        return Err(tr("This is not a picture Litebrisk IDE can read (PNG, JPEG, GIF, WebP, BMP, ICO or TIFF)").into());
    }
    let mut decoder = reader.into_decoder().map_err(|e| bad(&e))?;
    let (w, h) = decoder.dimensions();
    if decoder.total_bytes() > MAX_BYTES {
        return Err(trf("The picture is too large ({w} × {h} pixels)", &[("w", &w.to_string()), ("h", &h.to_string())]));
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_BYTES * 2);
    decoder.set_limits(limits).map_err(|e| bad(&e))?;
    let picture = DynamicImage::from_decoder(decoder).map_err(|e| bad(&e))?;
    recipe(sampled(&picture)).ok_or_else(|| tr("The picture is empty: every pixel is transparent").into())
}

fn sampled(p: &DynamicImage) -> impl Iterator<Item = [u8; 4]> + '_ {
    let (w, h) = p.dimensions();
    let (nx, ny) = (w.min(SAMPLES), h.min(SAMPLES));
    // The middle of each part, so a one pixel frame around the picture does not decide.
    let at = |i: u32, n: u32, size: u32| ((u64::from(i) * 2 + 1) * u64::from(size) / (u64::from(n) * 2)) as u32;
    (0..ny).flat_map(move |y| (0..nx).map(move |x| p.get_pixel(at(x, nx, w), at(y, ny, h)).0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn file(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("litebrisk-picture-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d.join(name)
    }

    #[test]
    fn samples_cover_the_picture() {
        for (w, h, n) in [(1, 1, 1), (3, 500, 3 * 160), (161, 2, 160 * 2)] {
            let p = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, 0, 255])));
            assert_eq!(sampled(&p).count(), n, "{w} x {h}");
        }
        let halves = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(1000, 4, |x, _| image::Rgba([if x < 500 { 0 } else { 255 }, 0, 0, 255])));
        assert_eq!(sampled(&halves).filter(|p| p[0] == 0).count(), 80 * 4);
    }

    #[test]
    fn pictures_of_all_sizes_and_what_is_not_one() {
        let one = file("один піксель.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([200, 40, 40, 255])).save(&one).unwrap();
        assert_eq!(read(&one).unwrap().base, 0xc82828);
        let clear = file("clear.png");
        image::RgbaImage::new(5, 5).save(&clear).unwrap();
        assert!(read(&clear).unwrap_err().contains("transparent"));
        let text = file("text.png");
        std::fs::write(&text, "not a picture").unwrap();
        assert!(read(&text).is_err());
        std::fs::write(&text, "").unwrap();
        assert!(read(&text).is_err());
        assert!(read(&file("missing.png")).is_err());
        // Cut in the middle.
        let bytes = std::fs::read(&one).unwrap();
        std::fs::write(&text, &bytes[..bytes.len() / 2]).unwrap();
        assert!(read(&text).is_err());
    }

    /// The header alone says that it is too large: nothing is allocated for it.
    #[test]
    fn a_huge_picture_is_refused() {
        let huge = file("huge.png");
        let mut b = std::fs::read({
            let small = file("small.png");
            image::RgbaImage::new(1, 1).save(&small).unwrap();
            small
        })
        .unwrap();
        b[16..20].copy_from_slice(&60_000u32.to_be_bytes());
        b[20..24].copy_from_slice(&60_000u32.to_be_bytes());
        let crc = crc32(&b[12..29]);
        b[29..33].copy_from_slice(&crc.to_be_bytes());
        std::fs::write(&huge, b).unwrap();
        let e = read(&huge).unwrap_err();
        assert!(e.contains("60000 × 60000"), "{e}");
    }

    fn crc32(data: &[u8]) -> u32 {
        !data.iter().fold(!0u32, |c, b| (0..8).fold(c ^ u32::from(*b), |c, _| if c & 1 == 1 { c >> 1 ^ 0xedb88320 } else { c >> 1 }))
    }
}
