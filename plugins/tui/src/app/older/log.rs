//! A log written by hand, and what a surface shows of it.

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use servo_agent_plugin_sdk::protocol::ExecOutcome;
use servo_agent_plugin_sdk::{
    AssistantBlock, CommittedPayload, ContentPart, FinishReason, HistoryPage, InvocationId, MsgId,
    ReportedAgent, ReqId, ServedBy, ToolCall, TurnId, Usage,
};

use super::super::*;

/// How far the events of a log are apart, in milliseconds.
pub(crate) const EVERY: u64 = 250;

/// `ms` after the Unix epoch, as an event is stamped.
fn stamp(ms: u64) -> String {
    // The civil date of a day number, from March on, in eras of 400 years.
    let days = ms / 86_400_000 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let shifted = (5 * day + 2) / 153;
    let date = day - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year + era * 400 + u64::from(month <= 2);
    format!(
        "{year}-{month:02}-{date:02}T{:02}:{:02}:{:02}.{:03}Z",
        ms / 3_600_000 % 24,
        ms / 60_000 % 60,
        ms / 1_000 % 60,
        ms % 1_000
    )
}

#[test]
fn a_stamp_reads_back_as_the_moment_it_names() {
    for ms in [0, 951_782_400_123, 1_798_000_000_000, 1_830_297_599_999] {
        assert_eq!(crate::commands::millis_of(&stamp(ms)), Some(ms as i64));
    }
    assert_eq!(stamp(951_782_400_123), "2000-02-29T00:00:00.123Z");
}

/// The events of a log, [`EVERY`] apart.
#[derive(Clone, Default)]
pub(crate) struct Log {
    pub(crate) events: Vec<Event>,
}

impl Log {
    /// Say that a router used `models` for the reply that comes last.
    pub(crate) fn routed(&mut self, router: &str, models: &[&str]) -> &mut Self {
        let last = self.events.last_mut().map(|event| &mut event.payload);
        let Some(EventPayload::ModelResponse { served, .. }) = last else {
            panic!("a reply comes last");
        };
        let models = models.iter().map(|&model| model.to_owned()).collect();
        let routed = servo_agent_plugin_sdk::protocol::Routed::new(router, models);
        *served = Some(ServedBy::default().with_routed(Some(routed)));
        self
    }

    pub(crate) fn add(&mut self, payload: CommittedPayload) -> &mut Self {
        let seq = self.events.len() as u64 + 1;
        let day = 1_798_000_000_000;
        self.events
            .push(Event::committed(seq, stamp(day + seq * EVERY), payload));
        self
    }

    /// The same log, whose last event was written `ago` milliseconds before now.
    pub(crate) fn written(mut self, ago: u64) -> Self {
        let last = crate::agents::now_ms() - ago;
        let count = self.events.len() as u64;
        for (event, at) in self.events.iter_mut().zip(1..) {
            let stamped = stamp(last - (count - at) * EVERY);
            event.stamp.as_mut().expect("it is committed").ts = stamped;
        }
        self
    }

    /// The person's words, and the turn they open.
    pub(crate) fn turn(&mut self, words: &str) -> &mut Self {
        self.said(words, false).add(CommittedPayload::TurnStarted {
            turn_id: TurnId::from(format!("turn of {words}")),
        })
    }

