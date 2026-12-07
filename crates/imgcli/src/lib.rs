//! imgcli library — the per-image transform pipeline.
//!
//! [`apply`] runs an ordered set of operations on a decoded image:
//! `resize` → `crop` → color adjustments → denoise/white-balance → orientation → `sharpen`. The parse/resolve helpers
//! turn CLI-style strings (`"800x600"`, `"x,y,w,h"`) into an [`Ops`].

use image::{imageops::FilterType, DynamicImage, GenericImageView};
use serde::Serialize;

/// How a resize should be computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeSpec {
    /// Exact width x height (aspect ratio not preserved).
    Exact(u32, u32),
    /// Fixed width; height derived to preserve aspect ratio.
    Width(u32),
    /// Fixed height; width derived to preserve aspect ratio.
    Height(u32),
}

/// A fully-resolved, thread-safe description of the work to apply per image.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ops {
    pub resize: Option<ResizeSpec>,
    pub crop: Option<(u32, u32, u32, u32)>,
    pub grayscale: bool,
    pub brightness: Option<i32>,
    /// Contrast adjustment in the -100..=100 range.
    pub contrast: Option<i32>,
    /// Clockwise rotation; accepted values are 0, 90, 180, and 270 degrees.
    pub rotate: Option<u16>,
    pub flip_horizontal: bool,
    pub flip_vertical: bool,
    /// Apply a mild unsharp mask after other pixel adjustments.
    pub sharpen: bool,
    /// Apply a restrained denoise pass for sensor/compression noise.
    pub denoise: bool,
    /// Correct color cast using a gray-world white-balance estimate.
    pub white_balance: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct QualityMetrics {
    pub mean_luma: f32,
    pub sharpness: f32,
    pub likely_blurred: bool,
    pub likely_shaken: bool,
    pub too_dark: bool,
}

/// Read the EXIF orientation tag from a JPEG APP1 segment, if present.
pub fn jpeg_exif_orientation(bytes: &[u8]) -> Option<u16> {
    let exif = jpeg_exif_payload(bytes)?;
    tiff_orientation(exif)
}

/// Extract JPEG EXIF payload (including the `Exif\0\0` identifier).
pub fn jpeg_exif_payload(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.get(..2)? != [0xff, 0xd8] {
        return None;
    }
    let mut at = 2;
    while at + 4 <= bytes.len() && bytes[at] == 0xff {
        let marker = bytes[at + 1];
        if marker == 0xda || marker == 0xd9 {
            break;
        }
        let length = usize::from(u16::from_be_bytes([
            *bytes.get(at + 2)?,
            *bytes.get(at + 3)?,
        ]));
        if length < 2 || at.checked_add(2 + length)? > bytes.len() {
            return None;
        }
        if marker == 0xe1 {
            let payload = &bytes[at + 4..at + 2 + length];
            if payload.starts_with(b"Exif\0\0") {
                return Some(payload);
            }
        }
        at += 2 + length;
    }
    None
}

fn tiff_orientation(exif: &[u8]) -> Option<u16> {
    let tiff = exif.strip_prefix(b"Exif\0\0").unwrap_or(exif);
    let little = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |offset: usize| -> Option<u16> {
        let bytes: [u8; 2] = tiff.get(offset..offset + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let u32_at = |offset: usize| -> Option<u32> {
        let bytes: [u8; 4] = tiff.get(offset..offset + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    if u16_at(2)? != 42 {
        return None;
    }
    let ifd = usize::try_from(u32_at(4)?).ok()?;
    let count = usize::from(u16_at(ifd)?);
    for index in 0..count {
        let entry = ifd.checked_add(2 + index.checked_mul(12)?)?;
        if u16_at(entry)? == 0x0112 {
            let value = u16_at(entry + 8)?;
            return (1..=8).contains(&value).then_some(value);
        }
    }
    None
}

pub fn apply_exif_orientation(img: DynamicImage, orientation: u16) -> DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

/// Why an option string was rejected. `Display` is the CLI (English) wording;
/// callers with another audience (the web API) match on the variant instead
/// of parsing the message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OptionError {
    #[error("--resize expects WxH (e.g. 800x600), got {0:?}")]
    ResizeFormat(String),
    #[error("invalid {axis} in --resize {input:?}")]
    ResizeNumber { axis: Axis, input: String },
    #[error("--resize dimensions must be non-zero, got {0:?}")]
    ResizeZero(String),
    #[error("--crop expects x,y,w,h (4 values), got {0:?}")]
    CropFormat(String),
    #[error("invalid number {value:?} in --crop {input:?}")]
    CropNumber { value: String, input: String },
    #[error("--crop width/height must be non-zero, got {0:?}")]
    CropZero(String),
}

/// Which side of a `WxH` value was bad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Width,
    Height,
}

impl std::fmt::Display for Axis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Axis::Width => "width",
            Axis::Height => "height",
        })
    }
}

