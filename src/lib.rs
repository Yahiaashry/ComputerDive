#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::all)]

pub mod capture;
pub mod config;
pub mod controller;
pub mod coordinates;
pub mod mcp;
pub mod overlay;
pub mod safety;
pub mod win32;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
