//! 與平台無關的文字寬度與終端機控制碼。

use unicode_width::UnicodeWidthChar;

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
