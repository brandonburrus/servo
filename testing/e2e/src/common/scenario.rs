//! The scenario file format: what the fake model replies, what the frontend
//! does, and what must be true afterwards.
//!
//! Everything is `deny_unknown_fields`, because a scenario that silently ignores
//! a misspelled key stops asserting the thing its name promises.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

/// One scenario, read from `scenarios/<name>.yaml`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    /// What the fake model answers, one entry per request, in order.
    pub reply: Vec<Reply>,
    /// What the frontend does, one entry per `servo` process.
    pub actions: Vec<Action>,
    /// What must be true once every process has exited.
    pub expect: Expect,
}

impl Scenario {
    /// Read `scenarios/<name>.yaml`.
    ///
    /// # Panics
    ///
    /// If the file is missing or does not match this module's schema: a scenario
    /// that cannot be read is a test that never ran.
    #[must_use]
    pub fn load(name: &str) -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("scenarios")
            .join(format!("{name}.yaml"));
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()));
        let text = text.replace("{version}", env!("CARGO_PKG_VERSION"));
        // Only a scenario that names the MCP fixture server needs it built.
        let text = if text.contains("{mcp_fixture}") {
            let server = super::harness::binary(super::harness::MCP_FIXTURE);
            text.replace("{mcp_fixture}", &server.display().to_string())
        } else {
            text
        };
        serde_saphyr::from_str(&text)
            .unwrap_or_else(|error| panic!("parsing {}: {error}", path.display()))
    }
}

/// What one request gets, and what it must be.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    /// What the incoming request must carry before this reply is sent.
    #[serde(default)]
    pub assert: Assert,
    /// The assistant's text, when this reply is prose.
    #[serde(default)]
    pub text: Option<String>,
    /// The commands the assistant asks for, when this reply is tool calls.
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
    /// Answer with this HTTP status instead of a body.
    #[serde(default)]
    pub status: Option<u16>,
    /// Send `Retry-After` with a failure, in seconds.
    #[serde(default)]
    pub retry_after_s: Option<u64>,
    /// Hold the answer back, so an interrupt has something to land in.
    #[serde(default)]
    pub delay_ms: u64,
    /// The `usage` object the endpoint sends, spelled the way that endpoint spells
    /// it, in place of the default of one token each way. For a scenario about
    /// what the client reads out of it.
    #[serde(default)]
    pub usage: Option<serde_json::Value>,
    /// The whole body of a `status` reply, in place of the default
    /// `{"error":{"message":"scenario failure"}}`. For an endpoint that says what
    /// kind of failure it is.
    #[serde(default)]
    pub error_body: Option<serde_json::Value>,
    /// Extra response headers, on `status` replies and on normal ones. A value
    /// may carry `{now+Ns}` or `{now-Ns}`, which becomes the HTTP date that far
    /// from the moment the reply is sent.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// The model's thought, sent as `reasoning_content`.
    #[serde(default)]
    pub reasoning_content: Option<String>,
    /// The model's thought under the other spelling, `reasoning`.
    #[serde(default)]
    pub reasoning: Option<String>,
    /// Text the endpoint refuses with, sent as `refusal` with no `content`.
    #[serde(default)]
    pub refusal: Option<String>,
    /// The `finish_reason` the endpoint ends the reply with, in place of `stop`
    /// (or `tool_calls` when the reply asks for commands).
    #[serde(default)]
    pub finish_reason: Option<String>,
    /// Which model answered, spelled the way a gateway reports it.
    #[serde(default)]
    pub served: Option<Served>,
}

/// What the endpoint says about who answered, at the top level of the body (or of
/// every chunk, when streamed). Each field is sent only when named.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Served {
    /// The model that answered, which a gateway may have routed elsewhere.
    pub model: Option<String>,
    /// The backend configuration that answered; a change means a cold cache.
    pub system_fingerprint: Option<String>,
    /// The tier the request was served on.
    pub service_tier: Option<String>,
}

