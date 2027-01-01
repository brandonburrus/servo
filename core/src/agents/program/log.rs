//! What a program did, in the events of a session, so that whatever reads a session's log
//! reads this one too.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use servo_agent_plugin_sdk::{
    AssistantBlock, CallId, CommittedPayload, ContentPart, Event, EventPayload, ExecOutcome,
    FinishReason, MsgId, ReqId, ShellRecord, ToolCall, TurnId, TurnReason, Usage,
};

use crate::events::{DiscardEvents, Emitter, FANOUT_CAPACITY, Fanout};
use crate::id::new_id_string;
use crate::plugins::RedactionBoundary;
use crate::store::BesideLog;

/// The plugin whose agents these are, as its own events name it.
const PLUGIN: &str = "agents";
/// The event that names the conversation of the program.
const SESSION: &str = "program.session";
/// The event with tokens that it used.
const USED: &str = "program.used";

/// The most of an output that is kept.
const OUTPUT_MAX: usize = 32 * 1024;

/// What is known of a program from its log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::agents) struct Known {
    /// What it calls its conversation.
    pub(in crate::agents) session: Option<String>,
    pub(in crate::agents) input: u64,
    pub(in crate::agents) output: u64,
}

impl Known {
    pub(in crate::agents) fn of(events: &[Event]) -> Self {
        let mut known = Self::default();
        for event in events {
            let EventPayload::PluginEvent { plugin, kind, data } = &event.payload else {
                continue;
            };
            if plugin != PLUGIN {
                continue;
            }
            match kind.as_str() {
                SESSION => known.session = data["id"].as_str().map(str::to_owned),
                USED => {
                    let count = |name: &str| data[name].as_u64().unwrap_or_default();
                    known.input = known.input.saturating_add(count("input"));
                    known.output = known.output.saturating_add(count("output"));
                }
                _ => {}
            }
        }
        known
    }
}

/// The log of a program at work.
pub(super) struct Log {
    pub(super) fanout: Arc<Fanout>,
    emitter: Emitter,
    redaction: RedactionBoundary,
    known: Known,
    turn: Option<TurnId>,
    /// What it began that is not over, by the program's own name for it.
    began: BTreeMap<String, (CallId, Instant)>,
}

impl Log {
    /// Go on with the log at `path`, or begin it.
    pub(super) fn open(path: &Path, redaction: RedactionBoundary) -> io::Result<Self> {
        let (file, events) = BesideLog::open(path)?;
        let last = events.iter().filter_map(Event::seq).max().unwrap_or(0);
        let known = Known::of(&events);
        let fanout = Fanout::new(file, Arc::new(DiscardEvents), FANOUT_CAPACITY, events);
        fanout.set_log(path.to_path_buf());
        Ok(Self {
            emitter: Emitter::resume_from(fanout.clone(), last),
            fanout,
            redaction,
            known,
            turn: None,
            began: BTreeMap::new(),
        })
    }

    pub(super) fn known(&self) -> &Known {
        &self.known
    }

    /// Why nothing more is written, once that is so.
    pub(super) fn failure(&self) -> Option<String> {
        self.emitter.failure().map(|error| error.to_string())
    }

    /// It was told `text`, which begins a turn unless one goes on.
    pub(super) fn told(&mut self, text: &str) {
        let steered = self.turn.is_some();
        if !steered {
            let turn = TurnId::from(new_id_string());
            self.emitter.commit(CommittedPayload::TurnStarted {
                turn_id: turn.clone(),
            });
            self.turn = Some(turn);
        }
        self.emitter.commit(CommittedPayload::UserMessage {
            msg_id: MsgId::from(new_id_string()),
            content: vec![ContentPart::Text {
                text: self.redaction.redact_text(text),
            }],
            typed: None,
            keyed: Vec::new(),
            steered,
            queue_id: None,
            drafted: false,
        });
    }

    fn reply(&self, block: AssistantBlock, reason: &str) {
        self.emitter.commit(CommittedPayload::ModelResponse {
            req_id: ReqId::from(new_id_string()),
            msg_id: MsgId::from(new_id_string()),
            blocks: vec![block],
            reasoning_details: None,
            reasoning_field: None,
            served: None,
            thought_ms: None,
            finish_reason: FinishReason::new(reason),
            usage: Usage::default(),
            latency_ms: 0,
            reply_blob: None,
            reply_sha256: None,
            interrupted: false,
        });
    }

    pub(super) fn said(&self, text: &str) {
        let block = AssistantBlock::text(self.redaction.redact_text(text));
        self.reply(block, FinishReason::STOP);
    }

    pub(super) fn began(&mut self, id: String, what: &str, about: &str) {
        let what = self.redaction.redact_text(what);
        let about = self.redaction.redact_text(about);
        let call_id = CallId::from(new_id_string());
        let arguments = json!({ "command": what, "description": about }).to_string();
        let call = ToolCall::new(call_id.clone(), "bash".to_owned(), arguments);
        self.reply(AssistantBlock::tool_call(call), FinishReason::TOOL_CALLS);
        self.emitter.commit(CommittedPayload::ToolStarted {
            call_id: call_id.clone(),
            description: about,
            command: what,
            timeout_s: 0,
            shell: None,
            allowed: None,
        });
        self.began.insert(id, (call_id, Instant::now()));
    }

