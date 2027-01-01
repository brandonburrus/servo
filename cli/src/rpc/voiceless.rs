//! What an app is told about voice input by a build that has none.

use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::rpc::{ReadVoice, VoiceState};
use servo_agent_plugin_sdk::{EmptyResult, ErrorCode, RpcError};

use super::App;
use super::workspaces::Result;

pub(super) async fn status(_: Arc<App>, _: ReadVoice) -> Result<VoiceState> {
    Ok(VoiceState::Unsupported)
}

pub(super) use refused as install;
pub(super) use refused as remove;
pub(super) use refused as start;
pub(super) use refused as stop;
pub(super) use refused as cancel;

pub(super) async fn refused<C>(_: Arc<App>, _: C) -> Result<EmptyResult> {
    Err(RpcError::of(
        ErrorCode::NotAvailable,
        "this build of Servo has no voice input",
        "type the message instead",
    ))
}
