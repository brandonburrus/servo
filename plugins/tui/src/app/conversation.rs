use super::agent_steps::{Heading, SeenAgent, Step};
use super::permission::spell::spell;
use super::*;
use servo_agent_plugin_sdk::protocol::RunningWorkflow;
use servo_agent_plugin_sdk::view::PullNote;
use servo_agent_plugin_sdk::{
    Change, HookPoint, Machine, Message, PERMISSIONS_ID, PermissionMode, ReportedAgent, SessionId,
    StoppedBy, Transcript, agent_answers, asked_line, ended_caption, held_line, hook_caption,
    is_opening_text, memory_touches, noted_agents, noted_sessions, outside_words, sending_session,
    skill_turns, split_mentions, wake_caption, woken_by,
};
use servo_agent_plugin_sdk::{GrantRequest, ReasoningBlock, TextBlock};

/// The headless conversation view-model of a session.
///
/// It owns the canonical [`Transcript`] every event is folded through: the
/// session's facts and the words of each committed message are read back from
/// it. Beside it are the view blocks, which also hold what the reducer does not
/// record (a running call's output, a streaming reply, notes). No input
/// handling, keymap, scroll, or terminal buffer lives here; [`App`] wraps this
/// and adds input and viewport state.
pub(crate) struct Conversation {
    pub(crate) canonical: Transcript,
    /// The folder the session is kept in, which has the images that were sent.
    pub(crate) folder: Option<PathBuf>,
    /// The machine that the session works on, when it is not this one. No path that it names
    /// is read here then.
    pub(crate) machine: Option<Arc<Machine>>,
    /// That nothing reaches it right now, and what is done about that.
    pub(crate) cut_off: Option<crate::cut_off::CutOff>,
    pub(crate) blocks: Blocks,
    pub(crate) model: String,
    /// The model the owner chose, when the log says.
    main_model: Option<String>,
    /// What people call the models.
    pub(crate) names: servo_agent_plugin_sdk::ModelNames,
    /// The backup the session went on with, until it is on another model again.
    backup: Option<String>,
    pub(crate) effort: Option<String>,
    pub(crate) usage: Option<Usage>,
    pub(crate) status: Status,
    /// What waits for the session to read it.
    pub(crate) queue: Queue,
    /// The thoughts and the folded work that the person opened.
    pub(crate) open: Arc<Opened>,
    /// The newest item the last draw showed, which is where the cursor starts.
    pub(crate) newest: Option<Spot>,
    /// The item the cursor is on, while it is in the transcript.
    pub(crate) cursor: Option<Spot>,
    pub(crate) transcript: TranscriptVerbosity,
    pub(crate) frozen: Option<crate::view::Snapshot>,
    pub(crate) frozen_high: usize,
    pub(crate) unseen: usize,
    pub(crate) approval: Option<Approval>,
    /// The grant requests waiting for an answer, oldest first. The first is the
    /// one on screen.
    pub(crate) grants: VecDeque<grant::Grant>,
    /// The permission questions waiting for an answer, oldest first. The first is
    /// the one on screen.
    pub(crate) permissions: VecDeque<permission::Ask>,
    /// What agents ask, oldest first, until the person has time for it.
    pub(crate) agent_asks: VecDeque<AgentAsk>,
    /// The agent's call whose question was answered last. What it asks next is another step
    /// of the same thing, so that comes at once.
    pub(crate) following: Option<CallId>,
    /// The person took up what agents ask, so each comes forward as the one before it
    /// is answered, whatever is in the prompt field.
    pub(crate) taking_agents: bool,
    /// What each question not settled yet was about, for the line its answer leaves.
    /// The box is gone before the session says what the answer was.
    pub(crate) asked: HashMap<PermissionId, permission::Asked>,
    /// The permission mode in force.
    pub(crate) mode: PermissionMode,
    /// Whether another session that wrote brought it, until the user writes.
    pub(crate) is_mode_held: bool,
    /// What the sessions that wrote are called, by ID.
    senders: BTreeMap<String, Option<String>>,
    /// The mode the project asks for, when it is not the one in force.
    pub(crate) project_mode: Option<PermissionMode>,
    pub(crate) reviews: super::reviewing::Reviews,
    pub(crate) question: Option<Question>,
    pub(crate) questions: VecDeque<WaitingQuestion>,
    /// The questions that wait while the model goes on, but for one that is open.
    pub(crate) later: VecDeque<Box<Question>>,
    pub(crate) replaying: bool,
    /// The `seq` of the first event loaded, when the log has older ones.
    pub(crate) older: Option<u64>,
    /// Which block is of which event.
    pub(super) said: super::aim::Said,
    /// Events that go on with something an older page has the start of, oldest first.
    pub(super) unplaced: Vec<Event>,
    pub(crate) startup_warnings: std::ops::Range<usize>,
    pub(crate) turn: Option<TurnId>,
    pub(crate) turn_start: usize,
    pub(crate) last: Option<TurnReason>,
    /// Whether the session has a log.
    pub(super) has_log: bool,
    /// How the last turn in the log ended, unless one began after it.
    pub(super) log_end: Option<TurnReason>,
    /// How the event just folded ended a turn or a command of the person's, for the app
    /// to hand to the lines that wait on it. An event replayed from the log says none.
    pub(crate) ended: Option<(Work, Ending)>,
    pub(crate) dirty: usize,
    /// Blocks before `dirty` whose own rows changed since the last draw.
    pub(crate) touched: Vec<usize>,
    pub(crate) reply: Option<usize>,
    pub(crate) composing: Vec<ComposingCall>,
    pub(crate) turn_since: Option<Instant>,
    /// When the turn began, in the time of the log.
    pub(super) turn_began: Option<i64>,
    /// The turn whose own last event was read last.
    pub(super) said_over: Option<TurnId>,
    /// How often it did what the title row's figures may change with.
    pub(crate) beats: crate::figures::Beats,
    /// The messages of the turn that runs, or of the next one.
    pub(super) heard: Vec<MsgId>,
    /// What a router chose for the turn that runs.
    pub(super) routed: Option<TurnRouted>,
    /// What each message cost, as last told.
    pub(super) costs: BTreeMap<MsgId, u64>,
    pub(crate) thinking: Option<Instant>,
    pub(crate) turn_ms: Option<u64>,
    pub(crate) background_jobs: usize,
    pub(crate) live_agents: usize,
    /// The workflow that is running.
    pub(crate) workflow: Option<RunningWorkflow>,
    /// The agents this session started, by id.
    pub(crate) agents: HashMap<String, SeenAgent>,
    /// Hosted commands that are still running, and what a rollup counts of each.
    pub(crate) nested: HashMap<InvocationId, Option<(CallId, Nested)>>,
    /// The commands at work that the transcript shows without what a terminal would act on,
    /// as they are.
    hiding: HashMap<CallId, String>,
    pub(crate) person: Option<CallId>,
    /// The notes that say a compaction is running, until each says how it went.
    pub(crate) compacting: Compacting,
    pub(super) own: Own,
    /// The agents of this session at work, by number, with the definition each was started
    /// from.
    pub(crate) working: BTreeMap<String, String>,
    /// The failed request this turn has said, so the session's record of the turn
    /// failing for that reason is not drawn as a second problem.
    pub(crate) model_failure: Option<String>,
    /// Why a compaction a command asked for failed, once that is on the screen. The log
    /// gets a warning that says the same.
    pub(crate) compaction_failure: Option<String>,
}

/// A hosted command that a rollup names apart from the command that ran it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Nested {
    JobStart,
    McpCall,
    AgentStart,
    WebPage,
}

impl Nested {
    /// Which of them `name` run with `argv` is, or neither.
    fn of(name: &str, argv: &[String]) -> Option<Self> {
        let first = argv.first()?;
        let help = matches!(&argv[1..], [flag] if flag == "--help" || flag == "-h");
        if name == "job" && first == "start" && !help {
            return Some(Self::JobStart);
        }
        if name == "agent" && !help {
            return (first == "start").then_some(Self::AgentStart);
        }
        if name == "fetch" {
            return (first != "--help" && first != "-h").then_some(Self::WebPage);
        }
        // Listing a server's tools, searching them, and reading one's help call
        // nothing on the server.
        (name.starts_with("mcp-") && !first.starts_with('-') && !help).then_some(Self::McpCall)
    }
}

/// Who runs a compaction. Both can at once, and only the one that said it was
/// running says how that went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Compactor {
    /// The session, on its own: its word comes with the session's events.
    Session,
    /// The slash command being run, which speaks to the surface.
    Command,
}

/// The block each compaction that is running said so in.
#[derive(Debug, Default)]
pub(crate) struct Compacting {
    session: Option<usize>,
    command: Option<usize>,
}

impl Compacting {
    fn of(&mut self, by: Compactor) -> &mut Option<usize> {
        match by {
            Compactor::Session => &mut self.session,
            Compactor::Command => &mut self.command,
        }
    }
}

/// What the running command put in the transcript, by where each block stands. The session
/// goes on beside it, so its blocks are not simply the last ones.
#[derive(Debug, Default)]
pub(super) struct Own {
    /// The line that ran it, until it says something, which the line is shown with.
    pub(super) held: Option<String>,
    /// Where that line is shown.
    pub(super) line: Option<usize>,
    /// Oldest first.
    pub(super) said: Vec<usize>,
}

/// Whether `line` is a command that has all of `message` after its name, so that showing the
/// line shows the message.
pub(crate) fn is_command_with(line: &str, message: &str) -> bool {
    let after = line
        .strip_prefix('/')
        .and_then(|line| line.split_once(char::is_whitespace));
    !message.trim().is_empty() && after.is_some_and(|(_, words)| words.trim() == message.trim())
}

impl Conversation {
    pub(crate) fn new(model: String) -> Self {
        Self {
            canonical: Transcript::default(),
            folder: None,
            machine: None,
            cut_off: None,
            blocks: Blocks::default(),
            model,
            main_model: None,
            names: Default::default(),
            backup: None,
            effort: None,
            usage: None,
            status: Status::Idle,
            queue: Queue::default(),
            open: Arc::default(),
            newest: None,
            cursor: None,
            transcript: TranscriptVerbosity::default(),
            frozen: None,
            frozen_high: 0,
            unseen: 0,
            approval: None,
            grants: VecDeque::new(),
            permissions: VecDeque::new(),
            agent_asks: VecDeque::new(),
            following: None,
            taking_agents: false,
            later: VecDeque::new(),
            asked: HashMap::new(),
            mode: PermissionMode::default(),
            is_mode_held: false,
            senders: BTreeMap::new(),
            project_mode: None,
            reviews: super::reviewing::Reviews::default(),
            question: None,
            questions: VecDeque::new(),
            replaying: false,
            older: None,
            said: super::aim::Said::default(),
            unplaced: Vec::new(),
            startup_warnings: 0..0,
            turn: None,
            turn_start: 0,
            last: None,
            has_log: false,
            log_end: None,
            ended: None,
            dirty: 0,
            touched: Vec::new(),
            reply: None,
            composing: Vec::new(),
            turn_since: None,
            turn_began: None,
            said_over: None,
            beats: Default::default(),
            heard: Vec::new(),
            routed: None,
            costs: BTreeMap::new(),
            thinking: None,
            turn_ms: None,
            background_jobs: 0,
            live_agents: 0,
            workflow: None,
            agents: HashMap::new(),
            nested: HashMap::new(),
            hiding: HashMap::new(),
            person: None,
            compacting: Compacting::default(),
            own: Own::default(),
            working: BTreeMap::new(),
            model_failure: None,
            compaction_failure: None,
        }
    }

    /// Whether the session has a log, which the first committed turn creates.
    pub(crate) fn committed(&self) -> bool {
        self.has_log
    }

    /// How the last turn in the log ended, or none while one runs.
    pub(crate) fn logged_end(&self) -> Option<TurnReason> {
        self.log_end
    }

    /// When what an event says at `at` began. One read back from a log began when it was
    /// written, and any other just now.
    fn began(&self, at: Option<i64>) -> Option<Instant> {
        let now = Instant::now();
        match self.replaying {
            true => crate::joining::ago(at?).and_then(|ago| now.checked_sub(ago)),
            false => Some(now),
        }
    }

    /// The message the reducer just appended, which is what a surface draws.
    fn appended(&self, change: Change) -> Option<&Message> {
        let entry = self.canonical.entries().get(change.first_changed?)?;
        Some(&entry.message)
    }