/// Parse a `WxH` string (e.g. `"800x600"`) into a `(width, height)` pair.
pub fn parse_resize(s: &str) -> Result<(u32, u32), OptionError> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .ok_or_else(|| OptionError::ResizeFormat(s.to_string()))?;
    let num = |v: &str, axis| {
        v.trim()
            .parse::<u32>()
            .map_err(|_| OptionError::ResizeNumber {
                axis,
                input: s.to_string(),
            })
    };
    let (w, h) = (num(w, Axis::Width)?, num(h, Axis::Height)?);
    if w == 0 || h == 0 {
        return Err(OptionError::ResizeZero(s.to_string()));
    }
    Ok((w, h))
}

/// Parse a `x,y,w,h` crop string into a 4-tuple.
pub fn parse_crop(s: &str) -> Result<(u32, u32, u32, u32), OptionError> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        return Err(OptionError::CropFormat(s.to_string()));
    }
    let mut vals = [0u32; 4];
    for (i, p) in parts.iter().enumerate() {
        vals[i] = p.parse().map_err(|_| OptionError::CropNumber {
            value: p.to_string(),
            input: s.to_string(),
        })?;
    }
    if vals[2] == 0 || vals[3] == 0 {
        return Err(OptionError::CropZero(s.to_string()));
    }
    Ok((vals[0], vals[1], vals[2], vals[3]))
}

/// Resolve the `--resize`/`--width`/`--height` flags into a single spec.
///
/// `--resize WxH` wins when present. Otherwise width and/or height build the
/// spec: both → exact, one only → aspect-preserving along that axis.
pub fn resolve_resize(
    resize: Option<&str>,
    width: Option<u32>,
    height: Option<u32>,
) -> Result<Option<ResizeSpec>, OptionError> {
    if let Some(r) = resize {
        let (w, h) = parse_resize(r)?;
        return Ok(Some(ResizeSpec::Exact(w, h)));
    }
    Ok(match (width, height) {
        (Some(w), Some(h)) => Some(ResizeSpec::Exact(w, h)),
        (Some(w), None) => Some(ResizeSpec::Width(w)),
        (None, Some(h)) => Some(ResizeSpec::Height(h)),
        (None, None) => None,
    })
}

/// Apply `ops` in order: resize → crop → grayscale → brightness → contrast → denoise/white-balance → rotate → flip → sharpen.
pub fn apply(mut img: DynamicImage, ops: &Ops) -> DynamicImage {
    if let Some(spec) = ops.resize {
        let (ow, oh) = img.dimensions();
        let (nw, nh) = match spec {
            ResizeSpec::Exact(w, h) => (w, h),
            ResizeSpec::Width(w) => {
                let h = ((oh as u64 * w as u64) / ow.max(1) as u64).max(1) as u32;
                (w, h)
            }
            ResizeSpec::Height(h) => {
                let w = ((ow as u64 * h as u64) / oh.max(1) as u64).max(1) as u32;
                (w, h)
            }
        };
        img = img.resize_exact(nw, nh, FilterType::Lanczos3);
    }

    if let Some((x, y, w, h)) = ops.crop {
        img = img.crop_imm(x, y, w, h);
    }

    if ops.grayscale {
        img = img.grayscale();
    }

    if let Some(delta) = ops.brightness {
        img = img.brighten(delta);
    }

    if let Some(delta) = ops.contrast {
        img = img.adjust_contrast(delta as f32);
    }

    if ops.denoise {
        img = img.blur(0.7);
    }

    if ops.white_balance {
        img = gray_world_balance(img);
    }

    match ops.rotate {
        Some(90) => img = img.rotate90(),
        Some(180) => img = img.rotate180(),
        Some(270) => img = img.rotate270(),
        _ => {}
    }

    if ops.flip_horizontal {
        img = img.fliph();
    }
    if ops.flip_vertical {
        img = img.flipv();
    }

    if ops.sharpen {
        // A restrained unsharp mask makes edges clearer without pretending to
        // recover detail that was lost to severe blur or low resolution.
        img = img.unsharpen(1.0, 2);
    }

    img
}

