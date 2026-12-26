//! neko：住在終端機裡的貓。
//!
//! - `api`：營養模型、存檔與所有對貓的操作（neko-core、HTTP API 共用）
//! - `term`：骨架動畫、光線步進繪製與終端機畫面
//! - `visit`：遠端拜訪的加密協定、連線服務與桌面程式

pub mod api;
pub mod fmt;
pub mod term;
pub mod visit;
