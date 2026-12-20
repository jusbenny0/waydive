//! Screenshot fallback through Spectacle (`spectacle -b -n -S -a -o FILE`),
//! as in `screenshot.py`. KWin's ScreenShot2 is restricted to authorised
//! desktop files on Plasma 6; Spectacle is authorised.
//!
//! Improvement over Python: the active window is read before and after the
//! capture; if it changed (a popup, the user switching windows), the capture
//! is rejected instead of mapping clicks onto the wrong window. Seen live on
//! 20. 12. 2026: a panel popup took focus and points landed in the tray.

use std::io::Cursor;
use waydive_core::geometry::Rect;

#[derive(Debug, Clone)]
pub struct Capture {
    /// PNG as sent to a model (possibly resized).
    pub png: Vec<u8>,
    pub size: (u32, u32),
    /// Physical capture size.
    pub raw_size: (u32, u32),
    /// Global logical rectangle shown in the image.
    pub area: Rect,
}

/// The capture must be the logical area times one uniform scale, otherwise
/// every point mapped from it would be off.
pub fn check_scale(raw: (u32, u32), area: Rect, tolerance: f64) -> Result<f64, String> {
    if area.w <= 0.0 || area.h <= 0.0 {
        return Err("empty capture area".into());
    }
    let (sx, sy) = (raw.0 as f64 / area.w, raw.1 as f64 / area.h);
    if (sx - sy).abs() > tolerance * sx.max(sy) || !(0.5..=4.0).contains(&sx) {
        return Err(format!(
            "screenshot {}x{} does not match window {}x{} (scale x {sx:.3}, y {sy:.3})",
            raw.0, raw.1, area.w, area.h
        ));
    }
    Ok(sx)
}

/// Size to send: `target` if given, else shrink so the longer side is at most `max_side`.
pub fn target_size(raw: (u32, u32), target: Option<(u32, u32)>, max_side: Option<u32>) -> (u32, u32) {
    if let Some(t) = target {
        return t;
    }
    match max_side {
        Some(m) if raw.0.max(raw.1) > m => {
            let k = m as f64 / raw.0.max(raw.1) as f64;
            (((raw.0 as f64 * k).round() as u32).max(1), ((raw.1 as f64 * k).round() as u32).max(1))
        }
        _ => raw,
    }
}

pub fn resize_png(data: &[u8], target: Option<(u32, u32)>, max_side: Option<u32>) -> Result<(Vec<u8>, (u32, u32), (u32, u32)), String> {
    let img = image::load_from_memory(data).map_err(|e| e.to_string())?;
    let raw = (img.width(), img.height());
    let size = target_size(raw, target, max_side);
    let img = if size != raw { img.resize_exact(size.0, size.1, image::imageops::FilterType::Lanczos3) } else { img };
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok((out, size, raw))
}

fn spectacle(mode_flag: &str) -> Result<Vec<u8>, String> {
    let dir = std::env::temp_dir().join(format!("waydive-shot-{}-{}", std::process::id(), mode_flag.trim_start_matches('-')));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("shot.png");
    let status = std::process::Command::new("spectacle")
        .args(["-b", "-n", "-S", mode_flag, "-o"])
        .arg(&file)
        .output()
        .map_err(|e| format!("spectacle: {e}"))?;
    let data = std::fs::read(&file).map_err(|e| format!("spectacle wrote nothing ({}): {e}", status.status));
    std::fs::remove_dir_all(&dir).ok();
    data
}

/// Capture the active window; `frame` is its KWin frame geometry.
pub fn capture_active_window(frame: Rect, target: Option<(u32, u32)>, max_side: Option<u32>) -> Result<Capture, String> {
    let (png, size, raw_size) = resize_png(&spectacle("-a")?, target, max_side)?;
    check_scale(raw_size, frame, 0.03)?;
    Ok(Capture { png, size, raw_size, area: frame })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_check() {
        let frame = Rect::new(386.0, 0.0, 762.4, 864.0);
        assert!((check_scale((953, 1080), frame, 0.03).unwrap() - 1.25).abs() < 0.01);
        // a 444x444 popup captured instead of the window: rejected
        assert!(check_scale((555, 555), frame, 0.03).is_err());
        assert!(check_scale((10, 10), Rect::new(0.0, 0.0, 0.0, 5.0), 0.03).is_err());
    }

    #[test]
    fn sizes() {
        assert_eq!(target_size((2560, 1600), None, Some(1280)), (1280, 800));
        assert_eq!(target_size((800, 600), None, Some(1280)), (800, 600));
        assert_eq!(target_size((800, 600), Some((1000, 1000)), Some(10)), (1000, 1000));
    }

    #[test]
    fn png_roundtrip_resize() {
        let img = image::RgbImage::from_pixel(40, 20, image::Rgb([200, 10, 10]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let (out, size, raw) = resize_png(&png, None, Some(10)).unwrap();
        assert_eq!((size, raw), ((10, 5), (40, 20)));
        assert_eq!(image::load_from_memory(&out).unwrap().width(), 10);
    }
}