    pub(crate) fn said(&mut self, words: &str, steered: bool) -> &mut Self {
        self.add(CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from(format!("m{}", self.events.len())),
            content: vec![ContentPart::Text {
                text: words.to_owned(),
            }],
            steered,
            queue_id: None,
        })
    }

    pub(crate) fn turn_ends(&mut self, words: &str, reason: TurnReason) -> &mut Self {
        self.add(CommittedPayload::TurnFinished {
            turn_id: TurnId::from(format!("turn of {words}")),
            reason,
            stopped_by: None,
        })
    }

    /// A reply that thought for `thought_ms`, said `text`, and called `calls`.
    pub(crate) fn reply(
        &mut self,
        thought_ms: Option<u64>,
        text: &str,
        calls: &[&str],
    ) -> &mut Self {
        let mut blocks = Vec::new();
        if thought_ms.is_some() {
            blocks.push(AssistantBlock::reasoning("weighing it".to_owned(), None));
        }
        if !text.is_empty() {
            blocks.push(AssistantBlock::text(text.to_owned()));
        }
        for call in calls {
            blocks.push(AssistantBlock::ToolCall(ToolCall::new(
                CallId::new(*call),
                "bash".to_owned(),
                format!(r#"{{"command":"do {call}"}}"#),
            )));
        }
        let said = self.events.len() as u64;
        self.add(CommittedPayload::ModelResponse {
            req_id: ReqId::from(format!("r{said}")),
            msg_id: MsgId::from(format!("a{said}")),
            blocks,
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::new(1_000 + said, 100 + said, None, None),
            latency_ms: 1,
            thought_ms,
            reply_blob: None,
            reply_sha256: None,
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        })
    }

    /// The model is asked for a reply.
    pub(crate) fn asks(&mut self) -> &mut Self {
        let hash = || servo_agent_plugin_sdk::Sha256Hex::new("0".repeat(64));
        self.add(CommittedPayload::ModelRequest {
            shared_prompt: None,
            turn_id: TurnId::from("turn"),
            req_id: ReqId::from("r"),
            attempt: 1,
            provider: "a".to_owned(),
            api: "chat".to_owned(),
            encoder_version: 1,
            model: "model".to_owned(),
            message_ids: Vec::new(),
            message_count: 1,
            message_ids_hash: 0,
            context_policy: None,
            context_edits: 0,
            messages_blob: None,
            tools_blob: None,
            params: serde_json::Map::new(),
            reasoning_effort: None,
            system_prompt_sha256: hash(),
            body_sha256: hash(),
            body_len: 0,
            cache_markers: false,
            cache_ttl: None,
            cache_key: None,
            max_output_tokens: None,
            thinking_digest: None,
            dialect: servo_agent_plugin_sdk::Dialect::default(),
        })
    }

    pub(crate) fn call_starts(&mut self, call: &str) -> &mut Self {
        self.add(CommittedPayload::ToolStarted {
            call_id: CallId::new(call),
            description: format!("Doing {call}"),
            command: format!("do {call}"),
            timeout_s: 60,
            shell: None,
            allowed: None,
        })
    }

    pub(crate) fn call_ends(&mut self, call: &str, exit: i32) -> &mut Self {
        self.add(CommittedPayload::ToolFinished {
            call_id: CallId::new(call),
            shell_reset: false,
            cwd: None,
            outcome: outcome(call, exit),
            parts: Vec::new(),
            annotations: Vec::new(),
            shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
        })
    }

    pub(crate) fn call(&mut self, call: &str, exit: i32) -> &mut Self {
        self.call_starts(call).call_ends(call, exit)
    }

    /// A command that the call `call` runs through Servo.
    pub(crate) fn nested(&mut self, call: &str, name: &str, argv: &[&str]) -> &mut Self {
        self.nested_starts(call, name, argv)
            .nested_ends(call, name, 0)
    }

    pub(crate) fn nested_starts(&mut self, call: &str, name: &str, argv: &[&str]) -> &mut Self {
        self.add(CommittedPayload::CommandInvoked {
            call_id: Some(CallId::new(call)),
            invocation_id: InvocationId::from(format!("{call} {name}")),
            name: name.to_owned(),
            argv: argv.iter().map(|&arg| arg.to_owned()).collect(),
        })
    }

    pub(crate) fn nested_ends(&mut self, call: &str, name: &str, exit_code: i32) -> &mut Self {
        self.add(CommittedPayload::CommandFinished {
            invocation_id: InvocationId::from(format!("{call} {name}")),
            exit_code,
            duration_ms: 5,
        })
    }

    pub(crate) fn agent(&mut self, id: &str, label: &str) -> &mut Self {
        self.add(CommittedPayload::AgentQueued {
            id: id.to_owned(),
            label: label.to_owned(),
            spec: serde_json::from_value(serde_json::json!({"task": "review"})).expect("a spec"),
        })
    }

    pub(crate) fn agent_ends(&mut self, id: &str, state: AgentState) -> &mut Self {
        self.add(CommittedPayload::AgentEnded {
            id: id.to_owned(),
            state,
            child_id: None,
            turn: None,
            reported: false,
        })
    }

    pub(crate) fn agent_answers(&mut self, id: &str, words: &str) -> &mut Self {
        self.add(CommittedPayload::AgentReport {
            msg_id: MsgId::from(format!("m{}", self.events.len())),
            content: format!("[k3 agent {id} begins]\n{words}\n[k3 agent {id} ends]"),
            agents: vec![ReportedAgent::new(id, None, None)],
        })
    }

    pub(crate) fn shell(&mut self, id: &str) -> &mut Self {
        self.shell_starts(id).shell_ends(id)
    }

    pub(crate) fn shell_starts(&mut self, id: &str) -> &mut Self {
        self.add(CommittedPayload::ShellStarted {
            shell_id: CallId::new(id),
            command: format!("do {id}"),
            timeout_s: 60,
        })
    }

    pub(crate) fn shell_ends(&mut self, id: &str) -> &mut Self {
        self.add(CommittedPayload::ShellFinished {
            shell_id: CallId::new(id),
            msg_id: MsgId::from(format!("m{}", self.events.len())),
            command: format!("do {id}"),
            outcome: outcome(id, 0),
        })
    }

    /// The events from the one numbered `seq` on, as the page a surface opens with.
    pub(crate) fn from(&self, seq: usize) -> HistoryPage {
        HistoryPage::new(self.events[seq - 1..].to_vec(), seq > 1)
    }

    /// The events from `seq` up to the one before `end`.
    pub(crate) fn between(&self, seq: usize, end: usize) -> HistoryPage {
        HistoryPage::new(self.events[seq - 1..end - 1].to_vec(), seq > 1)
    }

    /// The `seq` the next event gets.
    pub(crate) fn next(&self) -> usize {
        self.events.len() + 1
    }
}

