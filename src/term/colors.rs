//! Read and update the terminal cat's fur color.

use std::path::PathBuf;

use crate::api::store::{default_path, sibling};

fn color_path() -> PathBuf {
    sibling(&default_path(), ".fur-color")
}

pub fn parse_color(value: &str) -> Result<u32, String> {
    let hex = value.strip_prefix('#').unwrap_or(value);
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("毛色請輸入六位十六進位色碼，例如 '#6699CC'。".into());
    }
    Ok(u32::from_str_radix(hex, 16).unwrap())
}

/// The configured fur color; `Err` when the file exists but cannot be read or parsed.
pub fn fur_color() -> Result<Option<u32>, String> {
    match std::fs::read_to_string(color_path()) {
        Ok(text) => parse_color(text.trim()).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub fn set_fur_color(rgb: Option<u32>) -> std::io::Result<()> {
    let path = color_path();
    match rgb {
        None => match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
        Some(rgb) => super::animation::write_atomic(&path, format!("#{rgb:06X}\n").as_bytes()),
    }
}

pub enum ColorError {
    Invalid(String),
    Io(std::io::Error),
}

impl std::fmt::Display for ColorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ColorError::Invalid(m) => f.write_str(m),
            ColorError::Io(e) => write!(f, "{e}"),
        }
    }
}

pub fn apply_fur_color(value: &str) -> Result<Option<u32>, ColorError> {
    let rgb = if value == "reset" {
        None
    } else {
        Some(parse_color(value).map_err(ColorError::Invalid)?)
    };
    set_fur_color(rgb).map_err(ColorError::Io)?;
    Ok(rgb)
}
