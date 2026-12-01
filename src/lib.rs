//! ultranix-mcp - Rust MCP server for Linux desktop automation.
//! Wayland/Hyprland-first, with wlroots-native backends.

pub mod backend;
pub mod error;
pub mod plugins;
pub mod providers;
pub mod security;
pub mod server;
pub mod state;
#[cfg(test)]
pub(crate) mod test_env;
pub mod tools;
pub mod traits;