fn outcome(id: &str, exit: i32) -> ExecOutcome {
    let output = format!("{id} printed this\nand this\n");
    ExecOutcome::new(1_500, output.clone())
        .with_exit_code(Some(exit))
        .with_output_bytes(output.len() as u64)
        .with_output_lines(2)
}

/// A surface that opened on `page`.
pub(crate) fn opened(page: HistoryPage, transcript: TranscriptVerbosity) -> App {
    let mut app = App::new("a/model".to_owned(), History::at(None));
    app.opened("/work/project");
    app.palette = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
    app.transcript = transcript;
    replay(&mut app, page, &[]);
    app
}

/// Read `page`, the newest of the log, as a session does that is opened.
pub(crate) fn replay(app: &mut App, page: HistoryPage, warnings: &[Warning]) {
    app.begin(&page);
    let event = |event| StreamItem::Event {
        event: Box::new(event),
        queued_at_unix_us: None,
    };
    app.replay(page.events.into_iter().map(event), warnings);
}

/// Draw one frame of `app`, as its loop does, and give the rows of it.
pub(crate) fn frame(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
    let mut settled = crate::view::Settled::default();
    terminal
        .draw(|frame| settled = crate::view::draw(frame, &crate::view::View::from(&*app)))
        .expect("it draws");
    app.settle(settled);
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            let row: String = (0..width).map(|x| buffer[(x, y)].symbol()).collect();
            row.trim_end().to_owned()
        })
        .collect()
}

/// Everything the transcript of `app` says, and what is around it.
pub(crate) fn everything(app: &mut App) -> Vec<String> {
    let mut rows = frame(app, 80, 1_500);
    rows.dedup_by(|row, before| row.is_empty() && before.is_empty());
    rows
}

pub(crate) const BOTH: [TranscriptVerbosity; 2] =
    [TranscriptVerbosity::Full, TranscriptVerbosity::Condensed];

/// Numbers that look random and are the same in every run.
pub(crate) struct Dice(u64);

impl Dice {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    /// One of the numbers below `sides`.
    pub(crate) fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % sides
    }

    pub(crate) fn one_in(&mut self, sides: usize) -> bool {
        self.roll(sides) == 0
    }
}

