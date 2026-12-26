//! neko：住在終端機裡的貓。
//!
//! - `api`：營養模型、存檔與所有對貓的操作（neko-core、HTTP API 共用）
//! - `term`：骨架動畫、光線步進繪製與終端機畫面
//! - `visit`：遠端拜訪的加密協定、連線服務與桌面程式

// 快取用的 static 型別較長，拆成 type 反而難讀。
#![allow(clippy::type_complexity)]

pub mod api;
pub mod fmt;
pub mod term;
pub mod visit;

/// 測試共用：改動 NEKO_STATE 等整個程序共享的環境變數時先取得這個鎖。
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
