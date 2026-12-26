//! Desktop preferences, stored as a small JSON file.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

pub struct Settings {
    path: PathBuf,
    values: Map<String, Value>,
}

impl Settings {
    pub fn default_path() -> PathBuf {
        let base = dirs::config_dir().unwrap_or_else(|| crate::api::store::home_dir().join(".config"));
        base.join("TemiNeko").join("visit.json")
    }

    pub fn open(path: impl Into<PathBuf>) -> Settings {
        let path = path.into();
        let values = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        Settings { path, values }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// The value as text, like reading a `QSettings` string.
    pub fn text(&self, key: &str) -> Option<String> {
        self.get(key).map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
    }

    pub fn set(&mut self, key: &str, value: impl Into<Value>) {
        self.values.insert(key.to_string(), value.into());
        let _ = self.save();
    }

    fn save(&self) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(&self.values).expect("serializable");
        crate::term::animation::write_atomic(&self.path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a").join("visit.json");
        let mut s = Settings::open(&path);
        assert!(s.get("x").is_none());
        s.set("service_url", "wss://v.example/visit");
        s.set("desktop_cat_size", 300);
        let s = Settings::open(&path);
        assert_eq!(s.text("service_url").as_deref(), Some("wss://v.example/visit"));
        assert_eq!(s.text("desktop_cat_size").as_deref(), Some("300"));
    }
}
