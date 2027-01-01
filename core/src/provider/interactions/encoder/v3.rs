//! Frozen encoder version 3: version 2, with Servo's own messages between `<harness>` tags.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{ModelRequest, Result, WireRequest};

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    super::v2::encode_body(model, extra_body, &req.with_harness_tags())
}
