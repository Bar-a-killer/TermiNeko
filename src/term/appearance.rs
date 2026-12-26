//! Local coat settings shared by the desktop and terminal renderers.

use std::cell::RefCell;
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::api::store::{default_path, sibling};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i64)]
pub enum Pattern {
    Solid = 0,
    Tabby = 1,
    Spots = 2,
    Patches = 3,
    Points = 4,
}

impl Pattern {
    pub fn from_i64(v: i64) -> Option<Pattern> {
        Some(match v {
            0 => Pattern::Solid,
            1 => Pattern::Tabby,
            2 => Pattern::Spots,
            3 => Pattern::Patches,
            4 => Pattern::Points,
            _ => return None,
        })
    }

    pub const ALL: [(Pattern, &'static str); 5] = [
        (Pattern::Solid, "純色"),
        (Pattern::Tabby, "虎斑條紋"),
        (Pattern::Spots, "斑點"),
        (Pattern::Patches, "大片拼色"),
        (Pattern::Points, "重點色"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Coat {
    pub main: u32,
    pub stripe: u32,
    pub pattern: Pattern,
    pub chest: u8,
    pub front: u8,
    pub rear: u8,
    pub tip: u8,
}

impl Default for Coat {
    fn default() -> Self {
        Coat {
            main: 0xF2A250,
            stripe: 0xCC7A2C,
            pattern: Pattern::Tabby,
            chest: 50,
            front: 35,
            rear: 0,
            tip: 0,
        }
    }
}

impl Coat {
    /// The renderer's markings array: pattern and fractions of each white marking.
    pub fn markings(&self) -> [f64; 5] {
        [
            self.pattern as i64 as f64,
            self.chest as f64 / 100.0,
            self.front as f64 / 100.0,
            self.rear as f64 / 100.0,
            self.tip as f64 / 100.0,
        ]
    }

    pub fn to_value(&self) -> Value {
        json!({
            "main": self.main, "stripe": self.stripe, "pattern": self.pattern as i64,
            "chest": self.chest, "front": self.front, "rear": self.rear, "tip": self.tip,
        })
    }

    pub fn from_value(data: &Value) -> Result<Coat, String> {
        let invalid = || "無效的外觀設定".to_string();
        let mut data: Map<String, Value> = data.as_object().ok_or_else(invalid)?.clone();
        if let Some(stripes) = data.remove("stripes") {
            let Value::Bool(stripes) = stripes else {
                return Err("無效的斑紋設定".into());
            };
            data.entry("pattern").or_insert(json!(stripes as i64));
        }
        let mut coat = Coat::default();
        for (key, value) in &data {
            let int = || match value {
                Value::Number(n) => n.as_i64(),
                _ => None,
            };
            match key.as_str() {
                "pattern" => {
                    let v = int().ok_or_else(|| "無效的花紋樣式".to_string())?;
                    coat.pattern = Pattern::from_i64(v).ok_or_else(|| "無效的斑紋設定".to_string())?;
                }
                "main" | "stripe" => {
                    let v = int().filter(|v| (0..=0xFFFFFF).contains(v)).ok_or_else(invalid)?;
                    if key == "main" {
                        coat.main = v as u32;
                    } else {
                        coat.stripe = v as u32;
                    }
                }
                "chest" | "front" | "rear" | "tip" => {
                    let v = int().filter(|v| (0..=100).contains(v)).ok_or_else(invalid)? as u8;
                    match key.as_str() {
                        "chest" => coat.chest = v,
                        "front" => coat.front = v,
                        "rear" => coat.rear = v,
                        _ => coat.tip = v,
                    }
                }
                _ => return Err(invalid()),
            }
        }
        Ok(coat)
    }
}

pub fn presets() -> [(&'static str, Coat); 5] {
    let d = Coat::default();
    [
        ("橘虎斑", d),
        (
            "黑貓白襪",
            Coat {
                main: 0x383940,
                pattern: Pattern::Solid,
                chest: 70,
                front: 48,
                rear: 18,
                ..d
            },
        ),
        (
            "銀灰斑點",
            Coat {
                main: 0xB4B1AC,
                stripe: 0x4A484E,
                pattern: Pattern::Spots,
                chest: 12,
                front: 0,
                ..d
            },
        ),
        (
            "黑白乳牛",
            Coat {
                main: 0xEDE6DC,
                stripe: 0x322F32,
                pattern: Pattern::Patches,
                chest: 25,
                front: 0,
                ..d
            },
        ),
        (
            "暹羅重點色",
            Coat {
                main: 0xDECAAE,
                stripe: 0x59463E,
                pattern: Pattern::Points,
                chest: 0,
                front: 0,
                ..d
            },
        ),
    ]
}

pub fn coat_path() -> PathBuf {
    sibling(&default_path(), ".coat.json")
}

type Stamp = (Option<std::time::SystemTime>, u64);

pub fn load_coat() -> Option<Coat> {
    thread_local! {
        static CACHE: RefCell<Option<(PathBuf, Stamp, Option<Coat>)>> = const { RefCell::new(None) };
    }
    let path = coat_path();
    let meta = std::fs::metadata(&path).ok()?;
    let stamp = (meta.modified().ok(), meta.len());
    if let Some(hit) = CACHE.with(|c| c.borrow().as_ref().filter(|(p, s, _)| *p == path && *s == stamp).map(|e| e.2)) {
        return hit;
    }
    let coat = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| Coat::from_value(&v).ok());
    CACHE.with(|c| *c.borrow_mut() = Some((path, stamp, coat)));
    coat
}

pub fn save_coat(coat: &Coat) -> std::io::Result<()> {
    super::animation::write_atomic(&coat_path(), coat.to_value().to_string().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_stripes_and_validation() {
        let c = Coat::from_value(&json!({"stripes": false})).unwrap();
        assert_eq!(c.pattern, Pattern::Solid);
        assert!(Coat::from_value(&json!({"main": 0x1000000})).is_err());
        assert!(Coat::from_value(&json!({"chest": true})).is_err());
        assert!(Coat::from_value(&json!({"pattern": 9})).is_err());
        assert!(Coat::from_value(&json!({"shiny": 1})).is_err());
        let preset = presets()[1].1;
        assert_eq!(Coat::from_value(&preset.to_value()).unwrap(), preset);
    }

    // NEKO_STATE is process-wide, so the save-file tests run in one test.
    #[test]
    fn coat_is_local_to_cat_save_and_legacy_files_keep_their_pattern() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        unsafe { std::env::set_var("NEKO_STATE", dir.path().join("cat.json")) };
        assert_eq!(load_coat(), None);
        let coat = Coat {
            main: 0x171717,
            pattern: Pattern::Solid,
            front: 50,
            ..Coat::default()
        };
        save_coat(&coat).unwrap();
        assert_eq!(load_coat(), Some(coat));
        std::fs::write(coat_path(), r#"{"front":101}"#).unwrap();
        assert_eq!(load_coat(), None);
        for (flag, pattern) in [("false", Pattern::Solid), ("true", Pattern::Tabby)] {
            std::fs::write(coat_path(), format!(r#"{{"main":123,"stripes":{flag}}}"#)).unwrap();
            assert_eq!(
                load_coat(),
                Some(Coat {
                    main: 123,
                    pattern,
                    ..Coat::default()
                })
            );
        }
    }
}
