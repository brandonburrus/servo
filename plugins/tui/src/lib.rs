//! The terminal frontend, kept removable: `servo-agent-core` does not know it exists,
//! the desktop surface will never link it.
//!
//! What it is: one session on the whole screen. A reply streams in as markdown, a
//! command shows its tail as it prints and its saved output when asked for, and the
//! line at the bottom is a prompt that queues instead of dropping what is typed. The
//! keyboard is crossterm's, the drawing is ratatui's, and the session is whatever
//! `servo-agent-plugin-sdk` says a session is — nothing here reaches past the handle.

mod adornments;
mod agents;
mod ansi;
mod app;
mod aside;
mod attach;
mod browser;
mod calls;
mod cells;
mod changed;
mod changelog;
mod clicks;
mod clipboard;
mod commands;
mod compose;
mod cost;
mod cut_off;
mod daylight;
mod diagram;
mod dictation;
mod diff;
mod editor;
mod elsewhere;
mod error_hint;
mod figures;
mod files;
mod fill;
mod flash;
mod flow;
mod form;
mod frontend;
mod handoff;
mod held;
mod help;
mod highlight;
mod history;
mod importing;
mod input;
mod joining;
mod keybinds;
mod keymap;
mod keymap_file;
mod leaving;
mod lights;
mod links;
mod list;
mod logo;
mod look;
mod markdown;
mod mention;
mod menu;
mod models;
mod naming;
mod notice;
mod notify;
mod numbers;
mod offers;
mod opener;
mod opening;
mod pace;
mod page_keys;
mod pager;
mod palette_style;
mod panes;
mod passing;
mod picker;
mod pictures;
mod plugin;
mod proof;
mod queue;
mod reader;
mod readout;
mod reviewing;
mod rows;
mod seen;
mod selecting;
mod sessions;
mod setup;
mod since;
mod snippets;
mod steps;
mod surface;
mod tab;
mod terminal;
mod tips;
mod trace;
mod upkeep;
mod usage;
mod view;
mod whole;
mod widgets;
mod words;
mod written;

pub use changelog::release_notes;
pub use clipboard::copy_with_a_tool;
pub use history::{add_prompt, forget, prompts};
pub use opener::open as open_in_browser;
pub use plugin::plugin;
pub use view::run::{RunLook, RunOutput, RunStreams};
