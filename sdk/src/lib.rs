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
//! `servo_agent_sdk::Event` rather than picking a submodule.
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

/// `with_<field>` builders for the fields a `#[non_exhaustive]` type's `new` or
/// `Default` leaves unset. Declared first so every module below can use it.
#[cfg(any(feature = "plugin", feature = "protocol"))]
macro_rules! with_fields {
    ($($(#[$meta:meta])* $name:ident => $field:ident: $ty:ty),+ $(,)?) => {$(
        #[doc = concat!("The same value with `", stringify!($field), "` set.")]
        $(#[$meta])*
        #[must_use]
        pub fn $name(mut self, $field: $ty) -> Self {
            self.$field = $field;
            self
        }
    )+};
}

#[cfg(feature = "plugin")]
mod admin;
#[cfg(feature = "plugin")]
pub use admin::*;
#[cfg(feature = "agent")]
pub mod agent;
#[cfg(feature = "plugin")]
mod agent_sources;
#[cfg(feature = "plugin")]
pub use agent_sources::*;
#[cfg(feature = "plugin")]
mod agents;
#[cfg(feature = "plugin")]
pub use agents::*;
#[cfg(feature = "plugin")]
mod assignment;
#[cfg(feature = "plugin")]
pub use assignment::*;
#[cfg(feature = "plugin")]
mod attachment;
#[cfg(feature = "protocol")]
mod attention;
#[cfg(feature = "protocol")]
pub use attention::*;
#[cfg(feature = "plugin")]
mod auto_merge;
#[cfg(feature = "plugin")]
pub use auto_merge::*;
#[cfg(feature = "plugin")]
mod automation;
#[cfg(feature = "plugin")]
pub use automation::*;
#[cfg(feature = "plugin")]
mod background;
#[cfg(feature = "plugin")]
pub use background::*;
#[cfg(feature = "plugin")]
mod base_env;
#[cfg(feature = "plugin")]
pub use base_env::*;
#[cfg(feature = "plugin")]
mod browser;
#[cfg(feature = "plugin")]
pub use browser::*;
#[cfg(feature = "plugin")]
mod browsing;
#[cfg(feature = "plugin")]
pub mod changes;
#[cfg(feature = "plugin")]
pub use changes::{
    ChangeCause, ChangeSet, ChangeSource, ChangeStatus, ChangeView, ChangedFile, DiffLine,
    FileDiff, Hunk, LineCounts, LineSide,
};
#[cfg(feature = "plugin")]
mod closed_files;
#[cfg(feature = "plugin")]
pub use closed_files::*;
#[cfg(feature = "plugin")]
mod command;
#[cfg(feature = "plugin")]
pub use command::*;
#[cfg(feature = "plugin")]
mod confined;
#[cfg(feature = "plugin")]
pub use confined::*;
#[cfg(feature = "plugin")]
mod context;
#[cfg(feature = "plugin")]
pub use context::*;
#[cfg(feature = "plugin")]
mod context_sources;
#[cfg(feature = "plugin")]
pub use context_sources::*;
#[cfg(feature = "plugin")]
mod described;
#[cfg(feature = "plugin")]
pub use described::*;
#[cfg(feature = "plugin")]
mod diagram;
#[cfg(feature = "plugin")]
pub use diagram::*;
#[cfg(feature = "plugin")]
mod dictation;
#[cfg(feature = "plugin")]
pub use dictation::*;
#[cfg(feature = "protocol")]
mod error;
#[cfg(feature = "protocol")]
pub use error::*;
#[cfg(feature = "plugin")]
mod events;
#[cfg(feature = "plugin")]
pub use events::*;
#[cfg(feature = "plugin")]
mod executor;
#[cfg(feature = "plugin")]
pub use executor::*;
#[cfg(feature = "plugin")]
mod extensions;
#[cfg(feature = "plugin")]
pub mod framing;
#[cfg(feature = "plugin")]
mod frontend;
#[cfg(feature = "plugin")]
pub use frontend::*;
#[cfg(feature = "plugin")]
mod github;
#[cfg(feature = "plugin")]
pub use github::*;
#[cfg(feature = "plugin")]
mod given;
#[cfg(feature = "plugin")]
pub use given::*;
mod grouping;
pub use grouping::*;
#[cfg(feature = "plugin")]
pub mod handoff;
#[cfg(all(unix, feature = "helpers"))]
pub mod helpers;
#[cfg(feature = "plugin")]
mod home;
#[cfg(feature = "plugin")]
pub use home::*;
#[cfg(feature = "plugin")]
mod hook_sources;
#[cfg(feature = "plugin")]
pub use hook_sources::*;
#[cfg(feature = "plugin")]
mod hooks;
#[cfg(feature = "plugin")]
pub use hooks::*;
#[cfg(feature = "host")]
pub mod host;
#[cfg(feature = "plugin")]
mod hosted;
#[cfg(feature = "plugin")]
pub use hosted::*;
#[cfg(feature = "plugin")]
mod import;
#[cfg(feature = "plugin")]
pub use import::*;
#[cfg(feature = "plugin")]
mod inputs;
#[cfg(feature = "plugin")]
pub use inputs::*;
#[cfg(feature = "plugin")]
mod inspection;
#[cfg(feature = "plugin")]
pub use inspection::*;
#[cfg(feature = "plugin")]
mod jobs;
#[cfg(feature = "plugin")]
pub use jobs::*;
pub mod json;
#[cfg(feature = "plugin")]
pub mod kept;
#[cfg(feature = "plugin")]
mod library;
#[cfg(feature = "plugin")]
pub use library::*;
#[cfg(feature = "plugin")]
mod lines;
#[cfg(feature = "plugin")]
pub use lines::*;
#[cfg(feature = "plugin")]
mod manager;
#[cfg(feature = "plugin")]
pub use manager::*;
#[cfg(feature = "plugin")]
mod manifest;
#[cfg(feature = "plugin")]
pub use manifest::*;
#[cfg(feature = "plugin")]
mod mcp_sources;
#[cfg(feature = "plugin")]
pub use mcp_sources::*;
#[cfg(feature = "plugin")]
mod memory_store;
#[cfg(feature = "plugin")]
pub use memory_store::*;
#[cfg(feature = "plugin")]
mod mention;
#[cfg(feature = "plugin")]
pub use mention::*;
#[cfg(feature = "plugin")]
mod name_source;
#[cfg(feature = "plugin")]
pub use name_source::*;
#[cfg(feature = "protocol")]
mod names;
#[cfg(feature = "protocol")]
pub use names::*;
#[cfg(feature = "plugin")]
mod offers;
#[cfg(feature = "plugin")]
pub use offers::*;
#[cfg(feature = "plugin")]
mod opening_text;
#[cfg(feature = "plugin")]
pub use opening_text::*;
#[cfg(feature = "plugin")]
mod outside;
#[cfg(feature = "plugin")]
pub use outside::*;
#[cfg(feature = "plugin")]
mod own_model;
#[cfg(feature = "plugin")]
pub use own_model::*;
#[cfg(feature = "plugin")]
pub mod packages;
#[cfg(feature = "plugin")]
mod page_actions;
#[cfg(feature = "plugin")]
pub use page_actions::*;
#[cfg(feature = "plugin")]
mod others;
#[cfg(feature = "plugin")]
pub use others::*;
#[cfg(feature = "plugin")]
mod past;
#[cfg(feature = "plugin")]
pub use past::*;
#[cfg(feature = "plugin")]
pub mod paths;
#[cfg(feature = "plugin")]
pub use paths::*;
#[cfg(feature = "plugin")]
mod permissions;
#[cfg(feature = "plugin")]
pub use permissions::*;
#[cfg(feature = "plugin")]
mod picture;
#[cfg(feature = "plugin")]
pub use picture::*;
#[cfg(feature = "plugin")]
mod plan_goals;
#[cfg(feature = "plugin")]
pub use plan_goals::*;
#[cfg(feature = "plugin")]
mod plugin;
#[cfg(feature = "plugin")]
pub use plugin::*;
#[cfg(feature = "pricing")]
mod pricing;
#[cfg(feature = "pricing")]
pub use pricing::*;
#[cfg(all(feature = "process", unix))]
mod process;
#[cfg(all(feature = "process", unix))]
pub use process::*;
#[cfg(feature = "plugin")]
mod programs;
#[cfg(feature = "plugin")]
pub use programs::*;
#[cfg(feature = "plugin")]
mod prompt;
#[cfg(feature = "plugin")]
pub use prompt::*;
#[cfg(feature = "plugin")]
mod provider;
#[cfg(feature = "plugin")]
pub use provider::*;
#[cfg(feature = "plugin")]
mod providers;
#[cfg(feature = "plugin")]
pub use providers::*;
#[cfg(feature = "plugin")]
pub mod redaction;
#[cfg(feature = "plugin")]
pub mod resume;
#[cfg(feature = "plugin")]
mod review;
#[cfg(feature = "plugin")]
pub use review::*;
#[cfg(feature = "plugin")]
mod rows;
#[cfg(feature = "plugin")]
pub use rows::*;
#[cfg(feature = "plugin")]
mod sandbox;
#[cfg(feature = "plugin")]
pub use sandbox::*;
#[cfg(feature = "schema")]
mod schema;
#[cfg(feature = "schema")]
pub use schema::*;
#[cfg(feature = "plugin")]
mod secrets;
#[cfg(feature = "plugin")]
pub use secrets::*;
#[cfg(feature = "plugin")]
mod service;
#[cfg(feature = "plugin")]
pub use service::*;
#[cfg(feature = "plugin")]
mod session;
#[cfg(feature = "plugin")]
pub use session::*;
#[cfg(feature = "plugin")]
pub mod signals;
#[cfg(feature = "plugin")]
mod skill_sources;
#[cfg(feature = "plugin")]
pub use skill_sources::*;
#[cfg(feature = "plugin")]
mod snippet;
#[cfg(feature = "plugin")]
pub use snippet::*;
#[cfg(feature = "plugin")]
mod spend;
#[cfg(feature = "plugin")]
pub use spend::*;
#[cfg(feature = "plugin")]
pub mod spending;
#[cfg(feature = "plugin")]
pub use spending::*;
#[cfg(feature = "plugin")]
mod status;
#[cfg(feature = "plugin")]
pub use status::*;
#[cfg(feature = "plugin")]
mod storage;
#[cfg(feature = "plugin")]
pub use storage::*;
#[cfg(feature = "protocol")]
mod telling;
#[cfg(feature = "protocol")]
pub use telling::*;
#[cfg(feature = "testing")]
pub mod testing;
#[cfg(feature = "plugin")]
mod theme;
#[cfg(feature = "plugin")]
pub use theme::*;
#[cfg(feature = "plugin")]
mod tokens;
#[cfg(feature = "plugin")]
pub use tokens::*;
#[cfg(all(unix, feature = "files"))]
mod unlinked;
#[cfg(all(unix, feature = "files"))]
pub use unlinked::*;
#[cfg(feature = "plugin")]
mod update;
#[cfg(feature = "plugin")]
pub use update::*;
#[cfg(feature = "plugin")]
pub mod usage_file;
#[cfg(feature = "plugin")]
mod workflow_runs;
#[cfg(feature = "plugin")]
pub use workflow_runs::*;
#[cfg(feature = "plugin")]
mod workflow_sources;
#[cfg(feature = "plugin")]
pub use workflow_sources::*;
#[cfg(feature = "plugin")]
mod yaml_field;
#[cfg(feature = "plugin")]
pub use yaml_field::*;

#[cfg(feature = "palette")]
pub mod palette;
#[cfg(feature = "protocol")]
pub mod protocol;
#[cfg(feature = "plugin")]
mod warning;
#[cfg(feature = "plugin")]
pub use warning::*;
#[cfg(feature = "plugin")]
mod widgets;
#[cfg(feature = "plugin")]
pub use widgets::*;
#[cfg(feature = "plugin")]
mod workflow;
#[cfg(feature = "plugin")]
pub use workflow::*;

#[cfg(feature = "plugin")]
pub use futures::stream::BoxStream;
#[cfg(feature = "plugin")]
pub use tokio_util::sync::CancellationToken;

#[cfg(feature = "plugin")]
pub use attachment::{
    Attachment, AttachmentError, Input, Kind as AttachmentKind, MAX_BYTES as MAX_ATTACHMENT_BYTES,
};
// Also the name of a type of `protocol`, which is reached there.
#[cfg(feature = "plugin")]
pub use auto_merge::WhoMerges;
#[cfg(feature = "plugin")]
pub use browsing::{Attached as BrowserAttached, BrowserLink, BrowserSurface};
#[cfg(all(test, not(feature = "host")))]
pub use hooks::SessionState;
#[cfg(feature = "palette")]
pub use palette::Palette;
#[cfg(feature = "plugin")]
pub use protocol::connection::{BrowserAllowed, BrowserDone, RunBrowser};
#[cfg(feature = "protocol")]
pub use protocol::*;