    /// Move the clock on the thought being streamed, if one is.
    ///
    /// The row that carries it is patched by the view, the same way the running
    /// turn's mark is: the clock moves on every tick, but nothing in the block's
    /// body does, and rebuilding a long thought to change four characters on its
    /// heading is work the transcript cannot afford.
    pub(crate) fn tick_thought(&mut self, thought: Duration) {
        let Some(at) = self.reply else {
            return;
        };
        let Some(Block::Reply { thought: clock, .. }) = self.blocks.get_mut(at) else {
            return;
        };
        *clock = Some(thought);
    }

    /// Close the thought's window, keeping the time it measured.
    ///
    /// The window runs from the first thing the model thought to the first thing it
    /// sent that was not a thought, so it is closed by the reply body, by a call the
    /// model started writing, and by the end of the reply — whichever happens first.
    /// Settling writes the exact number rather than leaving the last tick, and the
    /// tick after it has nothing to count.
    ///
    /// The block is told the window closed in the same breath. A draw cannot read the
    /// state off the number: a reply that thought for two seconds and one that is two
    /// seconds into thinking hold the same clock, and the row would say `Thinking…`
    /// over the first of them forever.
    pub(crate) fn settle_thought(&mut self) {
        let Some(since) = self.thinking.take() else {
            return;
        };
        let Some(at) = self.reply else {
            return;
        };
        if let Some(Block::Reply {
            thought, thinking, ..
        }) = self.blocks.get_mut(at)
        {
            *thought = Some(since.elapsed());
            *thinking = false;
        }
        self.mark(at);
    }

    /// Count the calls that are running, and turn the marks of those that have one.
    ///
    /// A call being written turns too: it is the model at work, and the row that
    /// says so is on the screen for as long as the model takes to write the call,
    /// which is the longest silence in a turn. A settled call has neither a clock
    /// nor a mark to turn, and is left to the cache.
    pub(crate) fn tick_calls(&mut self, now: Instant) {
        let mut turned = Vec::new();
        for (at, block) in self.blocks.numbered_mut() {
            let Block::Tool(tool) = block else {
                continue;
            };
            if !matches!(tool.state, ToolState::Running | ToolState::Composing) {
                continue;
            }
            let mut moved = false;
            if let Some(since) = tool.started {
                let run = millis(now.duration_since(since));
                if tool.duration_ms != Some(run) {
                    tool.duration_ms = Some(run);
                    moved = true;
                }
            }
            if moved {
                turned.push(at);
            }
        }
        for at in turned {
            self.touch(at);
        }
    }

    /// Count the turn, in whole milliseconds, and say whether the number moved.
    ///
    /// The row that shows it is drawn fresh on every frame, so counting it is all
    /// this does: nothing in the transcript depends on this clock, and a redraw
    /// that only moved its number rebuilds no block.
    pub(crate) fn clock(&mut self) -> bool {
        let next = self
            .turn_since
            .map(|since| millis(Instant::now().duration_since(since)));
        let changed = next != self.turn_ms;
        self.turn_ms = next;
        changed
    }

    /// Say what the surface is doing.
    ///
    /// Every status change comes through here, so what the readout says and what
    /// the turn is doing cannot drift apart.
    ///
    /// What still arrives of a turn that is being stopped does not say otherwise: only its
    /// end, or the start of another, does.
    pub(crate) fn set_status(&mut self, status: Status) {
        if !matches!(self.status, Status::Stopping) || !status.busy() {
            self.status = status;
        }
    }

    /// Whether a command the person ran with `!` is running, which is busy without
    /// a turn behind it.
    pub(crate) fn person_running(&self) -> bool {
        self.person.is_some()
    }

    /// What the surface is doing once a command is over.
    ///
    /// A command the model asked for leaves the turn waiting on the model. One the
    /// person ran has no turn behind it: the surface is idle again, unless a line
    /// typed while it ran is waiting to become the turn that starts next.
    pub(crate) fn after_command(&mut self, person: bool) {
        if person {
            self.person = None;
        }
        match (person, self.queue.owes()) {
            (false, _) => self.set_status(Status::Working),
            (true, false) => self.status = Status::Idle,
            (true, true) => self.status = Status::Working,
        }
    }

    /// Say that the transcript changed from `from` on.
    ///
    /// For blocks that come, go or move: every unit from there on is rebuilt. One
    /// that changed in place is [`Conversation::touch`]'s.
    pub(crate) fn mark(&mut self, from: usize) {
        self.dirty = self.dirty.min(from);
    }

    /// Say that the block at `at` changed where it stands, and no other did.
    pub(crate) fn touch(&mut self, at: usize) {
        if at < self.dirty && !self.touched.contains(&at) {
            self.touched.push(at);
        }
    }

    /// Keep `block` at the end of the transcript.
    pub(crate) fn push_block(&mut self, block: Block) {
        let at = self.blocks.end();
        let from = if self.transcript == TranscriptVerbosity::Condensed
            && self.blocks.last().is_some_and(groupable)
        {
            let blocks = self.blocks.all();
            let last = blocks.last_number().unwrap_or(at);
            group_start_at(blocks, self.transcript, last)
        } else {
            at
        };
        self.mark(from.min(at));
        self.blocks.push(block);
    }

    /// The warnings a resumed session brings with it, and the settled state the
    /// replay of its log leaves behind.
    ///
    /// The view is rebuilt from the committed events rather than from the
    /// transcript: a message pair says what was said, but only the events say how
    /// each command ended and where its output went.
    pub(crate) fn replay(
        &mut self,
        items: impl IntoIterator<Item = StreamItem>,
        warnings: &[Warning],
    ) {
        let replaying = self.replaying;
        self.replaying = true;
        for item in items {
            self.apply(item);
        }
        self.replaying = replaying;
        let first = self.blocks.end();
        for warning in warnings {
            self.emit_warning(warning.clone());
        }
        self.startup_warnings = first..self.blocks.end();
        // A log that ends with nothing in flight is a session at rest, whatever
        // the last event left the status saying.
        if !self.status.busy() || matches!(self.status, Status::Working) {
            self.status = Status::Idle;
        }
        self.mark(0);
    }

    /// Take the warnings the session opened with off the screen, because the person
    /// has started working and what was said before they did is no longer news.
    ///
    /// Only the blocks the replay put there go, and only while they are still
    /// warnings: the range is a note of where they were, not a claim about what is
    /// there now.
    pub(crate) fn clear_startup_warnings(&mut self) {
        let range = std::mem::take(&mut self.startup_warnings);
        for at in range {
            if matches!(self.blocks.get(at), Some(Block::Warning { .. })) {
                self.remove_block(at);
            }
        }
    }

    /// Say here what `from`, which this goes up in place of, still says it opened with, but
    /// for what is said here already.
    pub(crate) fn take_startup_warnings(&mut self, from: &mut Self) {
        let range = std::mem::take(&mut from.startup_warnings);
        if range.is_empty() {
            return;
        }
        let first = self.blocks.end();
        for at in range {
            let Some(Block::Warning { message, .. }) = from.blocks.get(at) else {
                continue;
            };
            let said = |here: &Block| matches!(here, Block::Warning { message: said, .. } if said == message);
            if !self.blocks.iter().any(said)
                && let Some(warning) = from.blocks.remove(at)
            {
                self.blocks.push(warning);
            }
        }
        self.startup_warnings = first..self.blocks.end();
    }

    /// Fold one stream item in.
    pub(crate) fn apply(&mut self, item: StreamItem) -> bool {
        match item {
            StreamItem::Lagged { dropped } => {
                // The transcript a reader is looking at is missing events, and
                // nothing else on the surface says so: the surface carried on, but
                // not with everything it was given.
                self.queue.missed_some();
                self.push_block(Block::Warning {
                    message: format!(
                        "{dropped} events were dropped: this surface could not keep up"
                    ),
                    hint: "restart the session to rebuild the transcript, and reduce large outputs before continuing".into(),
                });
                true
            }
            StreamItem::Event { event, .. } => self.event(*event),
            _ => false,
        }
    }

    /// Keep the command of a call whole when the transcript is going to drop a part of it, for
    /// a question that is answered on what it shows.
    fn keep_hidden(&mut self, payload: &EventPayload) {
        match payload {
            EventPayload::ToolStarted {
                call_id, command, ..
            } if matches!(display_safe(command), std::borrow::Cow::Owned(_)) => {
                self.hiding.insert(call_id.clone(), command.clone());
            }
            EventPayload::ToolFinished { call_id, .. } => {
                self.hiding.remove(call_id);
            }
            _ => {}
        }
    }

    /// Replace `text` with the characters a surface may safely draw.
    pub(crate) fn safe(text: &mut String) {
        if let std::borrow::Cow::Owned(clean) = display_safe(text) {
            *text = clean;
        }
    }

    pub(crate) fn safe_option(text: &mut Option<String>) {
        if let Some(text) = text {
            Self::safe(text);
        }
    }

    pub(crate) fn safe_content(part: &mut ContentPart) {
        match part {
            ContentPart::Text { text } => Self::safe(text),
            ContentPart::Image {
                media_type, name, ..
            } => {
                Self::safe(media_type);
                if let Some(name) = name {
                    Self::safe(name);
                }
            }
            ContentPart::Document {
                media_type, name, ..
            } => {
                Self::safe(media_type);
                Self::safe(name);
            }
            _ => {}
        }
    }

    /// Every text in the data that a plugin recorded.
    fn safe_data(data: &mut serde_json::Value) {
        match data {
            serde_json::Value::String(text) => Self::safe(text),
            serde_json::Value::Array(all) => all.iter_mut().for_each(Self::safe_data),
            serde_json::Value::Object(all) => all.values_mut().for_each(Self::safe_data),
            _ => {}
        }
    }

    /// A question is answered on this, so nothing is dropped from it.
    pub(crate) fn safe_escalation(detail: &mut Escalation) {
        for denial in &mut detail.denials {
            spell(&mut denial.operation);
            spell(&mut denial.target);
        }
        if let Some(grant) = &mut detail.grant {
            grant.write.iter_mut().for_each(spell);
            if let Some(NetworkGrant::Hosts(hosts)) = &mut grant.network {
                hosts.iter_mut().for_each(spell);
            }
        }
    }