/// Assertions on the request a reply answers.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assert {
    /// How many entries `messages[]` must carry.
    pub messages: Option<usize>,
    /// Whether the request must offer the `bash` tool.
    pub tools: Option<bool>,
    /// A pattern the newest `tool` message's content must match.
    pub last_tool_result: Option<String>,
    /// A pattern the serialized tool schema must match.
    pub tool_schema: Option<String>,
    /// A pattern the whole serialized request body must match.
    pub body: Option<String>,
    /// A pattern the whole serialized request body must not match. The half a
    /// presence-only assertion cannot state: that a prompt stopped listing a
    /// command, or stopped carrying a block.
    pub body_not: Option<String>,
    /// The exact `Authorization` header the request must carry.
    pub authorization: Option<String>,
    /// How long, at least, since the endpoint sent its previous reply this
    /// request must have arrived. The only way to show a `Retry-After` was
    /// waited out and not just retried.
    pub min_gap_ms: Option<u64>,
    /// Whether the request must be the previous request with more after it: the
    /// same tool schema and the same messages, in the same order, byte for byte
    /// once parsed. This is what a provider's prompt cache reads, so a request
    /// that fails it starts the cache cold. It needs an earlier request.
    #[serde(default)]
    pub extends_previous: bool,
}

/// One call the assistant asks for.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolCall {
    /// The tool to call. `bash` is the only one this build has.
    pub name: String,
    /// The arguments, as the wire carries them: a JSON object.
    pub arguments: serde_json::Value,
}

/// One `servo` process, and what happens to it while it runs.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    /// The binary to run, when the scenario needs the fixture plugin.
    #[serde(default = "default_bin")]
    pub bin: String,
    /// Arguments after `servo`, e.g. `["run", "say hello"]`.
    pub run: Vec<String>,
    /// What to write to stdin, which is then closed.
    #[serde(default)]
    pub stdin: Option<String>,
    /// Signals to deliver while the process runs.
    #[serde(default)]
    pub signals: Vec<Signal>,
    /// Kill the process if it has not exited by then. A hung process must fail
    /// the scenario rather than hang the suite.
    #[serde(default = "default_wait_ms")]
    pub wait_ms: u64,
    /// Environment for this process, layered over the harness's.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Variables the harness sets that this process must not see. For the state a
    /// machine that was never pointed at an endpoint is in.
    #[serde(default)]
    pub unset_env: Vec<String>,
    /// Files to write before the process starts, relative to the scratch
    /// directory. For a run whose config must differ from the earlier run's.
    #[serde(default)]
    pub write: BTreeMap<String, String>,
    /// Files to rewrite before the process starts, relative to the scratch
    /// directory. For the state a crash leaves behind: an index entry that never
    /// caught up, which nothing but a killed process could produce.
    #[serde(default)]
    pub replace: BTreeMap<String, Replace>,
}

/// One string replacement a scenario makes in a file a process will read.
///
/// The text being spent is asserted to be there, so a scenario that stops
/// applying its own fault fails instead of quietly passing on clean state.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replace {
    /// The text that must be there and is replaced.
    pub from: String,
    /// What replaces it.
    pub to: String,
}

fn default_wait_ms() -> u64 {
    10_000
}

fn default_bin() -> String {
    "servo".to_owned()
}

/// One signal, and when to send it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    /// What the clock counts from.
    #[serde(default)]
    pub after: Since,
    /// With `after: request`, how many requests the endpoint must have received
    /// before the countdown starts. Absent means the first, which is the moment
    /// the process is certainly inside its turn; a larger number is for a kill
    /// that has to land after a session below it has started, which a nested
    /// scenario cannot say by the clock alone.
    #[serde(default)]
    pub requests: Option<usize>,
    pub after_ms: u64,
    pub signal: Name,
}

/// Where a signal's countdown starts.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Since {
    /// The moment the process was spawned.
    ///
    /// Only for signals that do not care whether the loop has started yet: a
    /// signal sent before the frontend installs its handler kills the process
    /// with the default disposition, which is a race, not a scenario.
    #[default]
    Start,
    /// Once the fake endpoint has received a request, so the process is
    /// certainly inside the turn it is being interrupted in.
    Request,
}