fn gray_world_balance(img: DynamicImage) -> DynamicImage {
    let mut rgba = img.to_rgba8();
    let mut sums = [0u64; 3];
    let count = u64::from(rgba.width()) * u64::from(rgba.height()).max(1);
    for pixel in rgba.pixels() {
        for (i, value) in pixel.0[..3].iter().enumerate() {
            sums[i] += u64::from(*value);
        }
    }
    let target = (sums.iter().sum::<u64>() as f32 / 3.0 / count as f32).max(1.0);
    let gains = [
        target / (sums[0] as f32 / count as f32).max(1.0),
        target / (sums[1] as f32 / count as f32).max(1.0),
        target / (sums[2] as f32 / count as f32).max(1.0),
    ];
    for pixel in rgba.pixels_mut() {
        for (i, value) in pixel.0[..3].iter_mut().enumerate() {
            *value = (f32::from(*value) * gains[i]).clamp(0.0, 255.0) as u8;
        }
    }
    DynamicImage::ImageRgba8(rgba)
}

/// Estimate image quality from luminance and local edge energy. It is a diagnostic,
/// not a promise that a blurred image can be restored.
pub fn analyze_quality(img: &DynamicImage) -> QualityMetrics {
    let gray = img.to_luma8();
    let width = gray.width();
    let height = gray.height();
    let count = width.saturating_mul(height).max(1) as f32;
    let mean_luma = gray.pixels().map(|p| f32::from(p[0])).sum::<f32>() / count;
    if width < 3 || height < 3 {
        return QualityMetrics {
            mean_luma,
            sharpness: 0.0,
            likely_blurred: true,
            likely_shaken: false,
            too_dark: mean_luma < 60.0,
        };
    }
    let mut lap_sum = 0.0f32;
    let mut lap_sq = 0.0f32;
    let mut horizontal = 0.0f32;
    let mut vertical = 0.0f32;
    let mut samples = 0.0f32;
    for y in 1..height - 1 {
        for x in 1..width - 1 {
            let p = |xx: u32, yy: u32| f32::from(gray.get_pixel(xx, yy)[0]);
            let lap = 4.0 * p(x, y) - p(x - 1, y) - p(x + 1, y) - p(x, y - 1) - p(x, y + 1);
            lap_sum += lap;
            lap_sq += lap * lap;
            horizontal += (p(x + 1, y) - p(x - 1, y)).abs();
            vertical += (p(x, y + 1) - p(x, y - 1)).abs();
            samples += 1.0;
        }
    }
    let sharpness = (lap_sq / samples - (lap_sum / samples).powi(2)).max(0.0);
    let imbalance = (horizontal / vertical.max(1.0)).max(vertical / horizontal.max(1.0));
    QualityMetrics {
        mean_luma,
        sharpness,
        likely_blurred: sharpness < 90.0,
        likely_shaken: sharpness < 180.0 && imbalance > 2.2,
        too_dark: mean_luma < 60.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_resize_ok() {
        assert_eq!(parse_resize("800x600").unwrap(), (800, 600));
        assert_eq!(parse_resize("32X32").unwrap(), (32, 32));
        assert_eq!(parse_resize(" 10 x 20 ").unwrap(), (10, 20));
    }

    #[test]
    fn parse_resize_rejects_bad() {
        assert!(parse_resize("800").is_err());
        assert!(parse_resize("0x10").is_err());
        assert!(parse_resize("axb").is_err());
    }

    #[test]
    fn errors_are_typed() {
        assert_eq!(
            parse_resize("800"),
            Err(OptionError::ResizeFormat("800".into()))
        );
        assert!(matches!(
            parse_resize("10xq"),
            Err(OptionError::ResizeNumber {
                axis: Axis::Height,
                ..
            })
        ));
        assert_eq!(
            parse_crop("1,2,0,4"),
            Err(OptionError::CropZero("1,2,0,4".into()))
        );
        assert!(matches!(
            parse_crop("1,b,3,4"),
            Err(OptionError::CropNumber { value, .. }) if value == "b"
        ));
        // The CLI wording is unchanged.
        assert_eq!(
            parse_crop("1,2,3").unwrap_err().to_string(),
            "--crop expects x,y,w,h (4 values), got \"1,2,3\""
        );
    }

    #[test]
    fn parse_crop_ok() {
        assert_eq!(parse_crop("1,2,3,4").unwrap(), (1, 2, 3, 4));
        assert_eq!(parse_crop(" 0, 0, 16, 16 ").unwrap(), (0, 0, 16, 16));
    }

    #[test]
    fn parse_crop_rejects_bad() {
        assert!(parse_crop("1,2,3").is_err());
        assert!(parse_crop("1,2,0,4").is_err());
        assert!(parse_crop("a,b,c,d").is_err());
    }

    #[test]
    fn resolve_resize_precedence() {
        assert_eq!(
            resolve_resize(Some("4x8"), Some(100), Some(200)).unwrap(),
            Some(ResizeSpec::Exact(4, 8))
        );
        assert_eq!(
            resolve_resize(None, Some(50), None).unwrap(),
            Some(ResizeSpec::Width(50))
        );
        assert_eq!(
            resolve_resize(None, None, Some(50)).unwrap(),
            Some(ResizeSpec::Height(50))
        );
        assert_eq!(resolve_resize(None, None, None).unwrap(), None);
    }

    #[test]
    fn sharpen_increases_edge_contrast_while_disabled_is_unchanged() {
        let input = DynamicImage::ImageLuma8(image::GrayImage::from_fn(17, 9, |x, _| {
            let value = match x {
                0..=5 => 32,
                6 => 72,
                7 => 112,
                8 => 152,
                9 => 192,
                _ => 224,
            };
            image::Luma([value])
        }));
        let untouched = apply(input.clone(), &Ops::default());
        assert_eq!(untouched, input);

        let sharpened = apply(
            input.clone(),
            &Ops {
                sharpen: true,
                ..Ops::default()
            },
        );
        let before = input.to_luma8();
        let after = sharpened.to_luma8();
        let before_edge =
            i16::from(before.get_pixel(5, 4)[0]) - i16::from(before.get_pixel(6, 4)[0]);
        let after_edge = i16::from(after.get_pixel(5, 4)[0]) - i16::from(after.get_pixel(6, 4)[0]);
        assert!(
            after_edge.abs() > before_edge.abs(),
            "{before_edge} -> {after_edge}"
        );
    }

    #[test]
    fn detects_dark_and_low_detail_images_and_applies_white_balance() {
        let dark = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            12,
            12,
            image::Rgb([10, 10, 10]),
        ));
        let metrics = analyze_quality(&dark);
        assert!(metrics.too_dark);
        assert!(metrics.likely_blurred);
        let cast =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([180, 90, 45])));
        let balanced = apply(
            cast.clone(),
            &Ops {
                white_balance: true,
                ..Ops::default()
            },
        )
        .to_rgb8();
        let channel_means = (0..3)
            .map(|channel| {
                balanced
                    .pixels()
                    .map(|p| u32::from(p[channel]))
                    .sum::<u32>()
                    / 64
            })
            .collect::<Vec<_>>();
        assert!(channel_means[0].abs_diff(channel_means[2]) <= 1);
        let noisy = DynamicImage::ImageRgb8(image::RgbImage::from_fn(12, 12, |x, y| {
            image::Rgb([if (x + y) % 2 == 0 { 0 } else { 255 }; 3])
        }));
        let smooth = apply(
            noisy.clone(),
            &Ops {
                denoise: true,
                ..Ops::default()
            },
        );
        assert_ne!(smooth, noisy);
    }

    #[test]
    fn reads_jpeg_exif_orientation_and_normalizes_dimensions() {
        let mut tiff = b"II".to_vec();
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&6u16.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let mut exif = b"Exif\0\0".to_vec();
        exif.extend_from_slice(&tiff);
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
        jpeg.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        jpeg.extend_from_slice(&exif);
        jpeg.extend_from_slice(&[0xff, 0xd9]);
        assert_eq!(jpeg_exif_orientation(&jpeg), Some(6));
        let image =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(3, 2, image::Rgb([1, 2, 3])));
        assert_eq!(apply_exif_orientation(image, 6).dimensions(), (2, 3));
    }

    #[test]
    fn contrast_adjusts_pixels_and_rotation_swaps_dimensions() {
        let input = DynamicImage::ImageLuma8(image::GrayImage::from_fn(3, 2, |x, y| {
            image::Luma([(x as u8 + y as u8 * 3) * 40])
        }));
        let contrasted = apply(
            input.clone(),
            &Ops {
                contrast: Some(35),
                ..Ops::default()
            },
        );
        assert_ne!(contrasted, input);

        let rotated = apply(
            input,
            &Ops {
                rotate: Some(90),
                ..Ops::default()
            },
        );
        assert_eq!(rotated.dimensions(), (2, 3));
    }

    #[test]
    fn horizontal_and_vertical_flips_are_independent() {
        let input = DynamicImage::ImageLuma8(image::GrayImage::from_fn(3, 2, |x, y| {
            image::Luma([(x + y * 3) as u8])
        }));
        let horizontal = apply(
            input.clone(),
            &Ops {
                flip_horizontal: true,
                ..Ops::default()
            },
        );
        assert_eq!(horizontal.get_pixel(0, 0), input.get_pixel(2, 0));
        let vertical = apply(
            input.clone(),
            &Ops {
                flip_vertical: true,
                ..Ops::default()
            },
        );
        assert_eq!(vertical.get_pixel(0, 0), input.get_pixel(0, 1));
    }
}