    /// Remove terminal-acting characters from every string a surface will draw,
    /// while leaving raw tool output to the painter that renders its colours.
    ///
    /// The payload is one that [`as_tool_event`] gave: what the person ran is a tool's here.
    pub(crate) fn sanitize(payload: &mut EventPayload) {
        match payload {
            EventPayload::SessionCreated {
                cwd,
                model,
                provider,
                api,
                executor,
                servo_version,
                ..
            } => {
                for text in [cwd, model, provider, api, executor, servo_version] {
                    Self::safe(text);
                }
            }
            EventPayload::SessionResumed {
                model,
                provider,
                servo_version,
                ..
            } => {
                Self::safe(servo_version);
                Self::safe_option(model);
                Self::safe_option(provider);
            }
            EventPayload::SessionReloaded { api, executor, .. } => {
                Self::safe_option(api);
                Self::safe_option(executor);
            }
            EventPayload::ModelChanged {
                provider,
                model,
                api,
                from,
                ..
            } => {
                Self::safe(provider);
                Self::safe(model);
                Self::safe(api);
                if let Some(from) = from {
                    Self::safe(&mut from.provider);
                    Self::safe(&mut from.model);
                }
            }
            EventPayload::ModelBackupSkipped {
                provider,
                model,
                reason,
            } => {
                Self::safe(provider);
                Self::safe(model);
                Self::safe(reason);
            }
            EventPayload::SessionRenamed { title, .. } => Self::safe(title),
            EventPayload::SessionHeld { title, .. } => Self::safe_option(title),
            EventPayload::SessionAsked {
                title, question, ..
            } => {
                Self::safe_option(title);
                Self::safe(question);
            }
            EventPayload::UserMessage { content, typed, .. } => {
                Self::safe_option(typed);
                for part in content {
                    Self::safe_content(part);
                }
            }
            EventPayload::OutsideMessage { content, from, .. } => {
                Self::safe(from);
                for part in content {
                    Self::safe_content(part);
                }
            }
            EventPayload::Transient(TransientPayload::ModelDelta {
                reasoning,
                text,
                tool_call_delta,
                ..
            }) => {
                Self::safe_option(reasoning);
                Self::safe_option(text);
                if let Some(delta) = tool_call_delta {
                    Self::safe_option(&mut delta.name);
                    Self::safe_option(&mut delta.arguments);
                }
            }
            EventPayload::ModelResponse { blocks, .. } => {
                for block in blocks {
                    match block {
                        AssistantBlock::Text(TextBlock { text, .. })
                        | AssistantBlock::Reasoning(ReasoningBlock { text, .. }) => {
                            Self::safe(text)
                        }
                        AssistantBlock::ToolCall(call) => {
                            Self::safe(&mut call.name);
                            Self::safe(&mut call.arguments_raw);
                        }
                        _ => {}
                    }
                }
            }
            EventPayload::ModelError { message, .. } => Self::safe(message),
            EventPayload::ModelRetry { message, .. } => Self::safe_option(message),
            EventPayload::ToolStarted {
                description,
                command,
                shell,
                ..
            } => {
                Self::safe(description);
                Self::safe(command);
                Self::safe_option(shell);
            }
            EventPayload::ToolFinished {
                cwd,
                outcome:
                    servo_agent_plugin_sdk::protocol::ExecOutcome {
                        output_inline,
                        output_path,
                        ..
                    },
                ..
            } => {
                Self::safe_option(cwd);
                Self::safe(output_inline);
                Self::safe_option(output_path);
            }
            EventPayload::PicturesShown { pictures, .. } => {
                for picture in pictures {
                    Self::safe(&mut picture.name);
                    Self::safe_option(&mut picture.caption);
                }
            }
            EventPayload::ToolVetoed {
                plugin,
                reason,
                content,
                ..
            } => {
                Self::safe(plugin);
                Self::safe(reason);
                Self::safe_option(content);
            }
            EventPayload::DeveloperMessage { content, .. } => Self::safe(content),
            EventPayload::PluginEvent { data, .. } => Self::safe_data(data),
            EventPayload::CommandReaped {
                reason, session_id, ..
            } => {
                Self::safe_option(reason);
                if let Some(id) = session_id {
                    *id = display_safe(id.as_str()).into_owned().into();
                }
            }
            EventPayload::PluginError {
                plugin, message, ..
            } => {
                Self::safe(plugin);
                Self::safe(message);
            }
            EventPayload::TurnFinished {
                stopped_by: Some(stopped),
                ..
            } => {
                Self::safe(&mut stopped.plugin);
                Self::safe(&mut stopped.reason);
            }
            EventPayload::Warning {
                code,
                message,
                hint,
            } => {
                Self::safe(code);
                Self::safe(message);
                Self::safe_option(hint);
            }
            EventPayload::Notice { message, .. } => Self::safe(message),
            EventPayload::AgentQueued { label, .. } => Self::safe(label),
            EventPayload::AgentDirected { label, text, .. } => {
                Self::safe(label);
                Self::safe(text);
            }
            EventPayload::AgentReport { content, .. } => Self::safe(content),
            EventPayload::HookContext { name, content, .. } => {
                Self::safe(name);
                Self::safe(content);
            }
            EventPayload::ApprovalRequested { detail, .. } => {
                Self::safe_escalation(detail);
            }
            EventPayload::GrantRequested { request, agent, .. } => {
                match request {
                    GrantRequest::Listen { command, .. } => Self::safe(command),
                    GrantRequest::Site { site, address, .. } => {
                        Self::safe(site);
                        Self::safe(address);
                    }
                    GrantRequest::Script { site, script, .. } => {
                        Self::safe(site);
                        Self::safe(script);
                    }
                    GrantRequest::Download {
                        site,
                        address,
                        name,
                        ..
                    } => {
                        Self::safe(site);
                        Self::safe(address);
                        Self::safe(name);
                    }
                    GrantRequest::PageSite { page, site, .. } => {
                        Self::safe(page);
                        Self::safe(site);
                    }
                    GrantRequest::Upload { site, files, .. } => {
                        Self::safe(site);
                        files.iter_mut().for_each(Self::safe);
                    }
                    _ => {}
                }
                if let Some(agent) = agent {
                    Self::safe(&mut agent.id);
                    Self::safe(&mut agent.label);
                    if let Some(dir) = &mut agent.dir {
                        Self::safe(dir);
                    }
                }
            }
            EventPayload::PermissionRequested {
                line,
                items,
                unreadable,
                agent,
                shell,
                view,
                ..
            } => {
                if let Some(shell) = shell {
                    permission::spell::spell(&mut shell.name);
                    permission::spell::spell(&mut shell.dir);
                    shell.changed.iter_mut().for_each(permission::spell::spell);
                }
                if let Some(view) = view {
                    permission::spell::spell(&mut view.title);
                    permission::spell::spell(&mut view.server);
                }
                permission::spell::spell_question(line, items, unreadable);
                if let Some(agent) = agent {
                    permission::spell::spell(&mut agent.id);
                    permission::spell::spell(&mut agent.label);
                    agent.dir.iter_mut().for_each(permission::spell::spell);
                }
            }
            EventPayload::PermissionResolved { reason, .. } => Self::safe_option(reason),
            EventPayload::PermissionReviewed { line, reason, .. } => {
                Self::safe(line);
                Self::safe_option(reason);
            }
            EventPayload::PermissionRemembered { pattern, .. } => permission::spell::spell(pattern),
            EventPayload::PermissionForgotten { pattern, .. } => {
                pattern.iter_mut().for_each(permission::spell::spell);
            }
            EventPayload::QuestionRequested {
                question,
                title,
                choices,
                look,
                agent,
                steps,
                // The page spells out what a terminal would act on, and does not take it out.
                ..
            } => {
                for text in [
                    &mut look.warning,
                    &mut look.submit,
                    &mut look.decline,
                    &mut look.workflow,
                ] {
                    Self::safe_option(text);
                }
                for step in steps {
                    step.texts_mut().for_each(Self::safe);
                }
                for texts in [
                    &mut look.about,
                    &mut look.details,
                    &mut look.groups,
                    &mut look.previews,
                ] {
                    texts.iter_mut().for_each(Self::safe);
                }
                Self::safe(question);
                Self::safe_option(title);
                choices.iter_mut().for_each(Self::safe);
                if let Some(agent) = agent {
                    permission::spell::spell(&mut agent.id);
                    permission::spell::spell(&mut agent.label);
                }
            }
            EventPayload::ContextEdit { edit, .. } => {
                if let Some(text) = edit.text.as_mut() {
                    Self::safe(text);
                }
            }
            // Tool output stays raw here: the painter parses its colour sequences
            // and strips direction overrides as it draws.
            _ => {}
        }
    }