    pub(super) fn ended(&mut self, id: &str, output: &str, failed: bool) {
        if let Some((call, since)) = self.began.remove(id) {
            let outcome = outcome(since, &self.redaction.redact_text(output));
            self.finish_call(call, outcome.with_exit_code(Some(i32::from(failed))));
        }
    }

    fn finish_call(&self, call_id: CallId, outcome: ExecOutcome) {
        self.emitter.commit(CommittedPayload::ToolFinished {
            call_id,
            outcome,
            shell_reset: false,
            cwd: None,
            shell: ShellRecord::default(),
            parts: Vec::new(),
            annotations: Vec::new(),
        });
    }

    fn note(&self, kind: &str, data: serde_json::Value) {
        self.emitter.commit(CommittedPayload::PluginEvent {
            plugin: PLUGIN.to_owned(),
            kind: kind.to_owned(),
            data,
        });
    }

    pub(super) fn session(&mut self, id: String) {
        if self.known.session.as_ref() != Some(&id) {
            self.note(SESSION, json!({ "id": id }));
            self.known.session = Some(id);
        }
    }

    pub(super) fn used(&mut self, input: u64, output: u64) {
        self.note(USED, json!({ "input": input, "output": output }));
        self.known.input = self.known.input.saturating_add(input);
        self.known.output = self.known.output.saturating_add(output);
    }

    /// The turn is over. Gives which one it was.
    pub(super) fn over(&mut self, reason: TurnReason) -> Option<TurnId> {
        for (_, (call, since)) in std::mem::take(&mut self.began) {
            self.finish_call(call, outcome(since, "").with_interrupted(true));
        }
        let turn = self.turn.take()?;
        self.emitter.commit(CommittedPayload::TurnFinished {
            turn_id: turn.clone(),
            reason,
            stopped_by: None,
        });
        Some(turn)
    }
}

/// How something that printed `output` went.
fn outcome(since: Instant, output: &str) -> ExecOutcome {
    let ms = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
    let kept = shortened(output);
    let mut outcome = ExecOutcome::new(ms, kept);
    outcome.output_bytes = output.len() as u64;
    outcome.output_lines = output.lines().count() as u64;
    outcome
}

/// `output` without its middle when it is long.
fn shortened(output: &str) -> String {
    if output.len() <= OUTPUT_MAX {
        return output.to_owned();
    }
    let half = OUTPUT_MAX / 2;
    let head = &output[..output.floor_char_boundary(half)];
    let tail = &output[output.ceil_char_boundary(output.len() - half)..];
    let left = output.len() - head.len() - tail.len();
    format!("{head}\n[... {left} bytes left out ...]\n{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(path: &Path) -> Log {
        let redaction = RedactionBoundary::default();
        Log::open(path, redaction).unwrap()
    }

    #[test]
    fn what_it_did_reads_as_a_session_and_its_facts_add_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agents/2.jsonl");
        let mut first = log(&path);
        first.told("look");
        first.session("abc".to_owned());
        first.session("abc".to_owned());
        first.began("t1".to_owned(), "ls src", "List the source");
        assert_eq!(first.fanout.activity().as_deref(), Some("List the source"));
        first.told("and the tests");
        first.ended("t1", "lib.rs", false);
        first.began("t2".to_owned(), "sleep 9", "");
        first.said("Fine.");
        first.used(10, 2);
        let turn = first.over(TurnReason::Completed).unwrap();
        assert_eq!(first.over(TurnReason::Completed), None);

        let mut second = log(&path);
        assert_eq!(second.known().session.as_deref(), Some("abc"));
        second.used(5, 1);
        let events = BesideLog::events(&path).unwrap();
        let known = Known::of(&events);
        assert_eq!((known.input, known.output), (15, 3));
        let sessions = events.iter().filter(|event| {
            matches!(&event.payload, EventPayload::PluginEvent { kind, .. } if kind == SESSION)
        });
        assert_eq!(sessions.count(), 1);
        assert_eq!(crate::agents::record::turn_since(&events, None), Some(turn));
        let entries = servo_agent_plugin_sdk::Transcript::from_events_ref(&events);
        let said: Vec<String> = entries.entries().iter().map(|e| e.message.text()).collect();
        assert!(said.iter().any(|text| text.contains("lib.rs")), "{said:?}");
    }

    #[test]
    fn a_long_output_loses_its_middle() {
        let text = "é".repeat(OUTPUT_MAX);
        let kept = shortened(&text);
        assert!(kept.len() < OUTPUT_MAX + 60);
        assert!(kept.contains("bytes left out"));
        assert_eq!(shortened("short"), "short");
    }
}
