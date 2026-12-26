//! Messages between the desktop companions: sprite and preview images, props, sharing state.

use std::io::Cursor;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::{ImageFormat, ImageReader, RgbImage, RgbaImage};
use serde_json::{Map, Value};

use crate::api::core::py_float;
use crate::visit::cat_image::{FoodBowl, PlayBall};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Prop {
    Bowl(FoodBowl),
    Ball(PlayBall),
}

impl Prop {
    pub fn image(&self) -> RgbaImage {
        match self {
            Prop::Bowl(b) => b.image(1),
            Prop::Ball(b) => b.image(1),
        }
    }

    pub fn left(&self, area_width: f64, scale: f64) -> i64 {
        match self {
            Prop::Bowl(b) => b.left(area_width, 0.0, scale),
            Prop::Ball(b) => b.left(area_width, 0.0, scale),
        }
    }

    pub fn lift(&self) -> f64 {
        match self {
            Prop::Bowl(_) => FoodBowl::LIFT,
            Prop::Ball(b) => b.lift,
        }
    }
}

pub fn encode_png(image: &RgbaImage) -> String {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).expect("PNG encoding to memory");
    STANDARD.encode(out.into_inner())
}

pub fn encode_jpeg(image: &RgbImage, quality: u8) -> String {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
        .encode_image(image)
        .expect("JPEG encoding to memory");
    STANDARD.encode(out)
}

/// Decode a received picture, refusing oversized data before decompressing it.
pub fn decode_image(encoded: &Value, max_width: u32, max_height: u32) -> Result<RgbaImage, String> {
    let text = encoded.as_str().ok_or("畫面資料格式不正確")?;
    let raw = STANDARD.decode(text).map_err(|e| e.to_string())?;
    if raw.len() > 1_500_000 {
        return Err("畫面資料過大".into());
    }
    let reader = ImageReader::new(Cursor::new(&raw)).with_guessed_format().map_err(|e| e.to_string())?;
    let (w, h) = reader.into_dimensions().map_err(|e| e.to_string())?;
    if w > max_width || h > max_height {
        return Err("畫面尺寸過大".into());
    }
    let reader = ImageReader::new(Cursor::new(&raw)).with_guessed_format().map_err(|e| e.to_string())?;
    Ok(reader.decode().map_err(|e| e.to_string())?.to_rgba8())
}

pub fn cat_message(image: &RgbaImage, x: f64, prop: Option<&Prop>) -> Value {
    let mut m = Map::new();
    m.insert("type".into(), "cat".into());
    m.insert("image".into(), encode_png(image).into());
    m.insert("x".into(), x.into());
    match prop {
        Some(Prop::Ball(b)) => {
            m.insert("ball".into(), serde_json::json!([b.x, b.lift]));
            m.insert("ball_offset".into(), b.offset.into());
        }
        Some(Prop::Bowl(b)) => {
            m.insert("bowl".into(), serde_json::json!([b.x, b.offset, b.level]));
        }
        None => {}
    }
    Value::Object(m)
}

fn float(v: Option<&Value>) -> Result<f64, String> {
    let v = v.ok_or("缺少欄位")?;
    py_float(v).ok_or_else(|| format!("could not convert to float: {v}"))
}

fn floats<const N: usize>(v: &Value) -> Result<[f64; N], String> {
    let items = v.as_array().ok_or("格式不正確")?;
    if items.len() != N {
        return Err(format!("expected {N} values"));
    }
    let mut out = [0.0; N];
    for (slot, item) in out.iter_mut().zip(items) {
        *slot = float(Some(item))?;
    }
    Ok(out)
}

/// A visiting cat: its sprite, horizontal position and optional prop.
pub fn parse_cat(message: &Map<String, Value>) -> Result<(RgbaImage, f64, Option<Prop>), String> {
    let image = decode_image(message.get("image").ok_or("缺少畫面")?, 256, 256)?;
    let position = float(message.get("x"))?;
    if !position.is_finite() {
        return Err("貓咪位置不正確".into());
    }
    let mut prop = None;
    if let Some(bowl) = message.get("bowl").filter(|v| !v.is_null()) {
        let [x, offset, level] = floats::<3>(bowl)?;
        if !((0.0..=1.0).contains(&x) && (-320.0..=320.0).contains(&offset) && (0.0..=1.0).contains(&level)) {
            return Err("飯碗位置不正確".into());
        }
        prop = Some(Prop::Bowl(FoodBowl { x, offset, level }));
    } else if let Some(ball) = message.get("ball").filter(|v| !v.is_null()) {
        let [x, lift] = floats::<2>(ball)?;
        let offset = match message.get("ball_offset") {
            None => 0.0,
            v => float(v)?,
        };
        if !((0.0..=1.0).contains(&x) && (0.0..=16.0).contains(&lift) && (-320.0..=320.0).contains(&offset)) {
            return Err("球的位置不正確".into());
        }
        prop = Some(Prop::Ball(PlayBall { x, lift, offset }));
    }
    Ok((image, position.clamp(0.0, 1.0), prop))
}