    /// Add what `event` says to the blocks, and say whether that changed what is drawn.
    pub(super) fn folds(&mut self, event: Event) -> bool {
        if self.older.is_some() && self.began_before(&event.payload) {
            self.unplaced.push(event);
            return false;
        }
        self.keep_hidden(&event.payload);
        let at = event
            .stamp
            .as_ref()
            .and_then(|stamp| crate::commands::millis_of(&stamp.ts));
        let (mut payload, person) = as_tool_event(event.payload);
        Self::sanitize(&mut payload);
        let change = self.canonical.apply(&payload);
        // What the person runs with `!` is not reviewed, and no call waits behind it.
        if !person {
            self.reviews.saw(&payload, self.replaying);
        }
        let backup_note = payload.backup_note(self.main_model.as_deref(), &self.names);
        match payload {
            // A resume restates the model it is running with, and only when this
            // run's differs from the one the log recorded — that is what `-m` on a
            // resume does. Absent, the one already shown is right.
            EventPayload::SessionResumed {
                model: Some(model),
                provider,
                ..
            } => {
                // The form the status row and `/model` both use: what config and
                // `-m` call a model, so the two readouts never disagree.
                self.model = provider
                    .map_or_else(|| model.clone(), |provider| format!("{provider}/{model}"));
                self.main_model = Some(self.model.clone());
                self.backup = None;
                true
            }
            EventPayload::SessionResumed { model: None, .. } => false,
            EventPayload::ModelChanged {
                provider,
                model,
                reason,
                from,
                ..
            } => {
                self.model = format!("{provider}/{model}");
                if reason.is_owner() {
                    self.main_model = Some(self.model.clone());
                    self.backup = None;
                } else {
                    let left = from.map(|from| format!("{}/{}", from.provider, from.model));
                    self.main_model = self.main_model.take().or(left);
                    let main = self.main_model.as_ref() == Some(&self.model);
                    self.backup = (!main).then(|| self.model.clone());
                    // The request that failed is over, and this model is asked next.
                    if self.status.busy() {
                        self.set_status(Status::Working);
                    }
                }
                // While a backup answers, a line under the prompt says so.
                if let Some(note) = backup_note.filter(|_| self.backup.is_none()) {
                    self.feedback(note);
                }
                true
            }
            EventPayload::ModelBackupSkipped { .. } => {
                if let Some(note) = backup_note {
                    self.feedback(note);
                }
                true
            }
            EventPayload::SessionCreated {
                provider, model, ..
            } => {
                self.model = format!("{provider}/{model}");
                self.main_model = Some(self.model.clone());
                self.has_log = true;
                false
            }
            EventPayload::ReasoningChanged { reasoning_effort } => {
                self.effort = reasoning_effort.map(|effort| effort.to_string());
                true
            }
            EventPayload::SessionReloaded {
                reasoning_effort_cleared: true,
                ..
            } => {
                self.effort = None;
                true
            }
            EventPayload::DeveloperMessage {
                content,
                quiet: true,
                ..
            } => self.names_noted(&content),
            EventPayload::DeveloperMessage {
                content,
                trigger,
                steered,
                ..
            } => self.developer_message(content, trigger, steered),
            EventPayload::AgentQueued { id, label, spec } => {
                let program = spec.program;
                let name = program.as_ref().map(|it| it.name.as_str().to_owned());
                if let Some(name) = name.or(spec.definition.map(|it| it.name)) {
                    self.working.insert(id.clone(), name);
                }
                self.agent(id, Step::Queued { label, program, at });
                false
            }
            // One whose end is reported already has no answer to come.
            EventPayload::AgentEnded {
                id,
                state,
                reported: false,
                ..
            } => {
                self.working.remove(&id);
                self.agent(id, Step::Ended { state, at });
                false
            }
            // The line of the run says what happened, and the model says what came of it.
            EventPayload::AgentReport { agents, .. }
                if agents.iter().all(|agent| agent.workflow.is_some()) =>
            {
                false
            }
            EventPayload::AgentReport {
                content, agents, ..
            } => self.agent_report(&content, &agents),
            EventPayload::PluginEvent { plugin, kind, data } => {
                if let Some(pull) = PullNote::read(&plugin, &kind, &data) {
                    self.feedback(pull.text());
                    return true;
                }
                match WorkflowNews::read(&plugin, &kind, &data) {
                    Some(WorkflowNews::Asked { workflow, line, .. }) if line.starts_with('/') => {
                        self.asked_for_workflow(&workflow, line)
                    }
                    Some(news) => {
                        // It comes whenever it happens, so a reply that is still being
                        // written goes on where it began.
                        self.workflow_news(news);
                        true
                    }
                    None => false,
                }
            }
            EventPayload::HookContext { quiet: true, .. } => false,
            EventPayload::HookContext { handler, .. } if is_opening_text(&handler) => false,
            EventPayload::HookContext {
                event,
                name,
                content,
                ..
            } => self.hook_context(event, &name, &content),
            EventPayload::UserMessage {
                msg_id,
                typed,
                drafted,
                steered,
                queue_id,
                ..
            } => {
                self.heard.push(msg_id);
                let listed = queue_id.is_some();
                self.queue.heard(queue_id, steered);
                // The whole message of a handoff was theirs to read and send.
                let typed = typed.filter(|_| !drafted);
                self.user_message(change, typed.as_deref(), steered, listed)
            }
            EventPayload::OutsideMessage {
                msg_id,
                content,
                from,
                steered,
                queue_id,
                ..
            } => {
                self.heard.push(msg_id);
                self.queue.heard(queue_id, steered);
                self.outside_message(&from, outside_words(&content))
            }
            EventPayload::TurnStarted { turn_id } => {
                if !self.replaying {
                    crate::markdown::warm_soon();
                }
                // The turn-start hooks are over, so a compaction that never said how
                // it went was dropped with the turn that was cancelled.
                self.compaction_cancelled(Compactor::Session);
                self.turn_started(turn_id, at)
            }
            EventPayload::ModelRetry {
                attempt,
                max_attempts,
                retry_in_ms,
                message,
                ..
            } => {
                // Each attempt starts from nothing, the way the core resets its
                // own partial reply: what the attempt before this one streamed is
                // not part of the answer, so it goes with the block that held it.
                self.restart_reply();
                let wait = Duration::from_millis(retry_in_ms);
                // One read back from a log may have been over for long.
                let at = self
                    .began(at)
                    .and_then(|began| began.checked_add(wait))
                    .filter(|&at| !self.replaying || at > Instant::now());
                self.set_status(Status::Retrying(Retry {
                    attempt: attempt.saturating_add(1),
                    of: max_attempts,
                    at,
                    reason: message.as_deref().map(crate::error_hint::reason),
                }));
                true
            }
            EventPayload::Transient(TransientPayload::ModelDelta {
                reasoning,
                text,
                tool_call_delta,
                ..
            }) => self.model_delta(reasoning, text, tool_call_delta),
            EventPayload::ModelResponse {
                thought_ms,
                usage,
                served,
                ..
            } => {
                if let Some(routed) = served.and_then(|served| served.routed) {
                    let mut all = self.routed.take().unwrap_or_default();
                    all.add(self.provider(), routed);
                    self.routed = Some(all);
                }
                self.model_response(change, thought_ms, usage)
            }
            EventPayload::ModelError {
                error_kind,
                status,
                message,
                ..
            } => {
                // The attempt stopped streaming without a response. Close the
                // open reply and its clock before recording the failure, and
                // withdraw calls that never started: no later event finishes them.
                // The slot stays open because a partial reply can follow the
                // error, and it belongs above the failure it came from.
                self.drop_composing();
                self.close_reply();
                self.push_block(Block::Failure {
                    problem: format!("the model failed: {message}"),
                    hint: servo_agent_plugin_sdk::model_error_hint(&error_kind, status).into(),
                });
                self.model_failure = Some(message);
                true
            }
            EventPayload::ToolStarted {
                call_id,
                description,
                command,
                shell,
                ..
            } => self.tool_started(Tool {
                shell,
                started: self.began(at),
                ..Tool::running(call_id, description, command, person)
            }),
            EventPayload::Transient(TransientPayload::ToolOutput { call_id, data }) => {
                self.tool_output(&call_id, &data)
            }
            EventPayload::ToolFinished {
                call_id,
                outcome,
                annotations,
                ..
            } => {
                let mut memories = memory_touches(&annotations);
                for memory in &mut memories {
                    Self::safe(&mut memory.name);
                    Self::safe(&mut memory.about);
                }
                if !memories.is_empty()
                    && let Some(at) = self.tool(&call_id)
                    && let Some(Block::Tool(tool)) = self.blocks.get_mut(at)
                {
                    tool.memories = memories;
                }
                self.tool_finished(&call_id, outcome, person)
            }
            // A session that was closed mid-turn leaves a process group behind,
            // and the next surface to open it either stopped it or could not say
            // it did. Both are worth a line: the second one may still be changing
            // the workspace, and nothing else in this transcript says so.
            EventPayload::CommandInvoked {
                call_id,
                invocation_id,
                name,
                argv,
            } => {
                let counted = call_id.zip(Nested::of(&name, &argv));
                self.nested.insert(invocation_id, counted);
                false
            }
            EventPayload::CommandFinished {
                invocation_id,
                exit_code,
                ..
            } => {
                let Some((call_id, kind)) = self.nested.remove(&invocation_id).flatten() else {
                    return false;
                };
                exit_code == 0 && self.count_nested(&call_id, kind)
            }
            EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
                session_id,
            } => self.command_reaped(pid, outcome, reason, session_id),
            EventPayload::PicturesShown { pictures, .. } => {
                let folder = self.folder.as_deref();
                let shown = pictures.into_iter().map(|picture| ShownPicture {
                    kept: folder.and_then(|folder| crate::pictures::kept(folder, &picture.blob)),
                    name: picture.name,
                    caption: picture.caption,
                });
                let shown = shown.collect();
                self.push_block(Block::Pictures(shown));
                true
            }
            EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
                content,
            } => {
                self.drop_composing();
                self.finish_reply();
                if self.refused_by_reviewer(&call_id, &plugin) {
                    return true;
                }
                // The session already says what was refused and which entry, mode, or
                // person refused it.
                self.push_block(if plugin == PERMISSIONS_ID {
                    Block::Failure {
                        problem: content.unwrap_or(reason),
                        hint: "/permissions shows what decides each command".to_owned(),
                    }
                } else {
                    Block::Failure {
                        problem: format!("{plugin} refused a command: {reason}"),
                        hint: format!(
                            "adjust the {plugin} policy or change the command, then ask again"
                        ),
                    }
                });
                true
            }
            // A fault is reported as a warning rather than a failure block: a
            // fail-open hook is turned off while the turn goes on, and a
            // fail-closed one stops or denies an action without failing the turn's
            // log entry. A failure block would draw a fatal-looking red over what
            // the loop handled.
            EventPayload::PluginError {
                plugin,
                point,
                message,
            } => {
                self.warning(
                    format!("{plugin} failed at {}: {message}", point.as_str()),
                    format!(
                        "check the {plugin} configuration, or update or disable the plugin if it keeps failing"
                    ),
                );
                true
            }
            // The command that started an agent is in the transcript already, and the
            // number of the ones at work is on the prompt.
            EventPayload::ChildSpawned {
                agent_id: Some(_), ..
            } => false,
            EventPayload::ChildSpawned { child_id, .. } => {
                self.feedback(format!("started session {child_id}"));
                true
            }
            EventPayload::TurnFinished {
                turn_id,
                reason,
                stopped_by,
            } => {
                self.beats.spent += 1;
                if !self.replaying {
                    self.beats.worked += 1;
                }
                self.turn_finished(turn_id, reason, stopped_by, at)
            }
            EventPayload::Transient(TransientPayload::QueueChanged { queue, unsent }) => {
                self.queue_changed(queue, unsent);
                true
            }
            EventPayload::SessionAsked {
                title,
                question,
                duration_ms,
                problem,
                ..
            } => {
                self.push_block(Block::Note {
                    kind: NoteKind::Asked {
                        answered: problem.is_none(),
                        duration_ms,
                    },
                    text: asked_line(title.as_deref(), &question),
                });
                true
            }
            EventPayload::SessionHeld {
                from,
                title,
                limits,
                instead_of,
            } => {
                if let Some(before) = instead_of {
                    self.mode = limits.mode;
                    self.is_mode_held = true;
                    self.push_block(Block::Note {
                        kind: NoteKind::Feedback,
                        text: held_line(title.as_deref(), before, limits.mode),
                    });
                }
                self.senders.insert(from.to_string(), title);
                true
            }
            EventPayload::SessionReleased { mode } => {
                self.is_mode_held = false;
                self.mode_changed(mode)
            }
            EventPayload::MessageWithdrawn { queue_id, why } => {
                self.withdrawn(&queue_id, why);
                true
            }
            EventPayload::SteerRefused { turn_id } => {
                self.queue.refused(&turn_id);
                true
            }
            // The session's own record of a failure that `model.error` already put on
            // the screen. A turn that failed for any other reason still says so.
            EventPayload::Warning { code, message, .. }
                if code == "turn.failed" && self.model_failure.as_ref() == Some(&message) =>
            {
                false
            }
            EventPayload::Warning { code, message, .. }
                if code == NoticeKind::Compaction.as_str()
                    && self.compaction_failure.as_ref() == Some(&message) =>
            {
                self.compaction_failure = None;
                false
            }
            EventPayload::Warning {
                code,
                message,
                hint,
            } if code == "skill_not_loaded" => {
                self.unloaded(message, hint.unwrap_or_default());
                true
            }
            EventPayload::Warning {
                code,
                message,
                hint,
            } => {
                match hint {
                    Some(hint) if code == NoticeKind::Compaction.as_str() => {
                        self.compaction_failed(Compactor::Session, message, hint);
                    }
                    Some(hint) => self.warning(message, hint),
                    None => self.feedback(message),
                }
                true
            }
            EventPayload::Notice {
                kind: NoticeKind::Compaction,
                message,
                ..
            } => {
                self.compacted(Compactor::Session, message);
                true
            }
            EventPayload::Notice {
                kind: NoticeKind::Feedback,
                message,
                models,
            } if !models.is_empty() => {
                let mut note = ModelsNote::new(message, self.provider(), &models);
                note.say(&self.names);
                self.push_block(Block::Models(note));
                true
            }
            EventPayload::Notice {
                kind: NoticeKind::Feedback,
                message,
                ..
            } => {
                self.feedback(message);
                true
            }
            EventPayload::Notice {
                kind: NoticeKind::Goal(note),
                message,
                ..
            } => {
                self.goal(note, message);
                true
            }
            EventPayload::Notice {
                kind: NoticeKind::Plan(note),
                message,
                ..
            } => {
                self.note(NoteKind::Plan(note), message);
                true
            }
            EventPayload::Notice { .. } => false,
            EventPayload::Transient(TransientPayload::Progress {
                kind: NoticeKind::Compaction,
                message,
            }) => {
                self.compaction_running(Compactor::Session, message);
                true
            }
            EventPayload::ApprovalRequested {
                approval_id,
                call_id,
                detail,
                ..
            } => {
                let shown = || {
                    self.blocks.iter().rev().find_map(|block| match block {
                        Block::Tool(tool) if tool.call_id == call_id => Some(tool.command.clone()),
                        _ => None,
                    })
                };
                let command = self.hiding.get(&call_id).cloned().or_else(shown);
                // A log says what was asked, and nobody waits for the answer.
                if self.replaying {
                    return false;
                }
                self.approval = Some(Approval::new(approval_id, &detail, command.as_deref()));
                true
            }
            EventPayload::ApprovalResolved { approval_id, .. } => {
                let resolved = self
                    .approval
                    .take_if(|approval| approval.id == approval_id)
                    .is_some();
                if resolved {
                    self.restand();
                    self.show_next_question();
                }
                resolved
            }
            EventPayload::GrantRequested {
                grant_id,
                request,
                agent,
                ..
            } => self.grant_requested(grant_id, request, agent),
            EventPayload::GrantResolved { grant_id, .. } => self.grant_resolved(&grant_id),
            EventPayload::PermissionRequested {
                permission_id,
                call_id,
                line,
                items,
                unreadable,
                rerun,
                agent,
                shell,
                view,
            } => self.permission_requested(
                permission::Ask::new(permission_id, call_id, line, items, unreadable, rerun)
                    .asked_by(agent)
                    .in_shell(shell)
                    .of_view(view),
            ),
            EventPayload::PermissionResolved {
                permission_id,
                answer,
                by,
                reason,
                keyed: _,
            } => self.permission_resolved(&permission_id, answer, by, reason.as_deref()),
            EventPayload::PermissionModeChanged { mode } => self.mode_changed(mode),
            EventPayload::PermissionRemembered {
                pattern, access, ..
            } => {
                let what = permission::used(&pattern, access);
                self.feedback(format!("Allowed for this session: {what}"));
                true
            }
            EventPayload::QuestionRequested {
                question_id,
                call_id,
                question,
                title,
                choices,
                multiple,
                allow_blank,
                look,
                page,
                agent,
                steps,
                later,
                own_words: _,
            } => self.question_requested(WaitingQuestion {
                id: question_id,
                call_id,
                agent,
                text: question,
                title,
                choices,
                multiple,
                allow_blank,
                look,
                page,
                steps,
                later,
            }),
            EventPayload::QuestionResolved {
                question_id, said, ..
            } => {
                let refusal = said.as_ref().and_then(|said| said.refusal());
                if let Some(refusal) = &refusal {
                    self.feedback(refusal.clone());
                }
                self.question_resolved(question_id) || refusal.is_some()
            }
            EventPayload::QuestionAnswered { said, .. } => {
                let Some(answer) = &said.answer else {
                    return false;
                };
                self.reply = None;
                self.push_block(Block::Answer {
                    name: super::grant::safe_line(&said.name()),
                    answer: display_safe(answer).into_owned(),
                });
                true
            }
            _ => false,
        }
    }

    /// What the harness said to the model on its own account.
    fn developer_message(
        &mut self,
        content: String,
        trigger: Option<WakeTrigger>,
        steered: bool,
    ) -> bool {
        // A harness wake is not a line the person typed: it has no user
        // mark, carries no attachments or slash commands, and is drawn
        // as what activated the harness rather than as the full prompt
        // the model received. One that reached a turn already running
        // activated nothing, so it is a feedback message that says what happened.
        self.reply = None;
        // What happened to the run has a line of its own just above.
        if matches!(trigger, Some(WakeTrigger::Workflow { .. })) {
            return false;
        }
        let brought = trigger
            .as_ref()
            .and_then(|trigger| woken_by(trigger, &content));
        let brought = brought.map(|(title, words)| (title, words.to_owned()));
        let (kind, text) = match trigger {
            Some(trigger) if steered => match ended_caption(&trigger) {
                Some(text) => (NoteKind::Feedback, text),
                None => return false,
            },
            Some(trigger) => (NoteKind::Wake, wake_caption(&trigger)),
            None => (NoteKind::Feedback, content),
        };
        self.push_block(Block::Note { kind, text });
        if let Some((title, words)) = brought {
            self.push_block(Block::Report {
                title,
                words,
                state: None,
                took_ms: None,
                program: None,
                is_session: true,
                expanded: false,
            });
        }
        true
    }

    /// Show the line that asked for `workflow`, unless the command that did so is still here
    /// and has shown it.
    fn asked_for_workflow(&mut self, workflow: &str, line: String) -> bool {
        let is_same =
            |other: &str| other.split_whitespace().next() == line.split_whitespace().next();
        if self.own.held.as_deref().is_some_and(is_same) {
            self.own.held = None;
        } else if let Some(at) = self.own.line
            && let Some(Block::User { text, .. }) = self.blocks.get(at)
            && is_same(text)
        {
            return false;
        }
        let marks = crate::view::asked_marks(&line, workflow);
        self.own.line = Some(self.blocks.end());
        self.push_block(Block::User {
            text: line,
            ran: true,
            files: Vec::new(),
            attachments: Vec::new(),
            marks,
            agents: Vec::new(),
        });
        true
    }

    /// Show what happened to a run. An answer joins its question, unless something was said
    /// in between.
    fn workflow_news(&mut self, news: WorkflowNews) {
        let last = self.blocks.end().checked_sub(1);
        if let Some(at) = last
            && let Some(Block::Workflow(before)) = self.blocks.get_mut(at)
            && news.answers(before)
        {
            *before = news;
            self.touch(at);
            return;
        }
        self.push_block(Block::Workflow(news));
    }

    /// Mark the agents and the sessions in the message before `note`, which names them to the
    /// model.
    fn names_noted(&mut self, note: &str) -> bool {
        let names: Vec<&str> = noted_agents(note).collect();
        let sessions: Vec<&str> = noted_sessions(note).collect();
        let is_message = |block: &Block| matches!(block, Block::User { .. });
        let at = self.blocks.rposition(is_message);
        let Some(at) = at.filter(|_| !names.is_empty() || !sessions.is_empty()) else {
            return false;
        };
        if let Some(Block::User { text, agents, .. }) = self.blocks.get_mut(at) {
            // Each kind comes in a note of its own.
            let mut named = crate::mention::words_that_name(text, &names);
            named.extend(crate::mention::words_that_name_sessions(text, &sessions));
            agents.retain(|before| !named.contains(before));
            agents.extend(named);
        }
        self.touch(at);
        true
    }

    /// What agents answered, one block for each.
    fn agent_report(&mut self, content: &str, agents: &[ReportedAgent]) -> bool {
        // Words this build cannot split are still an agent's words, and are shown
        // as that rather than left out.
        let answers = agent_answers(content, agents).unwrap_or_else(|| {
            let ids: Vec<&str> = agents.iter().map(|agent| agent.id.as_str()).collect();
            vec![(ids.join(", "), content)]
        });
        for (id, words) in answers {
            let block = self.blocks.end();
            let heading = self.agent(id, Step::Reported { block }).unwrap_or_default();
            self.push_block(Block::Report {
                title: heading.title,
                words: words.trim().to_owned(),
                state: heading.state,
                took_ms: heading.took_ms,
                program: heading.program,
                is_session: false,
                expanded: false,
            });
        }
        self.reply = None;
        true
    }

    /// What a hook gave the model to read, in one line. `/inspect` has all of it.
    fn hook_context(&mut self, point: HookPoint, name: &str, content: &str) -> bool {
        self.reply = None;
        self.push_block(Block::Note {
            kind: NoteKind::Feedback,
            text: hook_caption(point, name, content),
        });
        true
    }

    /// Text that came `from` somewhere else, under where that was. It has no mark of a line
    /// of the person's, because it is none.
    fn outside_message(&mut self, from: &str, content: &[ContentPart]) -> bool {
        let words = content.iter().filter_map(|part| match part {
            ContentPart::Text { text } => Some(text.trim()),
            _ => None,
        });
        let words = words.collect::<Vec<_>>().join("\n");
        let files = content.iter().filter_map(|part| Attachment::of(part, None));
        let files: Vec<String> = files
            .map(|file| file.name.unwrap_or_else(|| "a file".to_owned()))
            .collect();
        let sender = sending_session(from);
        let mut title = match sender.map(|id| self.senders.get(id).cloned().flatten()) {
            Some(title) => title.unwrap_or_else(|| "Another session".to_owned()),
            None => format!("From {from}"),
        };
        if !files.is_empty() {
            title.push_str(&format!(", with {}", files.join(", ")));
        }
        self.push_block(Block::Report {
            title,
            words,
            state: None,
            took_ms: None,
            program: None,
            is_session: sender.is_some(),
            expanded: false,
        });
        self.reply = None;
        true
    }

    /// Take in what the log says next of agent `id`, and give what goes above its answer.
    pub(super) fn agent(&mut self, id: String, step: Step) -> Option<Heading> {
        let agent = self.agents.entry(id.clone()).or_default();
        let heading = agent.step(&id, &step);
        if self.older.is_some() {
            agent.steps.push(step);
        }
        heading
    }

    /// A committed line: the person's words, with the skills and files it carried.
    /// A message of the person's, for which they may have typed `line`.
    fn user_message(
        &mut self,
        change: Change,
        line: Option<&str>,
        steered: bool,
        listed: bool,
    ) -> bool {
        let content = match self.appended(change) {
            Some(Message::User { content, .. }) => content.clone(),
            _ => return false,
        };
        let text = content
            .iter()
            .filter_map(|part| match part {
                ContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        let folder = self.folder.as_deref();
        let attachments: Vec<Attachment> = content
            .iter()
            .filter_map(|part| Attachment::of(part, folder))
            .collect();
        let (typed, files) = match split_mentions(&text) {
            Some((typed, files)) => (typed.into_owned(), files),
            None => (text.clone(), Vec::new()),
        };
        // What was listed left the list as it was read.
        if let Some(turn) = self.turn.as_ref().filter(|_| steered && !listed) {
            self.queue.read(turn, &typed);
        }
        let skills = skill_turns(&text);
        if !skills.is_empty() {
            self.carried(&typed, files, attachments);
            for name in skills {
                self.push_block(Block::Skill {
                    name: name.to_owned(),
                });
            }
        } else if !typed.trim().is_empty() || !attachments.is_empty() {
            // A message of files alone is still a turn: dropping it
            // would leave the reply that answers it with nothing above.
            // One line for a command and the message that it is.
            let line = line.filter(|line| is_command_with(line, &typed));
            let name = line.map(|line| line.find(char::is_whitespace).unwrap_or(line.len()));
            self.push_block(Block::User {
                text: line.map_or(typed, str::to_owned),
                ran: true,
                files,
                attachments,
                marks: name.map(|end| (0..end, Role::Accent)).into_iter().collect(),
                agents: Vec::new(),
            });
        }
        self.reply = None;
        true
    }

    /// Show `files` and `attached` on the line that `turn` was made of, which went up as it
    /// was sent and before anything it names was read.
    fn carried(&mut self, turn: &str, files: Vec<MentionedFile>, attached: Vec<Attachment>) {
        let waits = |block: &Block| match block {
            // One that has its files is another turn of the same words.
            Block::User {
                text,
                files,
                attachments,
                ..
            } => files.is_empty() && attachments.is_empty() && skill_accepted(turn, text),
            _ => false,
        };
        let Some(at) = self.blocks.rposition(waits) else {
            return;
        };
        self.preserve(at);
        if let Some(Block::User {
            files: shown,
            attachments,
            ..
        }) = self.blocks.get_mut(at)
        {
            *shown = files;
            *attachments = attached;
        }
        self.mark(at);
    }

    /// A line names a skill that could not be loaded, so nothing of it was sent. It is
    /// the oldest of those the session still has: what waits for the turn that runs, or
    /// for one to start.
    fn unloaded(&mut self, problem: String, hint: String) {
        let sent = self.queue.taken_off(self.turn.as_ref());
        let at = sent.and_then(|sent| {
            let of_line =
                |block: &Block| matches!(block, Block::User { text, .. } if accepted(text, &sent));
            self.blocks.rposition(of_line)
        });
        self.unmark(at);
        self.report(problem, hint);
        if self.turn.is_none() && !self.replaying {
            self.ended = Some((Work::Turn, Ending::Failed));
        }
    }

    /// Start the turn's clock and take its line out of the queue.
    fn turn_started(&mut self, turn_id: TurnId, at: Option<i64>) -> bool {
        // Nothing has arrived yet, so the most the surface can say is that
        // it is working on it. The turn's own clock starts here, before
        // the first byte of anything, because that wait is the one a
        // person is sitting through.
        self.status = Status::Working;
        self.model_failure = None;
        // The dock drops what the transcript now shows as a turn.
        self.queue.begun(&turn_id);
        self.turn = Some(turn_id);
        self.turn_start = self.blocks.end();
        self.log_end = None;
        self.turn_since = self.began(at);
        self.turn_began = at;
        self.routed = None;
        self.turn_ms = Some(0);
        self.thinking = None;
        true
    }

    /// One streamed piece of the reply being written.
    fn model_delta(
        &mut self,
        reasoning: Option<String>,
        text: Option<String>,
        tool_call_delta: Option<ToolCallDelta>,
    ) -> bool {
        // A delta carries a thought, a word, or a fragment of the call the
        // model is writing, and each is a different thing happening, so each
        // says a different word. The scroll is left alone by all three: a
        // reader who paged up is anchored to the row they are on, and a
        // delta does not pull them back to a reply they are not reading.
        let mut changed = false;
        if let Some(reasoning) = reasoning.filter(|text| !text.is_empty()) {
            self.thought_text().push_str(&reasoning);
            self.set_status(Status::Thinking);
            changed = true;
        }
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            self.reply_text().push_str(&text);
            self.set_status(Status::Writing);
            changed = true;
        }
        if let Some(delta) = tool_call_delta {
            changed |= self.compose(&delta);
            self.set_status(Status::Preparing);
        }
        changed
    }

    /// Settle the reply on what the response says the message was.
    fn model_response(&mut self, change: Change, thought_ms: Option<u64>, usage: Usage) -> bool {
        self.usage = Some(usage);
        let (text, reasoning) = self.appended(change).map_or_else(
            || (String::new(), None),
            |message| (message.text(), message.reasoning()),
        );
        // The reply is authoritative: a delta lost to a lag is made good by
        // what the response says the message was, and a retry that ends
        // with no text at all replaces what the attempt before it streamed.
        // A tool-call-only response has no reply at all: opening an empty
        // one would split the working group around a row nothing draws.
        let has_reply = !text.trim().is_empty()
            || reasoning
                .as_deref()
                .is_some_and(|reasoning| !reasoning.trim().is_empty());
        let existing = self
            .reply
            .filter(|&at| matches!(self.blocks.get(at), Some(Block::Reply { .. })));
        let at = existing.or_else(|| has_reply.then(|| self.reply_slot()));
        if let Some(at) = at {
            self.mark(at);
            if let Some(Block::Reply {
                text: said,
                reasoning: thought,
                thought: clock,
                ..
            }) = self.blocks.get_mut(at)
            {
                *said = text;
                *thought = reasoning.unwrap_or_default();
                // The measured wait travels with the response, because it is
                // the only copy a resumed session ever sees: the deltas that
                // measured it live are not in the log.
                if let Some(thought_ms) = thought_ms {
                    *clock = Some(Duration::from_millis(thought_ms));
                }
            }
        }
        // The response's measurement is the exact window; settling the
        // local clock after it would replace that number with arrival
        // time. Close the window without overwriting what the response
        // just supplied.
        if thought_ms.is_some() {
            self.thinking = None;
        }
        self.finish_reply();
        true
    }

    /// Open a running command's row, or turn the row it was written on into it.
    fn tool_started(&mut self, tool: Tool) -> bool {
        let person = tool.person;
        self.set_status(Status::Executing);
        // A call the model was writing has the row it was written on, and
        // starting it is that call beginning to run rather than a second
        // block saying the same thing: the row turns from its being
        // composed into it running, in the place the reader watched it fill
        // in. A call that arrives with nothing composed — a replay, or a
        // provider that sent no fragments — opens its own row.
        if person {
            self.person = Some(tool.call_id.clone());
        }
        // One of the person's own was written by nobody but them.
        let written = match person {
            true => None,
            false => self.started_call(&tool.call_id),
        };
        match written.and_then(|at| self.blocks.get_mut(at).map(|row| (at, row))) {
            Some((at, row)) => {
                *row = Block::Tool(tool);
                self.mark(at);
            }
            None => self.push_block(Block::Tool(tool)),
        }
        if !person {
            self.finish_reply();
        }
        true
    }

    /// Append what a running command printed, keeping the tail of it.
    fn tool_output(&mut self, call_id: &CallId, data: &str) -> bool {
        let Some(at) = self.tool(call_id) else {
            return false;
        };
        let Some(Block::Tool(tool)) = self.blocks.get_mut(at) else {
            return false;
        };
        tool.output.push_str(data);
        // Counted as it arrives, not read back off the window: what the
        // window holds is what is left after the cut, and the size of the
        // output is the size it all came to.
        let seen = tool.output_bytes.unwrap_or(0) + data.len() as u64;
        tool.output_bytes = Some(seen);
        tool.output_newlines += data.bytes().filter(|byte| *byte == b'\n').count() as u64;
        // Cut the way a finished result is cut, so a line that ends on
        // the window's edge is not what is left of the output.
        if tool.output.len() > TAIL {
            tool.output = tail(&tool.output);
        }
        tool.output_whole = tool.output.len() as u64 == seen;
        let from = group_start_at(self.blocks.all(), self.transcript, at);
        self.mark(from);
        true
    }

    /// Settle a command's row on how it ended and what it printed.
    fn tool_finished(
        &mut self,
        call_id: &CallId,
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome,
        person: bool,
    ) -> bool {
        let servo_agent_plugin_sdk::protocol::ExecOutcome {
            exit_code,
            signal,
            timed_out,
            interrupted,
            duration_ms,
            output_inline,
            output_path,
            output_bytes,
            output_lines,
            binary,
            job,
            ..
        } = outcome;
        if person && !self.replaying {
            let ending = Ending::of_shell(exit_code, signal, timed_out, interrupted);
            self.ended = Some((Work::Shell, ending));
        }
        // A call that never started can still finish: malformed arguments take that
        // path, and so does a command that was called as a tool. What it says is for
        // the model, which corrects its call, so nothing is drawn. `/inspect` has it.
        if self.tool(call_id).is_none() {
            if !person {
                self.drop_call(call_id);
            }
            self.after_command(person);
            return true;
        }
        let Some(at) = self.tool(call_id) else {
            return false;
        };
        let replaying = self.replaying;
        let Some(Block::Tool(tool)) = self.blocks.get_mut(at) else {
            return false;
        };
        tool.exit = exit_code;
        tool.duration_ms = Some(duration_ms);
        // The person's own command is drawn open from the first row, and what it
        // printed was redacted on the way here: the capture on disk is the
        // output as it was, so a block that read it back would show what the
        // redaction had held out. Its inline text is the whole of what is
        // drawn, and the capture stays for whoever opens it by name.
        let captured = output_path.is_some() && !person;
        // The capture of a session on another machine is a file there: of what it holds only
        // the end that the log has is shown.
        tool.output_path = output_path.filter(|_| captured && self.machine.is_none());
        tool.output_bytes = Some(output_bytes);
        tool.output_lines = Some(output_lines);
        tool.binary = binary;
        // Core keeps a result inline whole when it fits its own budget and
        // writes a capture when it does not: with nothing to point at, what
        // arrived here is the only copy there is, so it is kept entire and
        // the collapsed preview is what limits the drawing.
        // A resume replays every tool block before the first frame, and
        // reading each capture there would make the first frame wait on the
        // disk for history nobody has opened. The log's inline text is the
        // collapsed preview; the capture is read when the block is expanded.
        let deferred = replaying && captured;
        // A block expanded while its command ran reads the capture as soon
        // as there is one: the preview it started with is the collapsed
        // view, and it is not what the user asked to see.
        let expanded = if tool.expanded && !deferred {
            tool.output_path
                .as_deref()
                .and_then(|path| read_tail(path, EXPAND))
        } else {
            None
        };
        // A result core could not keep inline whole is a capture with an
        // omission note leading its inline text: a first line past the
        // budget leaves the note followed by the preserved tail. The capture
        // is the output, so a bounded tail of it is what a collapsed block
        // draws -- read only when the note leads, so a hook's rewrite and a
        // binary's summary stay the text they were written as.
        let collapsed = || {
            if deferred {
                return (tail(&output_inline), false);
            }
            match (captured, is_omission(&output_inline)) {
                (true, true) => tool
                    .output_path
                    .as_deref()
                    .and_then(|path| read_tail(path, TAIL as u64))
                    .unwrap_or_else(|| (tail(&output_inline), false)),
                // A capture holds the output and the preview is of it, so
                // this text is a preview however much of it a hook rewrote.
                (true, false) => (tail(&output_inline), false),
                (false, _) => (output_inline.clone(), true),
            }
        };
        tool.output_head = if !deferred && captured && is_omission(&output_inline) {
            tool.output_path
                .as_deref()
                .and_then(|path| read_head(path, TAIL))
                .unwrap_or_else(|| head(&output_inline))
        } else {
            head(&output_inline)
        };
        (tool.output, tool.output_whole) = expanded.unwrap_or_else(collapsed);
        // An exit code has to say zero to be a success: a command killed by
        // a signal and one the executor could not launch have none.
        tool.state = if job.is_some() {
            tool.background_jobs += 1;
            ToolState::Job
        } else if interrupted {
            ToolState::Stopped
        } else if timed_out || exit_code != Some(0) {
            ToolState::Failed
        } else {
            ToolState::Ok
        };
        tool.job = job;
        // The command is done, so the session is waiting on the model again
        // even if the next response is slow to arrive. The turn's clock is
        // the one that counts that wait; a reply's is the thought it spent,
        // and is opened by the thought itself.
        self.after_command(person);
        let from = group_start_at(self.blocks.all(), self.transcript, at);
        self.mark(from);
        true
    }

    /// Say what happened to a command an earlier session left running.
    fn command_reaped(
        &mut self,
        pid: u32,
        outcome: ReapOutcome,
        reason: Option<String>,
        session_id: Option<SessionId>,
    ) -> bool {
        // A descendant's leftover is named for it: "the last session" is
        // the resumed session's own predecessor, which did not leave it.
        // The id comes out of a log file, so a terminal sequence in it is
        // dropped rather than drawn.
        let owner = match session_id {
            Some(session) => {
                format!("session {}", display_safe(session.as_str()))
            }
            None => "the last session".to_owned(),
        };
        // Stopping the leftover is the machine tidying up after itself,
        // and it worked; failing to confirm it is a thing to look twice
        // at, because nothing else on the surface says the workspace may
        // still be changing under it.
        match outcome {
            ReapOutcome::Stopped => self.feedback(format!(
                "stopped the command {owner} left running (process group {pid})"
            )),
            ReapOutcome::Unverified => {
                let reason = reason.as_deref().unwrap_or("it could not be confirmed");
                self.warning(
                    format!(
                        "could not confirm the command {owner} left was stopped ({reason}): process group {pid} may still be running"
                    ),
                    format!(
                        "check whether process group {pid} is still running and stop it before continuing"
                    ),
                );
            }
            _ => {}
        }
        true
    }

    /// Close the turn, and queue what it did not read.
    fn turn_finished(
        &mut self,
        turn_id: TurnId,
        reason: TurnReason,
        stopped_by: Option<StoppedBy>,
        at: Option<i64>,
    ) -> bool {
        if self.approval.take().is_some() {
            self.restand();
        }
        self.drop_turn_questions();
        // What the turn did not read, the session runs next as turns of
        // their own, ahead of what was queued behind it. The dock says the
        // same: those lines are queued now, in the order they were typed.
        // Only this turn's: a line the next turn has already taken is that
        // turn's to read, and this `turn.finished` may be still on its way
        // to a surface the session has moved past.
        self.queue.over(&turn_id, reason);
        // Queued turns are counted by their own `TurnStarted`, so finishing
        // one must not decrement another turn's place in the queue. A turn
        // that started before this one finished is already streaming, and
        // closing its reply would split it in two.
        self.last = Some(reason);
        self.log_end = Some(reason);
        if !self.replaying {
            self.ended = Some((Work::Turn, Ending::of_turn(reason)));
        }
        let own = self.turn.as_ref().is_none_or(|current| current == &turn_id);
        self.said_over = Some(turn_id.clone());
        let began = self.turn_began.take_if(|_| own);
        let messages = match own {
            true => std::mem::take(&mut self.heard),
            false => Vec::new(),
        };
        let routed = self.routed.take_if(|_| own);
        if own {
            self.lets_go_of_the_turn();
            // A turn accepted behind this one is still owed, so the
            // surface stays busy until that one starts, and its own clock
            // starts with it.
            self.status = if self.queue.owes() {
                Status::Working
            } else {
                Status::Idle
            };
        }
        if let Some(stopped) = stopped_by {
            // Asked for and not done: the turn ends here, whatever was
            // being written is finished, so the turn's own failure shape
            // is what it takes.
            self.push_block(Block::Failure {
                problem: format!("{} stopped the turn: {}", stopped.plugin, stopped.reason),
                hint: format!(
                    "check the {} policy or hook that stopped the turn, adjust it or the request, then retry",
                    stopped.plugin
                ),
            });
        }
        if own {
            let mut ended = TurnEnd {
                id: turn_id,
                reason,
                took: None,
                at,
                cost: None,
                messages,
                lines: None,
                routed,
            };
            if let Some(routed) = &mut ended.routed {
                routed.say(&self.names);
            }
            ended.began(began);
            ended.costs(&self.costs);
            self.push_block(Block::Turn(ended));
        }
        true
    }

    /// Let go of all that is a turn's own, which is over however that was learned.
    pub(super) fn lets_go_of_the_turn(&mut self) {
        self.turn = None;
        self.turn_start = self.blocks.end();
        self.drop_call_permissions();
        self.drop_composing();
        self.finish_reply();
        self.turn_since = None;
        self.turn_ms = None;
        self.turn_began = None;
        self.heard.clear();
        self.routed = None;
        self.reviews.rests();
    }

    /// Say on the row that each turn ended on what it cost, now that the messages cost
    /// `costs`. Says whether one is new.
    pub(crate) fn turns_cost(&mut self, costs: BTreeMap<MsgId, u64>) -> bool {
        if self.costs == costs {
            return false;
        }
        let mut new = Vec::new();
        for (at, block) in self.blocks.numbered_mut() {
            if let Block::Turn(ended) = block
                && ended.costs(&costs)
            {
                new.push(at);
            }
        }
        self.costs = costs;
        for at in &new {
            self.touch(*at);
        }
        !new.is_empty()
    }

    /// The provider that is asked.
    fn provider(&self) -> &str {
        self.model.split_once('/').map_or("", |(name, _)| name)
    }

    /// Call the providers and models by `names`. Says whether one is new.
    pub(crate) fn call_by(&mut self, names: ModelNames) -> bool {
        if self.names == names {
            return false;
        }
        let mut new = Vec::new();
        for (at, block) in self.blocks.numbered_mut() {
            let named = match block {
                Block::Turn(ended) => ended.routed.as_mut().is_some_and(|it| it.say(&names)),
                Block::Models(note) => note.say(&names),
                _ => false,
            };
            if named {
                new.push(at);
            }
        }
        self.names = names;
        for at in new {
            self.touch(at);
        }
        true
    }

    /// The last turn that ended, while none runs.
    pub(crate) fn ended_turn(&self) -> Option<&TurnId> {
        if self.turn.is_some() {
            return None;
        }
        let at = self
            .blocks
            .rposition(|block| matches!(block, Block::Turn(_)))?;
        match &self.blocks[at] {
            Block::Turn(ended) => Some(&ended.id),
            _ => None,
        }
    }

    /// Say on the row that `turn` ended on what it changed. Says whether that is new.
    pub(crate) fn turn_changed(&mut self, turn: &TurnId, lines: Option<Lines>) -> bool {
        let of_it = |block: &Block| matches!(block, Block::Turn(ended) if ended.id == *turn);
        let Some(at) = self.blocks.rposition(of_it) else {
            return false;
        };
        let Some(Block::Turn(ended)) = self.blocks.get_mut(at) else {
            return false;
        };
        let new = std::mem::replace(&mut ended.lines, lines) != lines;
        if new {
            self.touch(at);
        }
        new
    }

    /// Ask the owner now, or queue the question behind what is on screen.
    ///
    /// An agent's waits until the person has time for it, as its permission questions do.
    fn question_requested(&mut self, asked: WaitingQuestion) -> bool {
        // A plugin's step with keys of its own, such as setting web search up, is part of
        // its command, and not a question from the model that the summary counts.
        let counted = asked.look.decline.is_none() && self.count_question(&asked.call_id);
        if asked.later {
            self.waits_for_later(asked);
            return true;
        }
        if self.replaying {
            return counted;
        }
        if asked.agent.is_some() && self.following.as_ref() != Some(&asked.call_id) {
            self.agent_asks
                .push_back(AgentAsk::Question(Box::new(asked)));
        } else if self.question.is_none() && self.approval.is_none() {
            self.question = Some(asked.into());
        } else {
            self.questions.push_back(asked);
        }
        true
    }

    /// Take an answered question down, wherever it was waiting.
    fn question_resolved(&mut self, question_id: QuestionId) -> bool {
        let waited = self.later.len();
        self.later.retain(|question| question.id != question_id);
        let mut changed = self.later.len() != waited;
        if self.replaying {
            return changed;
        }
        if self
            .question
            .as_ref()
            .is_some_and(|question| question.id == question_id)
        {
            self.question = None;
            changed = true;
        }
        let queued = self.questions.len();
        self.questions.retain(|question| question.id != question_id);
        changed |= self.questions.len() != queued;
        if changed {
            self.show_next_question();
        }
        let is_it =
            |ask: &AgentAsk| matches!(ask, AgentAsk::Question(asked) if asked.id == question_id);
        let held = self.agent_asks.len();
        self.agent_asks.retain(|ask| !is_it(ask));
        self.taking_agents &= !self.agent_asks.is_empty();
        changed || self.agent_asks.len() != held
    }

    /// Count one question against the call running it, when that call has a row.
    pub(crate) fn count_question(&mut self, call_id: &CallId) -> bool {
        let Some(at) = self.tool(call_id) else {
            return false;
        };
        let Some(Block::Tool(tool)) = self.blocks.get_mut(at) else {
            return false;
        };
        tool.questions += 1;
        self.touch(at);
        true
    }

    /// Put the next queued owner question on screen once nothing more urgent is
    /// there, keeping its draft (if one was already started) untouched.
    pub(crate) fn show_next_question(&mut self) {
        // A box in front has just closed, so a permission question behind it is on
        // screen from now.
        self.stand_permission();
        if self.question.is_some() || self.approval.is_some() {
            return;
        }
        if let Some(next) = self.questions.pop_front() {
            self.question = Some(next.into());
        }
    }

    /// Drop the questions that calls of the turn asked, including the draft being typed.
    ///
    /// Anything else that asks, such as a step of a workflow or an agent, waits on without the
    /// turn.
    pub(crate) fn drop_turn_questions(&mut self) {
        self.question
            .take_if(|it| !it.later && !it.look.is_beside && it.agent.is_none());
        self.questions
            .retain(|question| question.look.is_beside || question.agent.is_some());
        if self.question.is_none() && self.approval.is_none() {
            self.question = self.questions.pop_front().map(Into::into);
        }
    }

    /// Count a nested invocation against the call that hosted it.
    ///
    /// The invocation can close just after its bash call has finished, so a running
    /// call, a succeeded one, and one that became a job are all eligible.
    fn count_nested(&mut self, call_id: &CallId, kind: Nested) -> bool {
        let Some(at) = self.blocks.rposition(|block| {
            matches!(block, Block::Tool(tool)
            if &tool.call_id == call_id
                && matches!(
                    tool.state,
                    ToolState::Running | ToolState::Ok | ToolState::Job
                ))
        }) else {
            return false;
        };
        self.preserve(at);
        let Some(Block::Tool(tool)) = self.blocks.get_mut(at) else {
            return false;
        };
        match kind {
            Nested::JobStart => tool.background_jobs += 1,
            Nested::McpCall => tool.mcp_calls += 1,
            Nested::WebPage => tool.web_pages += 1,
            Nested::AgentStart => tool.agents_started += 1,
        }
        self.touch(at);
        true
    }

    /// The thought being written, started if the model has begun a reply.
    ///
    /// A thought and a reply body are one block, because they are one turn: the
    /// reasoning is what the model did before it said anything, so it belongs above
    /// the words rather than in a block of its own that the words then follow.
    pub(crate) fn thought_text(&mut self) -> &mut String {
        let at = self.reply_slot();
        self.mark(group_start_at(self.blocks.all(), self.transcript, at));
        // Each stretch of reasoning is its own window. A turn thinks, acts, and
        // thinks again, and a thought that opens while the last one is still open
        // is the same thought still being written; one that opens after the model
        // has said something or written a call is a second thought, and a clock
        // left closed over it would report the first one's number while the second
        // one streams — which is the row above the words claiming the thinking is
        // over as the thinking arrives under it.
        let fresh = self.thinking.is_none();
        if fresh {
            self.thinking = Some(Instant::now());
        }
        match &mut self.blocks[at] {
            Block::Reply {
                reasoning,
                running,
                thought,
                thinking,
                ..
            } => {
                *running = true;
                if fresh {
                    *thought = Some(Duration::ZERO);
                }
                *thinking = true;
                reasoning
            }
            _ => unreachable!("the slot is a reply"),
        }
    }

    /// The reply being written, started if the model has begun one.
    pub(crate) fn reply_text(&mut self) -> &mut String {
        let at = self.reply_slot();
        self.mark(at);
        // The words end the thought's window: from here the model is answering, and
        // a clock still counting would say it is still thinking over an answer it had
        // already begun.
        self.settle_thought();
        match &mut self.blocks[at] {
            Block::Reply { text, running, .. } => {
                *running = true;
                text
            }
            _ => unreachable!("the slot is a reply"),
        }
    }

    /// Fold one fragment of the call the model is writing in.
    ///
    /// The fragment opens a row on the first one that says what the command is, or
    /// as soon as a bash call is named, and grows that row from then on: the point
    /// of drawing it is that the wait for a call to finish being written is the
    /// longest unexplained silence in a turn.
    pub(crate) fn compose(&mut self, delta: &ToolCallDelta) -> bool {
        // A call is the answer taking shape, not more thinking: whatever window the
        // thought opened closes here, or the clock would count the call as thought.
        self.settle_thought();
        let at = match self
            .composing
            .iter()
            .position(|call| call.index == delta.index)
        {
            Some(at) => at,
            None => {
                self.composing.push(ComposingCall::new(delta.index));
                self.composing.len() - 1
            }
        };
        let call = &mut self.composing[at];
        call.merge(delta);
        if let Some(id) = &delta.id
            && call.call_id.as_ref() != Some(id)
        {
            call.call_id = Some(id.clone());
        }
        let slot = call.block;
        let has_said = call.said_text().is_some();
        let is_bash = call.call.is_bash();
        // The model may say what it is about to do before it says how, and the
        // sentence is the row's label either way, so it opens the row on its own:
        // waiting for the command would keep the model's own words off the screen
        // for exactly as long as they are the only thing it has said. A named bash
        // call opens at once with the placeholder, before either has arrived.
        let opens = call.call.command().is_some() || has_said || is_bash;
        match slot {
            Some(slot) => {
                // The description is written after the command it describes as
                // often as before it, so the head is read on every fragment and
                // not only when the row first opens: a row that kept the stand-in
                // after the model said what it meant would be showing the wrong
                // label for the rest of the call. Compare against the row without
                // copying either string first, and only dirty the block when what
                // it draws actually changed.
                let mut update = None;
                {
                    let call = &self.composing[at];
                    let said = call.said_text();
                    let placeholder = said.is_none();
                    let head = said.unwrap_or(match is_bash {
                        true => "Writing bash command...",
                        false => "Writing a command",
                    });
                    let command = call.call.command();
                    if let Some(Block::Tool(tool)) = self.blocks.get(slot) {
                        let head_changed =
                            tool.description != head || tool.description_placeholder != placeholder;
                        let command_changed =
                            command.is_some_and(|command| tool.command != command);
                        if head_changed || command_changed {
                            update = Some((
                                head_changed.then(|| head.to_owned()),
                                command_changed.then(|| command.unwrap_or_default().to_owned()),
                                placeholder,
                            ));
                        }
                    }
                }
                let Some((head, command, placeholder)) = update else {
                    return false;
                };
                // Whatever arrived, the row already on screen says the same thing
                // and no more: a call that described itself first gets its command
                // here, and one that ran its command first gets its description.
                self.mark(slot);
                if let Some(Block::Tool(tool)) = self.blocks.get_mut(slot) {
                    if let Some(command) = command {
                        tool.command = command;
                    }
                    if let Some(head) = head {
                        tool.description = head;
                        tool.description_placeholder = placeholder;
                    }
                }
                true
            }
            None if opens => {
                let (head, placeholder, command, call_id) = {
                    let call = &self.composing[at];
                    let said = call.said_text();
                    let placeholder = said.is_none();
                    let head = match said {
                        Some(said) => said.to_owned(),
                        None if is_bash => "Writing bash command...".to_owned(),
                        None => "Writing a command".to_owned(),
                    };
                    let command = call.call.command().unwrap_or_default().to_owned();
                    // The call has no id of its own until the fragment that carries
                    // one lands, and an empty id is one no real call can have.
                    let call_id = call.call_id.clone().unwrap_or_else(|| CallId::new(""));
                    (head, placeholder, command, call_id)
                };
                if let Some(writing) = self.composing.get_mut(at) {
                    writing.block = Some(self.blocks.end());
                }
                self.push_block(Block::Tool(Tool {
                    call_id,
                    description: head,
                    description_placeholder: placeholder,
                    command,
                    shell: None,
                    output: String::new(),
                    state: ToolState::Composing,
                    job: None,
                    exit: None,
                    duration_ms: None,
                    output_bytes: None,
                    output_newlines: 0,
                    output_lines: None,
                    output_head: String::new(),
                    output_path: None,
                    output_whole: true,
                    binary: false,
                    expanded: false,
                    started: None,
                    person: false,
                    questions: 0,
                    background_jobs: 0,
                    mcp_calls: 0,
                    web_pages: 0,
                    agents_started: 0,
                    memories: Vec::new(),
                }));
                self.mark(self.blocks.end());
                true
            }
            // A call whose arguments say nothing yet has nothing to draw, and a row
            // with neither a command nor a sentence on it is noise in a transcript.
            None => false,
        }
    }

    /// The row the running call `call_id` was composed on, if it was composed.
    ///
    /// Matched by id where the fragment carried one, and otherwise by being the
    /// only call still waiting to start: a provider that streams no id until the
    /// call is complete leaves nothing but the order to go on, and the calls are
    /// written in the order they are started.
    pub(crate) fn started_call(&mut self, call_id: &CallId) -> Option<usize> {
        let named = self
            .composing
            .iter()
            .position(|call| call.call_id.as_ref() == Some(call_id));
        let at = named.or_else(|| self.composing.iter().position(|call| call.block.is_some()))?;
        self.composing
            .remove(at)
            .block
            .filter(|&at| self.is_composed(at))
    }

    /// Whether the block numbered `at` is still a call that is being written.
    fn is_composed(&self, at: usize) -> bool {
        matches!(self.blocks.get(at), Some(Block::Tool(tool)) if tool.state == ToolState::Composing)
    }

    /// Withdraw the call `call_id`, which ended without having started. When none that is
    /// being written is known by that id, it can be any of them, so all go: one that does
    /// start opens a row of its own.
    fn drop_call(&mut self, call_id: &CallId) {
        let named = |call: &ComposingCall| call.call_id.as_ref() == Some(call_id);
        match self.composing.iter().position(named) {
            Some(at) => {
                let row = self.composing.remove(at).block;
                if let Some(row) = row.filter(|&row| self.is_composed(row)) {
                    self.remove_block(row);
                }
            }
            None => self.drop_composing(),
        }
    }

    /// Withdraw the calls that were being written and never started.
    ///
    /// A round that ends, fails, or is retried leaves any call it had not started
    /// behind, and the session will never run one: a row saying `· cargo test` in a
    /// transcript where no such command ran is a claim about the workspace that is
    /// not true.
    pub(crate) fn drop_composing(&mut self) {
        self.composing.clear();
        let composed: Vec<_> = self
            .blocks
            .numbered_mut()
            .filter(|(_, block)| matches!(block, Block::Tool(tool) if tool.state == ToolState::Composing))
            .map(|(at, _)| at)
            .collect();
        for at in composed {
            self.remove_block(at);
        }
    }

    /// Take one block out. Its number goes with it, so whatever else names a block still
    /// names the same one, and what named this one finds nothing.
    pub(crate) fn remove_block(&mut self, at: usize) -> Option<Block> {
        let group = group_start_at(self.blocks.all(), self.transcript, at);
        let removed = self.blocks.remove(at)?;
        let open = Arc::make_mut(&mut self.open);
        open.set(Spot::Block(at), false);
        open.set(Spot::Group(at), false);
        self.newest.take_if(|item| item.block() == at);
        self.cursor.take_if(|item| item.block() == at);
        self.mark(group.min(at));
        self.refresh_frozen();
        Some(removed)
    }

    /// Stop the reply that is streaming without closing its slot.
    pub(crate) fn close_reply(&mut self) {
        self.settle_thought();
        if let Some(at) = self.reply {
            self.mark(group_start_at(self.blocks.all(), self.transcript, at));
            if let Some(Block::Reply {
                running, thinking, ..
            }) = self.blocks.get_mut(at)
            {
                *running = false;
                *thinking = false;
            }
        }
    }

    /// The reply is over: it keeps its text, and the next one gets its own block.
    ///
    /// A call it composed is not withdrawn here: the reply being complete is what
    /// makes the call runnable, and the pre-tool hooks between the two can take a
    /// moment. Only what the turn leaves behind is taken back.
    pub(crate) fn finish_reply(&mut self) {
        self.close_reply();
        self.reply = None;
    }

    /// Withdraw what an attempt streamed, so the next one starts from nothing.
    pub(crate) fn restart_reply(&mut self) {
        self.thinking = None;
        self.drop_composing();
        let Some(at) = self.reply.take() else {
            return;
        };
        if !matches!(self.blocks.get(at), Some(Block::Reply { .. })) {
            return;
        }
        self.mark(at);
        let group = Spot::Group(group_start_at(self.blocks.all(), self.transcript, at));
        if self.blocks.all().last_number() == Some(at) {
            self.remove_block(at);
        } else if let Some(Block::Reply {
            text,
            reasoning,
            running,
            thought,
            thinking,
            ..
        }) = self.blocks.get_mut(at)
        {
            // A command block was appended after the reply started, so the block
            // keeps its place and loses its text — and the thought that led to it,
            // which is what the retry is redoing. The clock it took goes with it: the
            // next attempt thinks again, and it is that thought the row reports.
            text.clear();
            reasoning.clear();
            *thought = None;
            *thinking = false;
            *running = false;
            // A reply with no reasoning is not open to `Ctrl+O` any more.
            Arc::make_mut(&mut self.open).set(Spot::Block(at), false);
        }
        Arc::make_mut(&mut self.open).set(group, false);
    }

    /// Where the reply being written goes, appending one when it is not open.
    pub(crate) fn reply_slot(&mut self) -> usize {
        if let Some(at) = self.reply
            && matches!(self.blocks.get(at), Some(Block::Reply { .. }))
        {
            return at;
        }
        let at = self.blocks.end();
        self.push_block(Block::Reply {
            text: String::new(),
            reasoning: String::new(),
            running: true,
            thought: None,
            thinking: false,
        });
        self.reply = Some(at);
        at
    }

    /// The block `call_id` names, if the call it names is still running.
    ///
    /// An id can be used more than once in a session, so a finish that arrives
    /// after a second call took the same id belongs to the second block. A call
    /// that is not running is not a match: a finish for an id with nothing in
    /// flight is one that never started, and the block an earlier call with that id
    /// left behind is a finished command, not where its result belongs.
    pub(crate) fn tool(&mut self, call_id: &CallId) -> Option<usize> {
        let at = self.blocks.rposition(|block| {
            matches!(block, Block::Tool(tool)
                if &tool.call_id == call_id && tool.state == ToolState::Running)
        })?;
        self.mark(at);
        Some(at)
    }

    /// Whether a backup model answers instead of the one the owner chose.
    fn on_backup(&self) -> bool {
        self.backup.as_ref() == Some(&self.model)
    }

    /// The line that says so.
    pub(crate) fn backup_line(&self) -> Option<String> {
        let main = self.main_model.as_deref().filter(|_| self.on_backup())?;
        let names = &self.names;
        let (main, now) = (names.text(main), names.text(&self.model));
        let said = format!("{main} is not answering, using {now} as your backup for now");
        Some(crate::app::plain(&said))
    }

    /// The machine saying what it did to itself — a session started, a leftover
    /// command stopped — rather than anything the person has to act on.
    pub(crate) fn feedback(&mut self, text: impl Into<String>) {
        self.note(NoteKind::Feedback, text);
    }

    /// What became of the session's goal.
    pub(crate) fn goal(&mut self, note: GoalNote, text: impl Into<String>) {
        self.note(NoteKind::Goal(note), text);
    }

    /// A compaction is running: one note, which its outcome takes the place of.
    pub(crate) fn compaction_running(&mut self, by: Compactor, text: impl Into<String>) {
        if self.compacting.of(by).is_none() {
            let at = self.blocks.end();
            self.note(NoteKind::Compaction, text);
            *self.compacting.of(by) = Some(at);
        }
    }

    /// What a compaction came to, where the note that said it was running stood.
    pub(crate) fn compacted(&mut self, by: Compactor, text: impl Into<String>) {
        let text = text.into();
        let note = Block::Note {
            kind: NoteKind::Compaction,
            text: text.clone(),
        };
        if !self.settle_compaction(by, note) {
            self.note(NoteKind::Compaction, text);
        }
    }

    /// Why a compaction failed, where the note that said it was running stood.
    pub(crate) fn compaction_failed(&mut self, by: Compactor, message: String, hint: String) {
        if by == Compactor::Command {
            self.compaction_failure = Some(message.clone());
        }
        let warning = Block::Warning {
            message: message.clone(),
            hint: hint.clone(),
        };
        if !self.settle_compaction(by, warning) {
            self.warning(message, hint);
        }
    }

    /// Say that a compaction still running was cancelled. Says whether one was.
    pub(crate) fn compaction_cancelled(&mut self, by: Compactor) -> bool {
        let note = Block::Note {
            kind: NoteKind::Compaction,
            text: "Compaction cancelled; nothing was changed.".to_owned(),
        };
        self.settle_compaction(by, note)
    }

    /// The command that said it was compacting is over and never said how it went.
    pub(crate) fn compaction_abandoned(&mut self) {
        let note = Block::Note {
            kind: NoteKind::Compaction,
            text: "Compaction stopped before it finished.".to_owned(),
        };
        self.settle_compaction(Compactor::Command, note);
    }

    /// Put `block` where the running note stands. `false` when none is.
    fn settle_compaction(&mut self, by: Compactor, block: Block) -> bool {
        let Some(at) = self.compacting.of(by).take() else {
            return false;
        };
        self.preserve(at);
        let Some(running) = self.blocks.get_mut(at) else {
            return false;
        };
        *running = block;
        // A warning takes more rows than the note did, so what follows moves too.
        self.mark(at);
        true
    }

    /// The surface is waiting on the person, and says so in its own mark.
    pub(crate) fn question(&mut self, text: impl Into<String>) {
        self.note(NoteKind::Question, text);
    }

    /// Something to look twice at that did not stop what was asked, and the
    /// specific way to resolve it. A problem that did is [`App::failed`].
    pub(crate) fn warning(&mut self, message: impl Into<String>, hint: impl Into<String>) {
        self.push_block(Block::Warning {
            message: message.into(),
            hint: hint.into(),
        });
    }

    fn emit_warning(&mut self, warning: Warning) {
        self.warning(warning.message, warning.hint);
    }

    pub(crate) fn note(&mut self, kind: NoteKind, text: impl Into<String>) {
        self.push_block(Block::Note {
            kind,
            text: text.into(),
        });
    }

    /// A line the surface could not run, and the specific way to resolve it.
    ///
    /// Both halves are decided in one place: the failure is printed, and the turn
    /// that asked for it loses its green mark in the same call, so a failure and
    /// the turn it belongs to cannot contradict each other.
    pub(crate) fn failed(&mut self, problem: impl Into<String>, hint: impl Into<String>) {
        let line = self.last_line();
        self.unmark(line);
        self.report(problem, hint);
    }

    /// Where the last line of the person's is.
    pub(super) fn last_line(&self) -> Option<usize> {
        self.blocks
            .rposition(|block| matches!(block, Block::User { .. }))
    }

    /// Take the mark of having gone well off the line at `at`.
    pub(super) fn unmark(&mut self, at: Option<usize>) {
        if let Some(at) = at {
            self.preserve(at);
            if let Some(Block::User { ran, .. }) = self.blocks.get_mut(at) {
                *ran = false;
            }
            // The band is drawn, so the mark it was drawn with is stale: the
            // cache has to be told which block changed, or the row keeps the
            // green diamond the failure just took away.
            self.mark(at);
        }
    }

    /// A failure no turn of the person's is to blame for: a key that could do
    /// nothing, a command that could not be started. It is drawn as every failure
    /// is, and the turn above it keeps the mark it earned.
    pub(crate) fn report(&mut self, problem: impl Into<String>, hint: impl Into<String>) {
        self.push_block(Block::Failure {
            problem: problem.into(),
            hint: hint.into(),
        });
    }

    /// Keep the frozen rows of the block at `at` as they were, before it changes.
    /// Every change to a settled block that leaves the view frozen goes through
    /// here first.
    pub(super) fn preserve(&mut self, at: usize) {
        if let Some(snapshot) = &mut self.frozen {
            snapshot.preserve(self.blocks.all(), at);
        }
    }

    /// Drop the frozen transcript so the next frame rebuilds it from the blocks
    /// as they are now, keeping the reader's scroll position and unseen count.
    pub(crate) fn refresh_frozen(&mut self) {
        if self.frozen.is_some() {
            self.frozen = None;
            self.frozen_high = 0;
        }
    }
}