/// The signals a scenario may send.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Name {
    /// What Ctrl-C sends, and what the frontend watches for.
    Int,
    /// The polite shutdown.
    Term,
    /// The one that cannot be caught.
    Kill,
    /// A terminal hangup.
    Hup,
    /// A terminal quit.
    Quit,
}

/// What must be true once every process has exited.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    /// One entry per action, in the same order.
    #[serde(default)]
    pub processes: Vec<ProcessExpect>,
    /// Events that must appear, in order, in the `--json` stream.
    #[serde(default)]
    pub events: Vec<EventExpect>,
    /// How many requests the endpoint must have received in total.
    pub requests: Option<usize>,
    /// A file under the scratch directory that must have stopped changing once
    /// the last process exited. A command outlives the process that started it,
    /// so a file still being appended to is a command nothing stopped.
    pub quiet: Option<String>,
    /// Text no file under `.servo/sessions` may contain, so a secret that was
    /// redacted on the wire cannot still sit in the session log.
    #[serde(default)]
    pub session_log_absent: Vec<String>,
}

/// What one process must have done.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessExpect {
    /// The exit status. On Unix a signal death is `128 + signal`, as a shell
    /// reports it.
    pub exit: Option<i32>,
    /// Text the process's stdout must contain.
    #[serde(default)]
    pub stdout_contains: Vec<String>,
    /// Text the process's stderr must contain.
    #[serde(default)]
    pub stderr_contains: Vec<String>,
    /// Text the process's stdout must not contain. Absence is what tells a
    /// streamed reply from one the run held back to the end.
    #[serde(default)]
    pub stdout_absent: Vec<String>,
    /// Text the process's stderr must not contain, so diagnostics cannot leak
    /// a value that did not reach stdout.
    #[serde(default)]
    pub stderr_absent: Vec<String>,
    /// A file under the scratch directory that must have stopped changing once
    /// this process exited, checked before the next one starts. `Expect::quiet`
    /// only holds at the end, where a later process may be what stopped the
    /// command, so this is the one that shows a process stopped it itself.
    #[serde(default)]
    pub quiet: Option<String>,
}

/// One event the log must carry.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventExpect {
    /// The `type` field's value.
    #[serde(rename = "type")]
    pub kind: String,
    /// The `reason` field's value, for the events that have one.
    pub reason: Option<String>,
    /// The `decision` field's value, on `approval.resolved`.
    pub decision: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::Reply;

    #[test]
    fn a_reply_reads_every_field_the_endpoint_can_be_scripted_with() {
        let reply: Reply = serde_saphyr::from_str(
            r#"
status: 429
error_body: { error: { code: insufficient_quota } }
headers: { retry-after-ms: "1500" }
refusal: no
finish_reason: content_filter
served: { model: other, system_fingerprint: fp, service_tier: flex }
assert: { min_gap_ms: 100 }
"#,
        )
        .expect("a reply with every new field");
        assert_eq!(reply.status, Some(429));
        assert_eq!(reply.headers["retry-after-ms"], "1500");
        assert_eq!(reply.refusal.as_deref(), Some("no"));
        assert_eq!(reply.finish_reason.as_deref(), Some("content_filter"));
        let served = reply.served.expect("served");
        assert_eq!(served.service_tier.as_deref(), Some("flex"));
        assert_eq!(reply.assert.min_gap_ms, Some(100));
    }

    #[test]
    fn a_misspelled_key_is_an_error_not_a_silent_no_op() {
        assert!(serde_saphyr::from_str::<Reply>("refusel: no").is_err());
        assert!(serde_saphyr::from_str::<Reply>("served: { modle: x }").is_err());
        assert!(serde_saphyr::from_str::<Reply>("assert: { min_gap: 1 }").is_err());
    }
}
