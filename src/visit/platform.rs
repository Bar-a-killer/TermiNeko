//! Operating-system parts of the desktop visit companion.

use std::path::{Path, PathBuf};

use crate::fmt::round_int;

pub fn desktop_error() -> Option<&'static str> {
    if cfg!(windows) {
        None
    } else {
        Some("neko-visit 目前只支援 Windows 桌面。")
    }
}

pub fn discover_wallpaper() -> Option<PathBuf> {
    if let Some(candidate) = std::env::var_os("NEKO_VISIT_WALLPAPER").filter(|c| !c.is_empty()) {
        let path = PathBuf::from(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    windows_wallpaper()
}

#[cfg(windows)]
fn windows_wallpaper() -> Option<PathBuf> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETDESKWALLPAPER, SystemParametersInfoW};
    // SPI_GETDESKWALLPAPER returns a local file; slideshow or dynamic backgrounds
    // may return no usable path, in which case the user chooses an image in the UI.
    let mut buffer = [0u16; 260];
    let ok = unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, buffer.len() as u32, buffer.as_mut_ptr().cast(), 0) };
    if ok == 0 {
        return None;
    }
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    if end == 0 {
        return None;
    }
    let path = PathBuf::from(String::from_utf16_lossy(&buffer[..end]));
    path.is_file().then_some(path)
}

#[cfg(not(windows))]
fn windows_wallpaper() -> Option<PathBuf> {
    None
}

/// The registry values that make `temineko://` links open this executable.
pub fn protocol_values(executable: &Path) -> [(&'static str, &'static str, String); 3] {
    let root = r"Software\Classes\temineko";
    [
        (root, "", "URL:TemiNeko Visit".into()),
        (root, "URL Protocol", String::new()),
        (
            r"Software\Classes\temineko\shell\open\command",
            "",
            format!("\"{}\" \"%1\"", executable.display()),
        ),
    ]
}

/// Register temineko:// for this Windows user, without administrator rights.
pub fn register_windows_protocol(executable: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;
        let executable = std::fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
        // canonicalize adds the \\?\ prefix, which the shell does not accept in commands.
        let shown = executable.display().to_string();
        let executable = PathBuf::from(shown.strip_prefix(r"\\?\").unwrap_or(&shown));
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        for (path, name, value) in protocol_values(&executable) {
            let (key, _) = hkcu.create_subkey(path)?;
            key.set_value(name, &value)?;
        }
    }
    #[cfg(not(windows))]
    let _ = executable;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureBounds {
    pub left: i64,
    pub top: i64,
    pub width: i64,
    pub height: i64,
}

/// Map a screen-local rectangle in logical pixels to native desktop coordinates.
pub fn capture_bounds(rect: (i64, i64, i64, i64), origin: (i64, i64), scale: f64) -> CaptureBounds {
    let (x, y, width, height) = rect;
    CaptureBounds {
        left: origin.0 + round_int(x as f64 * scale) as i64,
        top: origin.1 + round_int(y as f64 * scale) as i64,
        width: 1.max(round_int(width as f64 * scale) as i64),
        height: 1.max(round_int(height as f64 * scale) as i64),
    }
}

/// The primary display: logical origin and size, and its scale factor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

#[cfg(windows)]
pub fn primary_screen() -> Option<Screen> {
    let monitors = xcap::Monitor::all().ok()?;
    let m = monitors.iter().find(|m| m.is_primary()).or(monitors.first())?;
    let scale = m.scale_factor() as f64;
    Some(Screen {
        x: m.x() as i64,
        y: m.y() as i64,
        width: (m.width() as f64 / scale).round() as u32,
        height: (m.height() as f64 / scale).round() as u32,
        scale,
    })
}

#[cfg(not(windows))]
pub fn primary_screen() -> Option<Screen> {
    None
}

/// Capture part of the primary display, scaled back to the logical rectangle size.
pub fn capture(rect: (i64, i64, u32, u32), screen: &Screen) -> Result<image::RgbaImage, String> {
    #[cfg(windows)]
    {
        let bounds = capture_bounds((rect.0, rect.1, rect.2 as i64, rect.3 as i64), (0, 0), screen.scale);
        let monitors = xcap::Monitor::all().map_err(|e| e.to_string())?;
        let monitor = monitors.iter().find(|m| m.is_primary()).or(monitors.first()).ok_or("找不到桌面螢幕")?;
        let shot = monitor.capture_image().map_err(|e| e.to_string())?;
        let (w, h) = (shot.width() as i64, shot.height() as i64);
        let left = bounds.left.clamp(0, w);
        let top = bounds.top.clamp(0, h);
        let width = bounds.width.min(w - left).max(1) as u32;
        let height = bounds.height.min(h - top).max(1) as u32;
        let region = image::imageops::crop_imm(&shot, left as u32, top as u32, width, height).to_image();
        let resized = image::imageops::resize(&region, rect.2, rect.3, image::imageops::FilterType::Lanczos3);
        Ok(image::RgbaImage::from_raw(rect.2, rect.3, resized.into_raw()).unwrap())
    }
    #[cfg(not(windows))]
    {
        let _ = (rect, screen);
        Err("這個平台不支援擷取畫面".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_coordinates_respect_display_scaling() {
        assert_eq!(
            capture_bounds((100, 40, 400, 240), (-1920, 0), 1.5),
            CaptureBounds {
                left: -1770,
                top: 60,
                width: 600,
                height: 360
            }
        );
    }

    #[test]
    fn desktop_is_available_on_windows_only() {
        assert_eq!(desktop_error().is_none(), cfg!(windows));
    }

    #[test]
    fn invite_handler_registers_for_current_user() {
        let exe = Path::new(r"C:\Users\me\TemiNeko Visit.exe");
        let values = protocol_values(exe);
        assert!(values.contains(&(r"Software\Classes\temineko", "URL Protocol", String::new())));
        assert!(values.contains(&(r"Software\Classes\temineko\shell\open\command", "", format!("\"{}\" \"%1\"", exe.display()))));
    }
}