impl Log {
    /// A log of `turns` turns, with a bit of everything a session writes in it.
    pub(crate) fn random(dice: &mut Dice, turns: usize) -> Self {
        Self::random_with(dice, turns, true)
    }

    /// The same without agents, whose answers are named by what a page long before says.
    pub(crate) fn random_alone(dice: &mut Dice, turns: usize) -> Self {
        Self::random_with(dice, turns, false)
    }

    fn random_with(dice: &mut Dice, turns: usize, agents: bool) -> Self {
        let mut log = Self::default();
        let mut started = agents.then(Vec::new);
        for turn in 0..turns {
            if dice.one_in(4) {
                log.shell(&format!("shell {turn}"));
            }
            let words = format!("question {turn}");
            log.turn(&words);
            for round in 0..1 + dice.roll(4) {
                log.random_round(dice, &format!("{turn}.{round}"), &mut started);
            }
            let reason = match dice.roll(5) {
                0 => TurnReason::Interrupted,
                1 => TurnReason::Error,
                _ => TurnReason::Completed,
            };
            log.turn_ends(&words, reason);
        }
        log
    }

    fn random_round(
        &mut self,
        dice: &mut Dice,
        id: &str,
        agents: &mut Option<Vec<(String, bool)>>,
    ) {
        let calls: Vec<String> = (0..dice.roll(4)).map(|n| format!("c{id}.{n}")).collect();
        let text = match dice.roll(3) {
            0 => {
                format!("Answer {id}.\n\nIt has a second paragraph, long enough to wrap at eighty.")
            }
            _ => String::new(),
        };
        let thought = (!dice.one_in(3)).then(|| 500 + 250 * dice.roll(20) as u64);
        let names: Vec<&str> = calls.iter().map(String::as_str).collect();
        self.reply(thought, &text, &names);
        for call in &calls {
            if dice.one_in(8) {
                self.call_ends(call, 2);
                continue;
            }
            self.call_starts(call);
            self.random_inside(dice, call, agents.as_mut());
            self.call_ends(call, i32::from(dice.one_in(6)));
        }
        if dice.one_in(6) {
            self.said(&format!("By the way, {id}"), true);
        }
        if dice.one_in(8) {
            self.add(CommittedPayload::Notice {
                kind: NoticeKind::Compaction,
                message: format!("Compacted at {id}."),
                models: Vec::new(),
            });
        }
        let Some(agents) = agents else {
            return;
        };
        if dice.one_in(3)
            && let Some(at) = agents.iter().position(|(_, ended)| *ended)
        {
            let (agent, _) = agents.remove(at);
            self.agent_answers(&agent, &format!("What {agent} found by {id}."));
        } else if dice.one_in(3)
            && let Some((agent, ended)) = agents.iter_mut().find(|(_, ended)| !ended)
        {
            *ended = true;
            let state = match dice.roll(4) {
                0 => AgentState::Failed,
                1 => AgentState::Interrupted,
                _ => AgentState::Finished,
            };
            self.agent_ends(agent, state);
        }
    }

    /// What a command runs through Servo before it ends.
    fn random_inside(
        &mut self,
        dice: &mut Dice,
        call: &str,
        agents: Option<&mut Vec<(String, bool)>>,
    ) {
        match (dice.roll(6), agents) {
            (0, _) => {
                self.nested(call, "job", &["start", "sleep 5"]);
            }
            (1, Some(agents)) => {
                let agent = format!("agent of {call}");
                self.nested_starts(call, "agent", &["start", "review"])
                    .agent(&agent, &format!("reviewer {call}"))
                    .nested_ends(call, "agent", 0);
                agents.push((agent, false));
            }
            (2, _) => {
                self.nested(call, "job", &["ls"]);
            }
            _ => {}
        }
    }

    /// Where a page may begin: the numbers of `count` events after the first, highest
    /// first.
    pub(crate) fn cuts(&self, dice: &mut Dice, count: usize) -> Vec<usize> {
        let mut cuts: Vec<usize> = (0..count)
            .map(|_| 2 + dice.roll(self.events.len() - 1))
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        cuts.reverse();
        cuts
    }
}