/// A command the person ran with `!` is the same block as one the model ran,
/// told by `person`: it starts, prints and finishes the same way, so it is
/// folded as the one it is a copy of rather than by a second set of arms.
fn as_tool_event(payload: EventPayload) -> (EventPayload, bool) {
    match payload {
        EventPayload::ShellStarted {
            shell_id,
            command,
            timeout_s,
        } => (
            EventPayload::ToolStarted {
                call_id: shell_id,
                description: command.clone(),
                command,
                timeout_s,
                shell: None,
                allowed: None,
            },
            true,
        ),
        EventPayload::Transient(TransientPayload::ShellOutput { shell_id, data }) => (
            EventPayload::Transient(TransientPayload::ToolOutput {
                call_id: shell_id,
                data,
            }),
            true,
        ),
        EventPayload::ShellFinished {
            shell_id,
            outcome:
                servo_agent_plugin_sdk::protocol::ExecOutcome {
                    exit_code,
                    signal,
                    timed_out,
                    interrupted,
                    duration_ms,
                    output_inline,
                    output_path,
                    output_bytes,
                    output_lines,
                    binary,
                    ..
                },
            ..
        } => (
            EventPayload::ToolFinished {
                call_id: shell_id,
                shell_reset: false,
                shell: servo_agent_plugin_sdk::protocol::ShellRecord::default(),
                cwd: None,
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(
                    duration_ms,
                    output_inline,
                )
                .with_exit_code(exit_code)
                .with_signal(signal)
                .with_timed_out(timed_out)
                .with_interrupted(interrupted)
                .with_output_path(output_path)
                .with_output_bytes(output_bytes)
                .with_output_lines(output_lines)
                .with_binary(binary),
                parts: Vec::new(),
                annotations: Vec::new(),
            },
            true,
        ),
        other => (other, false),
    }
}

#[cfg(test)]
mod tests;