/// Python's `int()` for revision numbers.
pub fn py_int(v: Option<&Value>) -> Result<i64, String> {
    match v.ok_or("缺少欄位")? {
        Value::Bool(b) => Ok(*b as i64),
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64))
            .ok_or_else(|| "整數格式不正確".into()),
        Value::String(s) => s.trim().replace('_', "").parse().map_err(|_| format!("invalid literal for int(): '{s}'")),
        _ => Err("整數格式不正確".into()),
    }
}

/// Python's `value == True/False`, where 1 and 0 also compare equal.
pub fn same_bool(v: Option<&Value>, expected: bool) -> bool {
    match v {
        Some(Value::Bool(b)) => *b == expected,
        Some(Value::Number(n)) => n.as_f64() == Some(expected as i64 as f64),
        _ => false,
    }
}

/// Invitation codes include the shared secret; never show them, even inside error text.
pub fn redact(message: &str) -> String {
    static SECRET: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = SECRET.get_or_init(|| regex::Regex::new(r"[A-Za-z0-9_-]{64,}").unwrap());
    let redacted = re.replace_all(message, "[已隱藏]");
    redacted.chars().take(500).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sprite() -> RgbaImage {
        RgbaImage::from_pixel(96, 64, image::Rgba([1, 2, 3, 255]))
    }

    #[test]
    fn cat_messages_round_trip() {
        let ball = Prop::Ball(PlayBall {
            x: 0.4,
            lift: 3.0,
            offset: -12.0,
        });
        let message = cat_message(&sprite(), 0.25, Some(&ball));
        let (image, x, prop) = parse_cat(message.as_object().unwrap()).unwrap();
        assert_eq!(image, sprite());
        assert_eq!(x, 0.25);
        assert_eq!(prop, Some(ball));
        let bowl = Prop::Bowl(FoodBowl {
            x: 0.6,
            offset: 22.0,
            level: 0.5,
        });
        let message = cat_message(&sprite(), 2.0, Some(&bowl));
        let (_, x, prop) = parse_cat(message.as_object().unwrap()).unwrap();
        assert_eq!((x, prop), (1.0, Some(bowl)));
    }

    #[test]
    fn bad_cat_messages_are_rejected() {
        let mut m = cat_message(&sprite(), 0.5, None).as_object().unwrap().clone();
        m.insert("bowl".into(), json!([0.5, 999, 1]));
        assert_eq!(parse_cat(&m).unwrap_err(), "飯碗位置不正確");
        m.insert("bowl".into(), json!(null));
        m.insert("ball".into(), json!([0.5, 20]));
        assert_eq!(parse_cat(&m).unwrap_err(), "球的位置不正確");
        m.insert("x".into(), json!("nan"));
        assert_eq!(parse_cat(&m).unwrap_err(), "貓咪位置不正確");
        let big = RgbaImage::new(300, 10);
        m.insert("image".into(), json!(encode_png(&big)));
        assert_eq!(parse_cat(&m).unwrap_err(), "畫面尺寸過大");
    }

    #[test]
    fn previews_are_jpeg_and_revisions_follow_python_int() {
        let frame = RgbImage::from_pixel(400, 240, image::Rgb([0, 0, 255]));
        let decoded = decode_image(&json!(encode_jpeg(&frame, 75)), 800, 480).unwrap();
        assert_eq!(decoded.dimensions(), (400, 240));
        assert_eq!(py_int(Some(&json!(2.7))).unwrap(), 2);
        assert_eq!(py_int(Some(&json!("3"))).unwrap(), 3);
        assert!(same_bool(Some(&json!(1)), true) && !same_bool(Some(&json!("true")), true));
    }

    #[test]
    fn secrets_are_hidden_from_the_log() {
        let secret = crate::visit::crypto::Invitation::create().code().unwrap();
        let shown = redact(&format!("handshake failed {secret}"));
        assert!(shown.contains("handshake failed") && !shown.contains(&secret));
    }
}
