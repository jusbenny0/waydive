//! Coordinate spaces (see `src/waydive/geometry.py` for the full explanation):
//! global logical (KWin), window-local logical (AT-SPI on Wayland), image pixels.

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Python's `round` rounds half to even; keep the same results.
fn round_py(v: f64) -> i64 {
    let r = v.round();
    if (v - v.trunc()).abs() == 0.5 && (r as i64) % 2 != 0 {
        (r - v.signum()) as i64
    } else {
        r as i64
    }
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn center(&self) -> (i64, i64) {
        (round_py(self.x + self.w / 2.0), round_py(self.y + self.h / 2.0))
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
    pub fn contains(&self, px: f64, py: f64) -> bool {
        self.x <= px && px < self.x + self.w && self.y <= py && py < self.y + self.h
    }
    pub fn translate(&self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

/// Where a window's client area sits in global logical space. The titlebar
/// height is KWin frame height minus the AT-SPI client height (heuristic).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowFrame {
    pub frame: Rect,
    pub client_width: Option<f64>,
    pub client_height: Option<f64>,
}

impl WindowFrame {
    pub fn client_origin(&self) -> (f64, f64) {
        let top = match self.client_height {
            Some(h) if h > 0.0 => (self.frame.h - h).max(0.0),
            _ => 0.0,
        };
        let left = match self.client_width {
            Some(w) if w > 0.0 => ((self.frame.w - w) / 2.0).max(0.0),
            _ => 0.0,
        };
        (self.frame.x + left, self.frame.y + top)
    }
    pub fn local_to_global(&self, r: Rect) -> Rect {
        let (ox, oy) = self.client_origin();
        r.translate(ox, oy)
    }
}

/// Qwen-VL style 0..1000 grid -> pixels of the image that was sent.
pub fn norm1000_to_pixels(nx: f64, ny: f64, width: f64, height: f64) -> (f64, f64) {
    (nx / 1000.0 * width, ny / 1000.0 * height)
}

/// Point in the image the model saw -> global logical coordinates.
pub fn image_point_to_global(px: f64, py: f64, sent_size: (u32, u32), captured: Rect) -> Option<(i64, i64)> {
    let (sw, sh) = sent_size;
    if sw == 0 || sh == 0 {
        return None;
    }
    let gx = captured.x + px * captured.w / sw as f64;
    let gy = captured.y + py * captured.h / sh as f64;
    Some((round_py(gx), round_py(gy)))
}

/// Qwen2-VL / UI-TARS reference resize: sides multiples of `factor`, total
/// pixels within [min_pixels, max_pixels], aspect ratio kept.
pub fn smart_resize(width: u32, height: u32, factor: u32, min_pixels: u64, max_pixels: u64) -> Option<(u32, u32)> {
    if width == 0 || height == 0 {
        return None;
    }
    let f = factor as f64;
    let (w, h) = (width as f64, height as f64);
    let mut h_bar = f.max(round_py(h / f) as f64 * f);
    let mut w_bar = f.max(round_py(w / f) as f64 * f);
    if h_bar * w_bar > max_pixels as f64 {
        let beta = ((h * w) / max_pixels as f64).sqrt();
        h_bar = f.max((h / beta / f).floor() * f);
        w_bar = f.max((w / beta / f).floor() * f);
    } else if h_bar * w_bar < min_pixels as f64 {
        let beta = (min_pixels as f64 / (h * w)).sqrt();
        h_bar = (h * beta / f).ceil() * f;
        w_bar = (w * beta / f).ceil() * f;
    }
    Some((w_bar as u32, h_bar as u32))
}

pub fn smart_resize_default(width: u32, height: u32) -> Option<(u32, u32)> {
    smart_resize(width, height, 28, 56 * 56, 1280 * 28 * 28)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_frame_titlebar_offset() {
        // Observed: KWin frame 1154.4x663.2 at (446,286); AT-SPI client 1154x635.
        let wf = WindowFrame { frame: Rect::new(446.0, 286.0, 1154.4, 663.2), client_width: Some(1154.0), client_height: Some(635.0) };
        let (ox, oy) = wf.client_origin();
        assert_eq!(((oy - 286.0) * 10.0).round() / 10.0, 28.2);
        let g = wf.local_to_global(Rect::new(149.0, 46.0, 96.0, 30.0));
        assert_eq!(g.center(), (round_py(ox + 197.0), round_py(oy + 61.0)));
    }

    #[test]
    fn image_point_with_scale_and_resize() {
        let area = Rect::new(446.0, 286.0, 1154.0, 663.0);
        assert_eq!(image_point_to_global(0.0, 0.0, (1154, 663), area), Some((446, 286)));
        assert_eq!(image_point_to_global(100.0, 50.0, (577, 331), area), Some((646, 386)));
        assert_eq!(image_point_to_global(1.0, 1.0, (0, 10), area), None);
    }

    #[test]
    fn norm1000() {
        assert_eq!(norm1000_to_pixels(500.0, 1000.0, 1280.0, 720.0), (640.0, 720.0));
    }

    #[test]
    fn smart_resize_multiple_of_28_and_budget() {
        let (w, h) = smart_resize_default(2560, 1545).unwrap();
        assert!(w % 28 == 0 && h % 28 == 0);
        assert!((w as u64) * (h as u64) <= 1280 * 28 * 28);
        assert!((w as f64 / h as f64 - 2560.0 / 1545.0).abs() < 0.05);
    }

    #[test]
    fn python_rounding() {
        assert_eq!(round_py(2.5), 2);
        assert_eq!(round_py(3.5), 4);
        assert_eq!(round_py(-2.5), -2);
        assert_eq!(round_py(2.6), 3);
    }
}
