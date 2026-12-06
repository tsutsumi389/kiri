//! kiri — EC商品画像のための切り抜き・変換ライブラリ。
//!
//! CLI 本体は `main.rs` にあるが、統合テストから触れるようライブラリとして
//! 公開している。

pub mod batch;
pub mod cli;
pub mod color;
pub mod commands;
pub mod compliance;
pub mod compose;
pub mod cutout;
pub mod error;
#[cfg(test)]
mod fuzz;
pub mod image_io;
pub mod memory;
pub mod panic_guard;
pub mod preview;
pub mod profile;
pub mod quality;
pub mod report;
pub mod segment;
pub mod transform;
pub mod warning;

pub use error::{Error, ErrorKind, Result};
pub use warning::Warning;
