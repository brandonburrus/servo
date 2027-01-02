//! The session connection: how a surface in another process drives a session.
//!
//! Protocol: `spec/tech/protocols.md#session-connection`. Its messages are typed in
//! [`servo_agent_plugin_sdk::protocol::connection`]. [`Server`] serves one session to any
//! number of clients, and [`Client`] is a surface's end. Both work over any stream, and
//! [`Listener`] and [`Client::connect`] put them on a private Unix socket.
//!
//! Nothing here decides when a session runs apart from its surface: a host does, and
//! this is what it serves.

mod agents;
mod attendance;
mod browsing;
mod canvases;
mod client;
mod commanding;
mod completing;
mod giving;
mod link;
mod mcp_views;
mod permission;
mod placing;
mod raw;
mod remote;
mod server;
mod services;
mod state;
pub(crate) use state::branch_at;
mod wire;

pub use attendance::{Attendance, Door, Left};
pub use client::{Answering, Client, Connected, FromHost, HostSaid, lane_named};
pub use placing::{Asker, Goes, Placing};
pub use raw::{GREETING, RawHost};
pub use remote::{RemoteSession, Waited};
pub use server::{Listener, Server, blob_part, socket_path};
pub use wire::{
    Incoming, Lane, Outbound, Pushed, Reader, WireError, encode_refusal, encode_reply, encode_tell,
    pass_call, pass_reply, pass_tell,
};
