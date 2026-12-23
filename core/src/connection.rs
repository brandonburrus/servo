//! The session connection: how a surface in another process drives a session.
//!
//! Protocol: `spec/tech/detached-sessions.md#the-connection`. Its messages are
//! typed in [`servo_agent_sdk::protocol::connection`]; [`wire`] carries them.

mod wire;
