pub mod client;
pub mod config;
pub mod crypto;
pub mod http;
pub mod mcp;
pub mod notes;

#[cfg(not(target_arch = "wasm32"))]
pub mod proxy;

#[cfg(target_arch = "wasm32")]
mod worker_entry;

pub use config::{Config, DEFAULT_LUMEN_URL};
pub use mcp::handle_jsonrpc;
