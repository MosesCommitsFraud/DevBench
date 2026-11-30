//! Pictures for proofs: the screen of this PC, PNG in and out, and a smaller copy for the agent.
//!
//! - Windows: the whole desktop (all monitors) through GDI, at the monitors' real resolution.
//! - Elsewhere: the first of `grim`, `gnome-screenshot`, `import` (ImageMagick) or
//!   `screencapture` (macOS) that works.
//! - `DEVBENCHD_FAKE_SCREEN`: a PNG that stands in for the screen (tests).

use std::path::Path;

use anyhow::{Context, Result, bail};

/// An image, RGBA row by row.
#[derive(Debug, Clone, PartialEq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The longest side of the copy an agent gets to look at.
pub const AGENT_SIDE: u32 = 1568;

/// The screen of this PC.
pub fn screen() -> Result<Rgba> {
    if let Some(fake) = std::env::var_os("DEVBENCHD_FAKE_SCREEN").filter(|f| !f.is_empty()) {
        return decode(&std::fs::read(&fake).with_context(|| format!("reading {}", Path::new(&fake).display()))?);
    }
    imp::screen()
}

pub fn encode(img: &Rgba) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, img.width, img.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header()?;
        w.write_image_data(&img.pixels)?;
    }
    Ok(out)
}

/// A PNG of any color type, as RGBA.
pub fn decode(bytes: &[u8]) -> Result<Rgba> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().context("not a PNG")?;
    let mut buf = vec![0; reader.output_buffer_size().context("a PNG too large")?];
    let info = reader.next_frame(&mut buf).context("reading the PNG")?;
    let data = &buf[..info.buffer_size()];
    let (w, h) = (info.width, info.height);
    let pixels: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => {
            data.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect()
        }
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => bail!("an indexed PNG the decoder did not expand"),
    };
    Ok(Rgba { width: w, height: h, pixels })
}

/// `img` with its longest side at most `side`, each new pixel the average of the ones it covers.
pub fn shrink(img: &Rgba, side: u32) -> Rgba {
    let longest = img.width.max(img.height);
    if longest <= side || img.width == 0 || img.height == 0 {
        return img.clone();
    }
    let w = (img.width as u64 * side as u64 / longest as u64).max(1) as u32;
    let h = (img.height as u64 * side as u64 / longest as u64).max(1) as u32;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let (y0, y1) = (y * img.height / h, ((y + 1) * img.height / h).max(y * img.height / h + 1));
        for x in 0..w {
            let (x0, x1) = (x * img.width / w, ((x + 1) * img.width / w).max(x * img.width / w + 1));
            let mut sum = [0u64; 4];
            for sy in y0..y1.min(img.height) {
                for sx in x0..x1.min(img.width) {
                    let i = ((sy * img.width + sx) * 4) as usize;
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += img.pixels[i + c] as u64;
                    }
                }
            }
            let n = ((y1.min(img.height) - y0) * (x1.min(img.width) - x0)).max(1) as u64;
            let o = ((y * w + x) * 4) as usize;
            for (c, s) in sum.iter().enumerate() {
                pixels[o + c] = (s / n) as u8;
            }
        }
    }
    Rgba { width: w, height: h, pixels }
}

#[cfg(windows)]
mod imp {
    use std::ptr::null_mut;

    use anyhow::{Result, bail};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    use super::Rgba;

    pub fn screen() -> Result<Rgba> {
        // SAFETY: plain GDI calls on handles made and released here; the buffer holds exactly
        // width × height pixels of 4 bytes, which GetDIBits fills for a top-down 32-bit bitmap.
        unsafe {
            // Real pixels, not those of a 96-dpi screen the system scales up.
            let before = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
            let (w, h) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
            if w <= 0 || h <= 0 {
                if !before.is_null() {
                    SetThreadDpiAwarenessContext(before);
                }
                bail!("this session has no screen to take a picture of");
            }
            let screen = GetDC(null_mut());
            let mem = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bitmap);
            let copied = BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY | CAPTUREBLT);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w;
            info.bmiHeader.biHeight = -h; // top-down
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            let mut pixels = vec![0u8; w as usize * h as usize * 4];
            let lines = GetDIBits(mem, bitmap, 0, h as u32, pixels.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
            SelectObject(mem, old);
            DeleteObject(bitmap);
            DeleteDC(mem);
            ReleaseDC(null_mut(), screen);
            if !before.is_null() {
                SetThreadDpiAwarenessContext(before);
            }
            if copied == 0 || lines == 0 {
                bail!("Windows gave no picture of the screen (is the session locked?)");
            }
            for p in pixels.as_chunks_mut::<4>().0 {
                p.swap(0, 2); // BGRA → RGBA
                p[3] = 255;
            }
            Ok(Rgba { width: w as u32, height: h as u32, pixels })
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use anyhow::{Result, bail};

    use super::Rgba;

    pub fn screen() -> Result<Rgba> {
        let file = std::env::temp_dir().join(format!("devbench-screen-{}.png", std::process::id()));
        let f = file.display().to_string();
        let f = f.as_str();
        let tools: [&[&str]; 4] = [
            &["grim", f],
            &["gnome-screenshot", "-f", f],
            &["import", "-window", "root", f],
            &["screencapture", "-x", f],
        ];
        for argv in tools {
            let _ = std::fs::remove_file(&file);
            let ok = std::process::Command::new(argv[0])
                .args(&argv[1..])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if ok && let Ok(bytes) = std::fs::read(&file) {
                let _ = std::fs::remove_file(&file);
                return super::decode(&bytes);
            }
        }
        bail!("No screenshot program worked here (grim, gnome-screenshot, import or screencapture).")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_round_trip_and_a_smaller_copy() {
        // 4 × 2: left half red, right half blue.
        let mut pixels = vec![];
        for _ in 0..2 {
            for x in 0..4 {
                pixels.extend_from_slice(if x < 2 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
            }
        }
        let img = Rgba { width: 4, height: 2, pixels };
        let back = decode(&encode(&img).unwrap()).unwrap();
        assert_eq!(back, img);
        let small = shrink(&img, 2);
        assert_eq!((small.width, small.height), (2, 1));
        assert_eq!(small.pixels, [255, 0, 0, 255, 0, 0, 255, 255]);
        assert_eq!(shrink(&img, 10), img, "small enough already");
    }

    /// Run by hand: `cargo test -p devbenchd --bins this_pcs_screen -- --ignored`. Writes the
    /// picture to the temp folder to look at.
    #[test]
    #[ignore = "takes a picture of this PC's screen"]
    fn this_pcs_screen() {
        let img = screen().unwrap();
        assert!(img.width > 100 && img.height > 100, "{}x{}", img.width, img.height);
        assert!(img.pixels.chunks(4).any(|p| p[0] != 0 || p[1] != 0 || p[2] != 0), "not all black");
        let file = std::env::temp_dir().join("devbench-screen-test.png");
        std::fs::write(&file, encode(&shrink(&img, 800)).unwrap()).unwrap();
        eprintln!("{}x{} -> {}", img.width, img.height, file.display());
    }
}
