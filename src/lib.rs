pub mod client;
pub mod config;
pub mod crypto;
pub mod http;
pub mod mcp;
pub mod notes;
pub mod proxy;
pub mod uselumen;

pub use config::{
    resolve_backend, BackendChoice, Config, ResolvedBackend, DEFAULT_LUMEN_URL,
};
pub use mcp::handle_jsonrpc;
