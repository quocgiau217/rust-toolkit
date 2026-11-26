//! imgcli library — the per-image transform pipeline.
//!
//! [`apply`] runs an ordered set of operations on a decoded image:
//! `resize` → `crop` → `grayscale` → `brightness`. The parse/resolve helpers
//! turn CLI-style strings (`"800x600"`, `"x,y,w,h"`) into an [`Ops`].

use anyhow::{anyhow, Context};
use image::{imageops::FilterType, DynamicImage, GenericImageView};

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
}

/// Parse a `WxH` string (e.g. `"800x600"`) into a `(width, height)` pair.
pub fn parse_resize(s: &str) -> anyhow::Result<(u32, u32)> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .ok_or_else(|| anyhow!("--resize expects WxH (e.g. 800x600), got {s:?}"))?;
    let w: u32 = w
        .trim()
        .parse()
        .with_context(|| format!("invalid width in --resize {s:?}"))?;
    let h: u32 = h
        .trim()
        .parse()
        .with_context(|| format!("invalid height in --resize {s:?}"))?;
    if w == 0 || h == 0 {
        return Err(anyhow!("--resize dimensions must be non-zero, got {s:?}"));
    }
    Ok((w, h))
}

/// Parse a `x,y,w,h` crop string into a 4-tuple.
pub fn parse_crop(s: &str) -> anyhow::Result<(u32, u32, u32, u32)> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        return Err(anyhow!("--crop expects x,y,w,h (4 values), got {s:?}"));
    }
    let mut vals = [0u32; 4];
    for (i, p) in parts.iter().enumerate() {
        vals[i] = p
            .parse()
            .with_context(|| format!("invalid number {p:?} in --crop {s:?}"))?;
    }
    if vals[2] == 0 || vals[3] == 0 {
        return Err(anyhow!("--crop width/height must be non-zero, got {s:?}"));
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
) -> anyhow::Result<Option<ResizeSpec>> {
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

/// Apply `ops` to `img` in order: resize → crop → grayscale → brightness.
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

    img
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
}
