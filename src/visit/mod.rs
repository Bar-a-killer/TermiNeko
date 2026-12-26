//! 遠端拜訪：邀請碼加密、連線服務、房主交接與桌面程式。

pub mod broker;
pub mod cat_image;
#[cfg(feature = "visit-client")]
pub mod client;
pub mod crypto;
#[cfg(feature = "desktop")]
pub mod desktop;
#[cfg(feature = "server")]
pub mod handoff;
#[cfg(feature = "desktop")]
pub mod ipc;
#[cfg(feature = "desktop")]
pub mod platform;
pub mod preview;
#[cfg(all(feature = "server", feature = "visit-client"))]
pub mod room_peer;
#[cfg(feature = "server")]
pub mod service;
#[cfg(feature = "desktop")]
pub mod settings;
