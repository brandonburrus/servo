//! Automations: tasks that start without the owner.

mod command;
mod desk;
mod file;
mod limits;
mod listing;
mod log;
mod manage;
mod schedule;
mod state;
mod words;

pub use manage::{Automations, Proposal};
