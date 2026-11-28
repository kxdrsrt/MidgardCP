//! Guild emblems: the client uploads a zlib-compressed BMP (24×24, older clients) or GIF; rAthena stores it as is
//! (`clif.cpp`, `clif_validate_emblem`). Magenta is the transparent colour, as for item icons.

use std::io::Read;

use image::{ImageFormat, Rgba};

/// Largest inflated emblem accepted (a 24×24 BMP is ~2 KiB; GIF emblems are a little larger).
const MAX_INFLATED: u64 = 256 * 1024;

/// Compressed emblem → lossless WebP with transparency, or `None` if it is not a BMP/GIF of sane size.
pub fn emblem_webp(compressed: &[u8]) -> Option<Vec<u8>> {
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(compressed)
        .take(MAX_INFLATED + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() as u64 > MAX_INFLATED {
        return None;
    }
    let format = match raw.get(..3)? {
        [b'B', b'M', _] => ImageFormat::Bmp,
        b"GIF" => ImageFormat::Gif,
        _ => return None,
    };
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(&raw), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(256);
    limits.max_image_height = Some(256);
    reader.limits(limits);
    let mut img = reader.decode().ok()?.to_rgba8();
    for p in img.pixels_mut() {
        let Rgba([r, g, b, _]) = *p;
        if r >= 0xf8 && g <= 0x08 && b >= 0xf8 {
            *p = Rgba([0, 0, 0, 0]);
        }
    }
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out)
        .encode(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// What the client sends: zlib(BMP).
    pub fn client_emblem() -> Vec<u8> {
        let mut img = image::RgbImage::from_pixel(24, 24, image::Rgb([255, 0, 255]));
        for x in 6..18 {
            for y in 6..18 {
                img.put_pixel(x, y, image::Rgb([220, 40, 30]));
            }
        }
        let mut bmp = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut bmp), ImageFormat::Bmp)
            .unwrap();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&bmp).unwrap();
        z.finish().unwrap()
    }

    #[test]
    fn bmp_emblem_with_magenta_background() {
        let webp = emblem_webp(&client_emblem()).unwrap();
        let img = image::load_from_memory(&webp).unwrap().to_rgba8();
        assert_eq!((img.width(), img.height()), (24, 24));
        assert_eq!(img.get_pixel(0, 0)[3], 0, "magenta is transparent");
        assert_eq!(img.get_pixel(12, 12), &Rgba([220, 40, 30, 255]));
    }

    #[test]
    fn garbage_and_bombs_are_refused() {
        assert!(emblem_webp(b"not zlib").is_none());
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(b"BM").unwrap();
        z.write_all(&vec![0u8; 10 * 1024 * 1024]).unwrap();
        assert!(
            emblem_webp(&z.finish().unwrap()).is_none(),
            "10 MiB inflated"
        );
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(b"<svg/>").unwrap();
        assert!(emblem_webp(&z.finish().unwrap()).is_none());
    }
}
