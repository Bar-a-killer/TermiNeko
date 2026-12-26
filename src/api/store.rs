//! 讀寫 state.json（原子寫入 + 檔案鎖）。API 和 neko-core 都經過這裡。

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::file_lock::FileLock;
use super::model::{Cat, unix_now};

/// NEKO_STATE，不然就是 ~/neko/state.json。
pub fn default_path() -> PathBuf {
    if let Some(p) = std::env::var_os("NEKO_STATE")
        && !p.is_empty()
    {
        return PathBuf::from(p);
    }
    home_dir().join("neko").join("state.json")
}

pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    let var = std::env::var_os("USERPROFILE");
    #[cfg(not(windows))]
    let var = std::env::var_os("HOME");
    var.map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// `path` with its final extension replaced, like `Path.with_suffix`.
pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!("{stem}{suffix}"))
}

/// A sibling file named `<state file name><extra>`, e.g. `state.json.coat.json`.
pub fn sibling(path: &Path, extra: &str) -> PathBuf {
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!("{name}{extra}"))
}

/// 現有存檔無法讀取。
#[derive(Debug, Clone, PartialEq)]
pub struct StateReadError(pub String);

impl std::fmt::Display for StateReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StateReadError {}

#[derive(Debug, Clone)]
pub struct Store {
    pub path: PathBuf,
}

impl Default for Store {
    fn default() -> Self {
        Store { path: default_path() }
    }
}

fn finite_number(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Number(n)) => n.as_f64().is_some_and(f64::is_finite),
        Some(Value::Bool(_)) => true,
        _ => false,
    }
}

impl Store {
    pub fn new(path: impl Into<PathBuf>) -> Store {
        Store { path: path.into() }
    }

    pub fn load(&self, now: Option<f64>) -> Result<Cat, StateReadError> {
        Ok(self.load_inner(now.unwrap_or_else(unix_now))?.0)
    }

    /// 回傳貓，以及是否需要保存首次領養或舊存檔的時間基準。
    fn load_inner(&self, now: f64) -> Result<(Cat, bool), StateReadError> {
        let fail = |e: &dyn std::fmt::Display| StateReadError(format!("無法讀取貓咪存檔 {}：{e}", self.path.display()));
        let bytes = match std::fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Cat::new(None, now), true)),
            Err(e) => return Err(fail(&e)),
        };
        let text = String::from_utf8(bytes).map_err(|e| fail(&e))?;
        let d: Value = serde_json::from_str(&text).map_err(|e| fail(&e))?;
        let valid = match d.get("w") {
            Some(Value::Number(n)) => n.as_f64().is_some_and(|w| w.is_finite() && w > 0.0),
            _ => false,
        };
        if !valid {
            return Err(fail(&"缺少有效體重"));
        }
        let cat = Cat::from_value(&d, now);
        let needs_save = ["born", "t"].iter().any(|k| !finite_number(d.get(*k)));
        let was_dead = d.get("dead") == Some(&Value::Bool(true));
        let dead = cat.dead;
        Ok((cat, needs_save || (dead && !was_dead)))
    }

    pub fn save(&self, cat: &mut Cat) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = with_suffix(&self.path, ".json.tmp");
        let text = serde_json::to_string_pretty(&cat.to_value()).expect("serializable");
        std::fs::write(&tmp, text)?;
        // 原子替換，讀的人不會看到寫一半的檔案
        std::fs::rename(&tmp, &self.path)?;
        let start = cat.log.len().saturating_sub(60);
        cat.log.drain(..start);
        Ok(())
    }

    /// 讀出貓並算到現在，交給 `body` 修改。首次領養、轉換舊檔或死亡時，查詢也會存檔。
    /// `body` 回傳錯誤時不會存檔（死亡除外，死亡在交給 `body` 之前就先存好）。
    pub fn edit<R, E>(
        &self,
        now: Option<f64>,
        read_only: bool,
        body: impl FnOnce(&mut Cat) -> Result<R, E>,
    ) -> Result<Result<R, E>, StateReadError> {
        let io = |e: std::io::Error| StateReadError(format!("無法讀取貓咪存檔 {}：{e}", self.path.display()));
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        let _lock = FileLock::exclusive(&with_suffix(&self.path, ".lock")).map_err(io)?;
        let n = now.unwrap_or_else(unix_now);
        let (mut cat, mut needs_save) = self.load_inner(n)?;
        let was_dead = cat.dead;
        cat.tick(n);
        // 碗裡有剩（舊版存檔），牠在你不在的時候吃掉了
        let mut meal = cat.finish_bowl(n);
        if cat.dead && (!was_dead || needs_save) {
            // 即使接下來的操作被拒絕，也要先保存死亡。
            self.save(&mut cat).map_err(io)?;
            needs_save = false;
            meal = None;
        }
        let result = body(&mut cat);
        if result.is_ok() && (!read_only || needs_save || meal.is_some()) {
            self.save(&mut cat).map_err(io)?;
        }
        Ok(result)
    }
}
