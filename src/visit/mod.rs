//! 遠端拜訪：邀請碼加密、連線服務、房主交接與桌面程式。

pub mod broker;
pub mod crypto;
#[cfg(feature = "server")]
pub mod handoff;
#[cfg(feature = "server")]
pub mod service;
