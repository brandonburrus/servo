//! Frozen encoder version 4: canonical reasoning effort, prompt-cache markers,
//! and image/PDF attachments.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{ModelRequest, Result, WireRequest};

use super::base::{self, Rules};

const RULES: Rules = Rules {
    settings: true,
    one_choice: false,
    joins_tool_text: false,
    relayed: false,
};

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    base::encode_body(RULES, model, extra_body, req)
}
