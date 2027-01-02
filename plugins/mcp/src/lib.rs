//! MCP client plugin.

mod admin;
mod app;
mod changes;
mod client;
mod command;
mod config;
mod confined;
mod connection;
mod error;
mod given;
pub use escape::escape_json;
mod escape;
mod http;
mod oauth;
mod offers;
mod packaged;
mod pictures;
mod plugin;
mod preview;
mod project_file;
mod prompts;
mod remote;
mod render;
mod resources;
mod screen;
mod slash;
mod sse;
mod stdio;
mod surface;
#[cfg(test)]
mod testing;
mod views;

/// The manifest id, which is also the top-level config key.
pub const ID: &str = "mcp";

pub use admin::{
    Row, RowStatus, Toggle, ToolInfo, add_edit, forget_login, login, login_by, logout, overridden,
    overview, remove_edit, toggle_edit, tools,
};
pub use app::{checked, listed, sign_in};
pub use config::{
    Address, Entry, MAX_NAME_LEN, OAuthConfig, Resolved, ServerDef, Shadowed, Transport,
    ValueSource, is_valid_name, is_valid_secret_name, parse_server, resolve,
};
pub use error::{Kind, McpError};
pub use given::{check_given, named_for_editor};
pub use plugin::plugin;
pub use project_file::{Report as ProjectFileReport, command_name};
pub use surface::{
    AddRequest, definition_text, forget_removed_login, login_report, logout_report, parse_scope,
    server_from_json, status_text, tool_listing,
};
