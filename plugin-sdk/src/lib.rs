//! Everything servo shares with a plugin: the `Plugin` contract, the wire types
//! every boundary speaks, and the colours the terminal surfaces draw with.
//!
//! This crate is MIT so third-party plugins can depend on it freely (see
//! `spec/adr/0010-publishable-crates.md`). The contract is specified in
//! `spec/tech/plugin-system.md` and the wire schemas in `spec/tech/protocols.md`.
//!
//! The modules at this root are the seams; [`protocol`] holds the serializable
//! types those seams carry, and [`palette`] the visual tokens both terminal
//! surfaces read. The root re-exports all three, so a plugin author writes
//! `servo_agent_plugin_sdk::Event` rather than picking a submodule.
//!
//! The crate only declares the seams. A plugin states who it is in a [`Manifest`],
//! registers through [`Plugin::register`] into a [`Registry`], and the host freezes
//! what came back. The contributions here are the ones a session can run on today:
//! the loop cannot make a model call without a [`Provider`], cannot run `bash`
//! without an [`Executor`], cannot start a session without a system prompt, and
//! cannot be observed or interrupted mid-turn except through a [`Hook`].
//!
//! A person reaches all of that through a [`Frontend`], which opens a session
//! through a [`Sessions`], drives it through its [`SessionHandle`], and routes
//! the `/name` lines typed at it to the [`SlashCommand`]s the build registered.
//!
//! A module's `pub` items are the crate's: what is only for this crate is `pub(crate)`.

#[macro_use(with_fields)]
extern crate servo_agent_protocol;

/// The messages that Servo's processes speak with each other.
pub mod protocol {
    pub use servo_agent_protocol::*;
}
// Every wire type is also a name of this crate, so a plugin needs no other.
pub use servo_agent_protocol::*;
mod admin;
pub use admin::*;
mod agent_sources;
pub use agent_sources::*;
mod agents;
pub use agents::*;
mod assignment;
pub use assignment::*;
pub mod auto_merge;
pub use auto_merge::*;
mod automation;
pub use automation::*;
mod background;
pub use background::*;
mod base_env;
pub use base_env::*;
mod browsing;
mod canvases;
pub mod changes;
pub use changes::ChangeSource;
mod closed_files;
pub use closed_files::*;
mod command;
pub use command::*;
mod confined;
pub use confined::*;
mod context;
pub use context::*;
mod context_sources;
pub use context_sources::*;
mod described;
pub use described::*;
mod dictation;
pub use dictation::*;
mod events;
pub use events::*;
mod executor;
pub use executor::*;
mod extensions;
mod frontend;
pub use frontend::*;
mod github;
pub use github::*;
mod given;
pub use given::*;
pub mod handoff;
#[cfg(all(unix, feature = "helpers"))]
pub mod helpers;
mod home;
pub use home::*;
mod hook_sources;
pub use hook_sources::*;
mod hooks;
pub use hooks::*;
#[cfg(feature = "host")]
pub mod host;
mod hosted;
pub use hosted::*;
mod import;
pub use import::*;
mod inspection;
pub use inspection::*;
mod jobs;
pub use jobs::*;
pub mod kept;
mod library;
pub use library::*;
mod lines;
pub use lines::*;
mod manager;
mod mcp_views;
pub use manager::*;
mod manifest;
pub use manifest::*;
mod mcp_sources;
pub use mcp_sources::*;
mod memory_store;
pub use memory_store::*;
mod mention;
pub use mention::*;
mod name_source;
pub use name_source::*;
mod opening_text;
pub use opening_text::*;
mod outside;
pub use outside::*;
mod own_model;
pub use own_model::*;
pub mod packages;
mod page_actions;
pub use page_actions::*;
mod others;
pub use others::*;
mod past;
pub use past::*;
mod passage;
pub use passage::*;
pub mod paths;
pub use paths::*;
mod permissions;
pub use permissions::*;
mod picture;
pub use picture::*;
mod plan_goals;
pub use plan_goals::*;
mod plugin;
pub use plugin::*;
#[cfg(feature = "pricing")]
mod pricing;
#[cfg(feature = "pricing")]
pub use pricing::*;
#[cfg(all(feature = "process", unix))]
mod process;
#[cfg(all(feature = "process", unix))]
pub use process::*;
mod programs;
pub use programs::*;
mod prompt;
pub use prompt::*;
mod provider;
pub use provider::*;
mod providers;
pub use providers::*;
#[cfg(all(unix, feature = "program"))]
pub mod program;
pub mod redaction;
pub mod resume;
mod review;
pub use review::*;
mod sandbox;
pub use sandbox::*;
#[cfg(feature = "schema")]
mod schema;
#[cfg(feature = "schema")]
pub use schema::*;
mod secrets;
pub use secrets::*;
mod service;
pub use service::*;
mod session;
pub use session::*;
pub mod signals;
mod skill_sources;
pub use skill_sources::*;
mod snippet;
pub use snippet::*;
mod spend;
pub use spend::*;
pub mod spending;
pub use spending::*;
mod status;
pub use status::*;
mod storage;
pub use storage::*;
#[cfg(feature = "testing")]
pub mod testing;
mod theme;
pub use theme::*;
mod tokens;
pub use tokens::*;
#[cfg(all(unix, feature = "files"))]
mod unlinked;
#[cfg(all(unix, feature = "files"))]
pub use unlinked::*;
mod update;
pub use update::*;
pub mod usage_file;
mod workflow_runs;
pub use workflow_runs::*;
mod workflow_sources;
pub use workflow_sources::*;
mod yaml_field;
pub use yaml_field::*;

#[cfg(feature = "palette")]
pub mod palette;
mod widgets;
pub use widgets::*;
mod workflow;
pub use workflow::*;

pub use futures::stream::BoxStream;
pub use tokio_util::sync::CancellationToken;

// Also the name of a type of `protocol`, which is reached there.
pub use browsing::{Attached as BrowserAttached, BrowserLink, BrowserSurface};
pub use canvases::{
    Canvas, CanvasAction, CanvasLink, CanvasOpened, CanvasSpec, CanvasSurface, CanvasesAttached,
    SessionCanvases,
};
#[cfg(all(test, not(feature = "host")))]
pub use hooks::SessionState;
pub use mcp_views::SessionMcpViews;
#[cfg(feature = "palette")]
pub use palette::Palette;
pub use protocol::auto_merge::WhoMerges;
pub use protocol::connection::{BrowserAllowed, BrowserDone, RunBrowser};
