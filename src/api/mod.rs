//! 貓的核心：營養模型、存檔、操作與指令列（neko-core）。HTTP API 在 `server`。

pub mod cli;
pub mod core;
pub mod file_lock;
pub mod model;
#[cfg(feature = "server")]
pub mod server;
pub mod store;
