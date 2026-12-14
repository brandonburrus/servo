//! The terminal frontend, kept removable: `servo-core` does not know it exists, and
//! the desktop surface will never link it.
//!
//! What it is: one session on the whole screen. A reply streams in as markdown, a
//! command shows its tail as it prints and its saved output when asked for, and the
//! line at the bottom is a prompt that queues instead of dropping what is typed. The
//! keyboard is crossterm's, the drawing is ratatui's, and the session is whatever
//! `servo-plugin-api` says a session is — nothing here reaches past the handle.

mod ansi;
mod app;
mod commands;
mod compose;
mod frontend;
mod history;
mod input;
mod list;
mod markdown;
mod menu;
mod neonchalk;
mod notice;
pub mod palette;
mod picker;
mod plugin;
mod surface;
mod terminal;
mod trace;
mod view;

pub use palette::{Palette, Role};
pub use plugin::plugin;
