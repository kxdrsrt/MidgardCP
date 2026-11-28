//! Pictures staff upload one by one for items and monsters the client does not have (custom content): PNG, BMP, GIF
//! or WebP → lossless WebP. Pictures without an alpha channel use the client's magenta key colour for transparency,
//! like the client's own BMPs.

use image::{ImageFormat, Rgba};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PictureError {
    #[error("not a PNG, BMP, GIF or WebP picture")]
    Format,
    #[error("{width}×{height} is larger than {max_width}×{max_height}")]
    TooLarge {
        width: u32,
        height: u32,
        max_width: u32,
        max_height: u32,
    },
}

/// Decodes `bytes` and encodes it as lossless WebP; at most `max` pixels wide and high (checked before decoding).
pub fn picture_webp(bytes: &[u8], max: (u32, u32)) -> Result<Vec<u8>, PictureError> {
    let format = image::guess_format(bytes).map_err(|_| PictureError::Format)?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Bmp | ImageFormat::Gif | ImageFormat::WebP
    ) {
        return Err(PictureError::Format);
    }
    let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let (width, height) = reader.into_dimensions().map_err(|_| PictureError::Format)?;
    if width > max.0 || height > max.1 {
        return Err(PictureError::TooLarge {
            width,
            height,
            max_width: max.0,
            max_height: max.1,
        });
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max.0);
    limits.max_image_height = Some(max.1);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| PictureError::Format)?;
    let keyed = !decoded.color().has_alpha();
    let mut img = decoded.to_rgba8();
    if keyed {
        for p in img.pixels_mut() {
            let Rgba([r, g, b, _]) = *p;
            if r >= 0xf8 && g <= 0x08 && b >= 0xf8 {
                *p = Rgba([0, 0, 0, 0]);
            }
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
        .map_err(|_| PictureError::Format)?;
    Ok(out)
}

/// A screenshot attached to a support ticket, re-encoded as lossless WebP: metadata (EXIF, GPS) and anything hidden
/// after or inside the file do not survive. PNG, JPEG, GIF (first frame) or WebP; the size is checked before decoding.
pub struct Attachment {
    pub webp: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Longest side and pixel count an attachment may have (a 4K screenshot fits).
pub const ATTACHMENT_MAX_SIDE: u32 = 4096;
pub const ATTACHMENT_MAX_PIXELS: u64 = 4096 * 2304;

pub fn attachment_webp(bytes: &[u8]) -> Result<Attachment, PictureError> {
    let format = image::guess_format(bytes).map_err(|_| PictureError::Format)?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
    ) {
        return Err(PictureError::Format);
    }
    let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let (width, height) = reader.into_dimensions().map_err(|_| PictureError::Format)?;
    if width == 0
        || height == 0
        || width > ATTACHMENT_MAX_SIDE
        || height > ATTACHMENT_MAX_SIDE
        || u64::from(width) * u64::from(height) > ATTACHMENT_MAX_PIXELS
    {
        return Err(PictureError::TooLarge {
            width,
            height,
            max_width: ATTACHMENT_MAX_SIDE,
            max_height: ATTACHMENT_MAX_SIDE,
        });
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(ATTACHMENT_MAX_SIDE);
    limits.max_image_height = Some(ATTACHMENT_MAX_SIDE);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let img = reader
        .decode()
        .map_err(|_| PictureError::Format)?
        .to_rgba8();
    let mut webp = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut webp)
        .encode(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|_| PictureError::Format)?;
    Ok(Attachment {
        webp,
        width: img.width(),
        height: img.height(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, RgbImage, RgbaImage};

    fn encode(img: DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), format)
            .unwrap();
        out
    }

    #[test]
    fn magenta_is_transparent_only_without_alpha() {
        let mut rgb = RgbImage::from_pixel(24, 24, image::Rgb([10, 120, 200]));
        rgb.put_pixel(0, 0, image::Rgb([255, 0, 255]));
        let webp = picture_webp(
            &encode(DynamicImage::ImageRgb8(rgb), ImageFormat::Bmp),
            (64, 64),
        )
        .unwrap();
        let back = image::load_from_memory(&webp).unwrap().to_rgba8();
        assert_eq!(back.get_pixel(0, 0)[3], 0);
        assert_eq!(back.get_pixel(5, 5), &Rgba([10, 120, 200, 255]));

        let mut rgba = RgbaImage::from_pixel(24, 24, Rgba([10, 120, 200, 255]));
        rgba.put_pixel(0, 0, Rgba([255, 0, 255, 255]));
        let webp = picture_webp(
            &encode(DynamicImage::ImageRgba8(rgba), ImageFormat::Png),
            (64, 64),
        )
        .unwrap();
        let back = image::load_from_memory(&webp).unwrap().to_rgba8();
        assert_eq!(
            back.get_pixel(0, 0),
            &Rgba([255, 0, 255, 255]),
            "a PNG with alpha keeps its magenta"
        );
    }

    #[test]
    fn size_and_format_are_checked() {
        let big = encode(
            DynamicImage::ImageRgb8(RgbImage::new(100, 30)),
            ImageFormat::Png,
        );
        assert_eq!(
            picture_webp(&big, (64, 64)),
            Err(PictureError::TooLarge {
                width: 100,
                height: 30,
                max_width: 64,
                max_height: 64
            })
        );
        assert_eq!(
            picture_webp(b"<svg onload=alert(1)/>", (64, 64)),
            Err(PictureError::Format)
        );
        assert_eq!(
            picture_webp(b"\x89PNG\r\n\x1a\nbroken", (64, 64)),
            Err(PictureError::Format)
        );
    }

    #[test]
    fn attachments_are_reencoded_without_what_was_appended() {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(40, 20, image::Rgb([10, 200, 30])));
        let mut jpeg = encode(img, ImageFormat::Jpeg);
        // Something hidden after the image (a polyglot) is not carried over.
        jpeg.extend_from_slice(b"<script>alert(1)</script>");
        let a = attachment_webp(&jpeg).unwrap();
        assert_eq!((a.width, a.height), (40, 20));
        assert_eq!(image::guess_format(&a.webp).unwrap(), ImageFormat::WebP);
        assert!(!a.webp.windows(8).any(|w| w == b"<script>"));
    }

    #[test]
    fn attachments_refuse_other_files_and_huge_pictures() {
        assert_eq!(
            attachment_webp(b"%PDF-1.7 hello").err(),
            Some(PictureError::Format)
        );
        let bmp = encode(
            DynamicImage::ImageRgb8(RgbImage::new(2, 2)),
            ImageFormat::Bmp,
        );
        assert_eq!(
            attachment_webp(&bmp).err(),
            Some(PictureError::Format),
            "BMP is not a screenshot format here"
        );
        let wide = encode(
            DynamicImage::ImageRgba8(RgbaImage::new(5000, 1)),
            ImageFormat::Png,
        );
        assert!(matches!(
            attachment_webp(&wide),
            Err(PictureError::TooLarge { .. })
        ));
    }
}
