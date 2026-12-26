//! Raw terminal mode, window size, polling and text width helpers (Unix).

use std::io::Write;

use unicode_width::UnicodeWidthChar;

pub struct RawMode {
    saved: libc::termios,
}

impl RawMode {
    pub fn enter() -> std::io::Result<RawMode> {
        unsafe {
            let mut saved: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut saved) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut raw = saved;
            libc::cfmakeraw(&mut raw);
            if libc::tcsetattr(0, libc::TCSAFLUSH, &raw) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(RawMode { saved })
        }
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(0, libc::TCSADRAIN, &self.saved);
        }
    }
}

/// (columns, lines) of the terminal on `fd`.
pub fn size(fd: i32) -> std::io::Result<(usize, usize)> {
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok((ws.ws_col as usize, ws.ws_row as usize))
    }
}

pub fn set_size(fd: i32, cols: usize, lines: usize) {
    unsafe {
        let ws = libc::winsize {
            ws_row: lines.max(1) as u16,
            ws_col: cols.max(1) as u16,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        libc::ioctl(fd, libc::TIOCSWINSZ, &ws);
    }
}

/// Wait until any of `fds` is readable; returns the readable ones.
pub fn select(fds: &[i32], timeout: f64) -> Vec<i32> {
    let mut polls: Vec<libc::pollfd> = fds
        .iter()
        .map(|&fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    let ms = (timeout * 1000.0).max(0.0) as i32;
    let n = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, ms) };
    if n <= 0 {
        return Vec::new();
    }
    polls
        .iter()
        .filter(|p| p.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0)
        .map(|p| p.fd)
        .collect()
}

pub fn read(fd: i32, max: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = vec![0u8; max];
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), max) };
        if n >= 0 {
            buf.truncate(n as usize);
            return Ok(buf);
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

pub fn write_all(fd: i32, mut data: &[u8]) -> std::io::Result<()> {
    while !data.is_empty() {
        let n = unsafe { libc::write(fd, data.as_ptr().cast(), data.len()) };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        data = &data[n as usize..];
    }
    Ok(())
}

pub fn emit(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

pub fn emit_bytes(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(bytes);
    let _ = out.flush();
}

/// `wcwidth`, with control characters counted as zero.
pub fn char_width(c: char) -> usize {
    c.width().unwrap_or(0)
}

pub fn text_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

/// Python's `str.isprintable` for a single character.
pub fn is_printable(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    if c.is_control() || c.is_whitespace() {
        return false;
    }
    !matches!(c as u32,
        0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E
        | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB | 0xD800..=0xDFFF | 0xE000..=0xF8FF
        | 0xF0000..=0x10FFFF)
}

pub fn printable(text: &str) -> String {
    text.chars().map(|c| if is_printable(c) { c } else { ' ' }).collect()
}

pub fn fit_text(text: &str, cols: usize) -> String {
    let mut used = 0;
    for (i, ch) in text.char_indices() {
        used += char_width(ch);
        if used > cols {
            return text[..i].to_string();
        }
    }
    text.to_string()
}

pub fn cursor(row: usize, col: usize) -> String {
    format!("\x1b[{};{}H", row + 1, col + 1)
}

pub fn sgr(fg: u32, bg: u32) -> String {
    fn component(color: u32, base: u8) -> String {
        if color == super::scene::NONE {
            format!("{base}9")
        } else {
            format!("{base}8;2;{};{};{}", color >> 16 & 255, color >> 8 & 255, color & 255)
        }
    }
    format!("\x1b[0;{};{}m", component(fg, 3), component(bg, 4))
}
