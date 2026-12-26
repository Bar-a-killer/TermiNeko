//! 終端機畫面。

pub mod animation;
pub mod appearance;
pub mod care;
pub mod cli;
pub mod colors;
pub mod cplx;
pub mod diagnostics;
pub mod draw;
pub mod geometry;
pub mod poses;
pub mod scene;
#[cfg(unix)]
pub mod shell;
#[cfg(unix)]
pub mod terminal;
pub mod text;
#[cfg(unix)]
pub mod tty;
pub mod vt;
