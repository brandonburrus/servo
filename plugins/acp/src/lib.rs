//! `servo acp`: Servo as an agent inside an editor, over the Agent Client Protocol.
//!
//! This is a translator between two pipes and holds no session. On one side is the editor, on
//! the other `servo rpc`, whose rules for trust, for a lost client, and for a slow one hold
//! here too. The design is `spec/tech/editors.md`.

mod acp;
mod agent;
mod asking;
mod changes;
mod chat;
mod draw;
mod menus;
mod peer;
mod prompt;
mod reviewing;
mod servers;
#[cfg(test)]
mod tests;
mod text;

pub use agent::{Unreadable, serve};
