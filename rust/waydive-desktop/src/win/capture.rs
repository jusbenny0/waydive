//! Screenshot of the foreground window's rectangle from the screen (GDI).
//! What is on screen is captured, so a window covering it would show; the
//! window is the foreground one, which normally means it is on top.

use std::io::Cursor;
use waydive_core::controller::{Capture, PResult};
use waydive_core::geometry::Rect;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, SRCCOPY,
};

/// Physical pixels of `area` as RGBA.
fn grab(area: Rect) -> PResult<(u32, u32, Vec<u8>)> {
    let (x, y, w, h) = (area.x as i32, area.y as i32, area.w as i32, area.h as i32);
    if w <= 0 || h <= 0 {
        return Err("empty window rectangle".into());
    }
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err("GetDC failed".into());
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let blt = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        SelectObject(mem, old);
        let rows = GetDIBits(mem, bmp, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        blt.map_err(|e| format!("BitBlt: {e}"))?;
        if rows != h {
            return Err(format!("GetDIBits copied {rows} of {h} rows"));
        }
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2); // BGRA -> RGBA
            px[3] = 255;
        }
        Ok((w as u32, h as u32, buf))
    }
}

pub fn capture(area: Rect, max_side: Option<u32>) -> PResult<Capture> {
    let (w, h, rgba) = grab(area)?;
    let img = image::RgbaImage::from_raw(w, h, rgba).ok_or("bad pixel buffer")?;
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    let (png, size, raw_size) = crate::screenshot::resize_png(&png, None, max_side)?;
    // Process is per-monitor DPI aware: window rect and pixels are both physical.
    crate::screenshot::check_scale(raw_size, area, 0.03)?;
    Ok(Capture { png, size, raw_size, area })
}
