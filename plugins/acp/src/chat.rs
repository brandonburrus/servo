//! One conversation in the editor: which prompts wait for which turn, what is asked, and what
//! the editor was told last.
//!
//! Everything here happens in the order in which the session says it, with the chats locked.
//! What has to wait for something is a task of `agent.rs`, or runs when the answer comes.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use serde_json::value::RawValue;
use servo_agent_plugin_sdk::protocol::connection::{
    Answer, AttachmentId, CancelSlash, DropQueued, GivenServer, INVALID_REQUEST, Interrupt, Print,
    RunSlash, SendInput, Sent, SlashEnded, SlashOutcome, SlashState, State, Tell,
};
use servo_agent_plugin_sdk::protocol::{PlanFacts, QuestionReview};
use servo_agent_plugin_sdk::view::{
    Block, BlockId, BlockKind, BlockState, CommandState, FailureBlock, GrantBlock, PermissionBlock,
    QuestionBlock, SandboxBlock, TurnEndBlock, ViewQueue, ViewRemoved, ViewText,
};
use servo_agent_plugin_sdk::{
    CallId, QuestionReply, RpcError, SubmitParams, TurnId, TurnReason, WarnParams,
};
use tokio::sync::oneshot;

use crate::acp::{
    ConfigOption, FormAbout, FormAnswer, PermissionAnswer, Prompted, SessionUpdate, StopReason,
    ToolCall, ToolContent, ToolStatus, Update,
};
use crate::agent::Agent;
use crate::asking::{self, Choosing};
use crate::draw::{Drawing, Output};
use crate::menus::{self, Menus};
use crate::peer::given;
use crate::prompt::Message;
use crate::reviewing;
use crate::text;

/// How many of the turns that ended last are remembered.
const TURNS_KNOWN: usize = 64;

/// How often what a command prints is sent to an editor that takes all of it each time.
const ANEW_EVERY: Duration = Duration::from_millis(250);

type Outcome = Result<StopReason, RpcError>;

pub(crate) struct Chat {
    /// As the editor knows it, which stays when the session moves.
    pub(crate) id: String,
    /// The session, as `servo rpc` names it. Nothing while no host has it.
    pub(crate) handle: Option<String>,
    /// The folder that the editor opened it in.
    pub(crate) cwd: PathBuf,
    /// The MCP servers that the editor sent with it, for when its host is lost.
    pub(crate) servers: Option<Vec<GivenServer>>,
    /// Held by whoever opens the session again.
    pub(crate) door: Arc<tokio::sync::Mutex<()>>,
    pub(crate) menus: Menus,
    commands: Vec<SlashState>,
    title: Option<String>,
    /// How many surfaces have the session open, this one included.
    surfaces: usize,
    /// The folder that the session works in.
    works_in: Option<PathBuf>,
    options_told: Vec<ConfigOption>,
    /// Told once the session has said what it is.
    known: Vec<oneshot::Sender<()>>,

    drawing: Drawing,
    /// What the editor is told once it knows the session.
    held: Option<Vec<SessionUpdate>>,
    /// What the session said and was not looked at yet.
    unseen: VecDeque<Seen>,
    /// Whether nothing more is looked at, until what came before it is there.
    pub(crate) waits: bool,
    /// Whether a task sends what commands print.
    catching_up: bool,

    prompts: Vec<Prompt>,
    prompts_given: u64,
    /// The turns that read this editor's messages.
    own: VecDeque<TurnId>,
    /// The turns that ended before it was known which message they read.
    over: VecDeque<Over>,
    facts: HashMap<TurnId, Facts>,
    /// Shows what the turn that ended last changed, so that the next one waits for its place.
    settling: Option<tokio::task::JoinHandle<()>>,
    queue: ViewQueue,
    /// The command line of each call.
    lines: HashMap<CallId, String>,
    asked: HashMap<BlockId, Asked>,
    /// The questions that wait for another surface, since the editor has no forms.
    unasked: HashMap<BlockId, QuestionBlock>,
    /// The questions that the model does not wait for, until the turn is over.
    later: BTreeMap<BlockId, QuestionBlock>,
}

/// Something the session said of its conversation.
pub(crate) enum Seen {
    Block(Box<Block>),
    Text(ViewText),
    Removed(ViewRemoved),
    Queue(ViewQueue),
}

/// A `session/prompt` that has no answer yet.
struct Prompt {
    number: u64,
    /// As the editor names it.
    id: Value,
    /// What the owner wrote.
    typed: String,
    stage: Stage,
    cancelled: bool,
}

#[derive(PartialEq, Eq)]
enum Stage {
    /// Its images are on their way, or its session is opened again.
    Making,
    /// It runs a slash command.
    Command {
        printed: bool,
    },
    Sending,
    Sent(TurnId),
}

struct Over {
    turn: TurnId,
    outcome: Outcome,
    ran: bool,
}

/// What is known of a turn that runs.
#[derive(Default)]
struct Facts {
    /// Whether a command ran, so that files can have changed.
    ran: bool,
    failure: Option<(String, Option<String>)>,
    /// How its last reply ended.
    cut: Option<String>,
}

/// A question that the editor was given.
struct Asked {
    /// The number of the call, until the editor has answered it.
    call: Option<u64>,
    /// The entry that the question has in the chat.
    entry: Option<String>,
}

/// A message whose images are with the session.
struct Ready {
    text: String,
    typed: Option<String>,
    attachments: Vec<AttachmentId>,
}

impl Chat {
    pub(crate) fn new(id: String, cwd: PathBuf, output: Output) -> Self {
        Self {
            id,
            handle: None,
            cwd,
            servers: None,
            door: Arc::default(),
            menus: Menus::default(),
            commands: Vec::new(),
            title: None,
            surfaces: 1,
            works_in: None,
            options_told: Vec::new(),
            known: Vec::new(),
            drawing: Drawing::new(output),
            held: None,
            unseen: VecDeque::new(),
            waits: true,
            catching_up: false,
            prompts: Vec::new(),
            prompts_given: 0,
            own: VecDeque::new(),
            over: VecDeque::new(),
            facts: HashMap::new(),
            settling: None,
            queue: ViewQueue::default(),
            lines: HashMap::new(),
            asked: HashMap::new(),
            unasked: HashMap::new(),
            later: BTreeMap::new(),
        }
    }

    // ---- What the editor is told ----

    /// Keep what there is to tell until [`announce`](Self::announce).
    pub(crate) fn hold(&mut self) {
        self.held = Some(Vec::new());
    }

    /// The editor knows the session from here on.
    pub(crate) fn announce(&mut self, agent: &Agent) {
        let held = self.held.take().unwrap_or_default();
        self.emit(agent, held);
        // What an editor hears of a session that it does not know yet is lost.
        let commands = menus::commands(&self.commands);
        let title = self.title.clone();
        let mut told = vec![SessionUpdate::AvailableCommandsUpdate {
            available_commands: commands,
        }];
        told.extend(title.map(|title| SessionUpdate::SessionInfoUpdate { title }));
        self.emit(agent, told);
        self.tell_options(agent);
    }

    pub(crate) fn emit(&mut self, agent: &Agent, updates: Vec<SessionUpdate>) {
        if let Some(held) = &mut self.held {
            return held.extend(updates);
        }
        for update in updates {
            let session_id = &self.id;
            agent
                .editor
                .tell("session/update", &Update { session_id, update });
        }
    }

    /// Say a line of Markdown that is not part of the conversation.
    pub(crate) fn line(&mut self, agent: &Agent, markdown: &str) {
        let said = self.drawing.line(markdown);
        self.emit(agent, said);
    }

    /// The menus, which the answer has that this is for.
    pub(crate) fn options(&mut self) -> Vec<ConfigOption> {
        self.options_told = self.menus.options();
        self.options_told.clone()
    }

    pub(crate) fn tell_options(&mut self, agent: &Agent) {
        if self.held.is_some() || self.menus.options() == self.options_told {
            return;
        }
        let config_options = self.options();
        self.emit(
            agent,
            vec![SessionUpdate::ConfigOptionUpdate { config_options }],
        );
    }

    /// Say when the session has said what it is.
    pub(crate) fn once_known(&mut self) -> oneshot::Receiver<()> {
        let (known, knows) = oneshot::channel();
        if self.menus.model.is_none() {
            self.known.push(known);
        }
        knows
    }

    /// Name the folder that the session works in, when that is not the editor's.
    pub(crate) fn name_folder(&mut self, agent: &Agent) {
        let Some(works_in) = self.works_in.clone() else {
            return;
        };
        let whole = |path: &PathBuf| path.canonicalize().unwrap_or_else(|_| path.clone());
        if whole(&works_in) != whole(&self.cwd) {
            let folder = text::code(&text::short(&works_in));
            self.line(agent, &format!("This session works in {folder}."));
        }
    }

    // ---- What the session says ----

    /// Take in what the session of this chat tells.
    pub(crate) fn told(&mut self, agent: &Arc<Agent>, method: &str, params: &RawValue) {
        // One that cannot be read is of a newer Servo, and says nothing this one could show.
        let seen = match method {
            Block::METHOD => given(params).map(Seen::Block),
            ViewText::METHOD => given(params).map(Seen::Text),
            ViewRemoved::METHOD => given(params).map(Seen::Removed),
            ViewQueue::METHOD => given(params).map(Seen::Queue),
            _ => return self.around(agent, method, params),
        };
        if let Ok(seen) = seen {
            self.unseen.push_back(seen);
            self.look(agent);
        }
    }

    /// Take in what is not about the conversation itself.
    fn around(&mut self, agent: &Arc<Agent>, method: &str, params: &RawValue) {
        match method {
            State::METHOD => {
                if let Ok(state) = given(params) {
                    self.state(agent, state);
                }
            }
            Print::METHOD => {
                if let Ok(print) = given::<Print>(params) {
                    let said = match print.notice {
                        Some(_) => text::plain(&print.text),
                        None => print.text,
                    };
                    self.says(agent, &said);
                }
            }
            PlanFacts::METHOD => {
                if let Ok(plan) = given::<PlanFacts>(params) {
                    self.plan(agent, &plan);
                }
            }
            WarnParams::METHOD => {
                if let Ok(warned) = given::<WarnParams>(params) {
                    let said = text::with_hint(&warned.message, Some(&warned.hint));
                    self.says(agent, &text::plain(&said));
                }
            }
            SubmitParams::METHOD => {
                if let Ok(submitted) = given::<SubmitParams>(params) {
                    self.submitted(agent, submitted.text);
                }
            }
            _ => {}
        }
    }

    /// Show how the plan stands.
    pub(crate) fn plan(&mut self, agent: &Agent, plan: &PlanFacts) {
        self.emit(agent, vec![reviewing::entries(plan)]);
    }

    /// Say what a command has to say.
    fn says(&mut self, agent: &Agent, markdown: &str) {
        for prompt in &mut self.prompts {
            if let Stage::Command { printed } = &mut prompt.stage {
                *printed = true;
            }
        }
        self.line(agent, markdown);
    }

    fn state(&mut self, agent: &Arc<Agent>, state: State) {
        if let Some(session) = state.session {
            self.works_in = session.cwd;
            if let Some(title) = session.title
                && self.title.as_ref() != Some(&title)
            {
                self.title = Some(title.clone());
                self.emit(agent, vec![SessionUpdate::SessionInfoUpdate { title }]);
            }
        }
        if let Some(model) = state.model {
            self.menus.model = Some(model);
        }
        if let Some(permissions) = state.permissions {
            self.menus.mode = Some(permissions.mode);
        }
        self.tell_options(agent);
        if let Some(commands) = state.commands
            && self.commands != commands
        {
            let before = menus::commands(&self.commands);
            self.commands = commands;
            let available_commands = menus::commands(&self.commands);
            if before != available_commands {
                self.emit(
                    agent,
                    vec![SessionUpdate::AvailableCommandsUpdate { available_commands }],
                );
            }
        }
        if let Some(surfaces) = state.surfaces {
            self.surfaces = surfaces;
            if self.is_alone() {
                for asked in std::mem::take(&mut self.unasked).into_values() {
                    self.unavailable(agent, &asked);
                }
            }
        }
        if self.menus.model.is_some() {
            for known in self.known.drain(..) {
                let _ = known.send(());
            }
        }
    }

    // ---- The conversation ----

    /// Look at what the session said, as far as it can be understood now.
    pub(crate) fn look(&mut self, agent: &Arc<Agent>) {
        while !self.waits
            && let Some(seen) = self.unseen.pop_front()
        {
            if self.is_puzzling(&seen) {
                return self.unseen.push_front(seen);
            }
            self.see(agent, seen);
        }
        if self.drawing.is_behind() && !self.catching_up {
            self.catching_up = true;
            let (agent, id) = (Arc::clone(agent), self.id.clone());
            tokio::spawn(async move {
                tokio::time::sleep(ANEW_EVERY).await;
                agent.with(&id, |chat| {
                    chat.catching_up = false;
                    let said = chat.drawing.catch_up();
                    chat.emit(&agent, said);
                });
            });
        }
    }

    /// Whether it is a message that can be this editor's own, which it shows already. That is
    /// known once the session has said which turn reads what is being sent.
    fn is_puzzling(&self, seen: &Seen) -> bool {
        let Seen::Block(block) = seen else {
            return false;
        };
        matches!(block.kind, BlockKind::User(_))
            && !self.is_own(block.turn.as_ref())
            && self.prompts.iter().any(|it| it.stage == Stage::Sending)
    }

    fn is_own(&self, turn: Option<&TurnId>) -> bool {
        turn.is_some_and(|turn| self.own.contains(turn))
    }

    fn see(&mut self, agent: &Arc<Agent>, seen: Seen) {
        match seen {
            // It is said again with the turn that reads it, and that says whose it is.
            Seen::Block(block)
                if block.turn.is_none() && matches!(block.kind, BlockKind::User(_)) => {}
            Seen::Block(block) => self.block(agent, &block),
            Seen::Text(more) => {
                let said = self.drawing.more(&more);
                self.emit(agent, said);
            }
            Seen::Removed(removed) => {
                let said = self.drawing.removed(removed.id);
                self.emit(agent, said);
                self.withdraw(agent, removed.id);
            }
            Seen::Queue(queue) => self.queued(agent, queue),
        }
    }

    /// Show the blocks of a page that the editor does not have, `whole` or only those that are
    /// not over.
    pub(crate) fn show(&mut self, agent: &Arc<Agent>, blocks: &[Block], whole: bool) {
        for block in blocks {
            if whole || block.state == BlockState::Live {
                self.block(agent, block);
            } else {
                self.drawing.pass_over(block);
            }
        }
    }

    /// Take the queue as it is, and look at what came after it.
    pub(crate) fn go_on(&mut self, agent: &Arc<Agent>, queue: ViewQueue) {
        self.queue = queue;
        self.waits = false;
        self.look(agent);
    }

    /// The session goes on as another, which has blocks of its own.
    pub(crate) fn start_over(&mut self, output: Output) {
        self.drawing = Drawing::new(output);
        self.waits = true;
        self.unseen.clear();
        self.asked.clear();
        self.unasked.clear();
        self.later.clear();
    }

    fn block(&mut self, agent: &Arc<Agent>, block: &Block) {
        let own = self.is_own(block.turn.as_ref());
        let is_live = block.state == BlockState::Live;
        match &block.kind {
            BlockKind::User(user) if own && !user.steered => return self.drawing.pass_over(block),
            BlockKind::Reply(reply) => {
                if let Some(facts) = self.facts(block) {
                    facts.cut.clone_from(&reply.cut);
                }
            }
            BlockKind::Command(command) => {
                if !matches!(
                    command.ran,
                    CommandState::Writing | CommandState::Waiting | CommandState::Refused
                ) && let Some(facts) = self.facts(block)
                {
                    facts.ran = true;
                }
                match &command.call_id {
                    Some(id) if is_live => {
                        self.lines.insert(id.clone(), command.command.clone());
                    }
                    Some(id) => drop(self.lines.remove(id)),
                    None => {}
                }
            }
            BlockKind::Failure(FailureBlock { hint, .. }) => {
                let failure = Some((block.text.clone(), hint.clone()));
                if let Some(facts) = self.facts(block) {
                    facts.failure = failure;
                }
                // It is what the prompt is answered with, unless the turn goes on after it.
                if own {
                    return self.drawing.pass_over(block);
                }
            }
            BlockKind::Question(asked) if is_live => return self.question(agent, block.id, asked),
            BlockKind::Permission(asked) if is_live => {
                return self.permission(agent, block.id, asked);
            }
            BlockKind::Sandbox(asked) if is_live => return self.sandbox(agent, block.id, asked),
            BlockKind::Grant(asked) if is_live => return self.grant(agent, block.id, asked),
            BlockKind::Question(_)
            | BlockKind::Permission(_)
            | BlockKind::Sandbox(_)
            | BlockKind::Grant(_) => {
                return self.withdraw(agent, block.id);
            }
            BlockKind::TurnEnd(end) => return self.turn_ended(agent, block, end),
            _ => {}
        }
        let said = self.drawing.block(block);
        self.emit(agent, said);
    }

    fn facts(&mut self, block: &Block) -> Option<&mut Facts> {
        let turn = block.turn.clone()?;
        Some(self.facts.entry(turn).or_default())
    }

    fn turn_ended(&mut self, agent: &Arc<Agent>, block: &Block, end: &TurnEndBlock) {
        let Some(turn) = block.turn.clone() else {
            return;
        };
        let facts = self.facts.remove(&turn).unwrap_or_default();
        let own = self.is_own(Some(&turn));
        let mut line = None;
        let outcome = match end.reason {
            TurnReason::Interrupted => Ok(StopReason::Cancelled),
            TurnReason::Error => {
                let (message, hint) = facts
                    .failure
                    .clone()
                    .unwrap_or_else(|| ("The turn failed.".to_owned(), None));
                let message = text::with_hint(&message, hint.as_deref());
                Err(RpcError::with_code(crate::acp::INTERNAL, message))
            }
            // No turn read the message, so it is as if it was never sent.
            TurnReason::Stopped if end.messages.is_empty() => Err(RpcError::with_code(
                crate::acp::INTERNAL,
                block.text.clone(),
            )),
            TurnReason::Completed => match facts.cut.as_deref() {
                Some("length") => Ok(StopReason::MaxTokens),
                Some("interrupted") | None => Ok(StopReason::EndTurn),
                Some(why) => {
                    line = Some(format!(
                        "The model did not finish this reply ({}).",
                        text::code(why)
                    ));
                    Ok(StopReason::EndTurn)
                }
            },
            _ => Ok(StopReason::EndTurn),
        };
        if own
            && end.reason != TurnReason::Error
            && let Some((message, hint)) = &facts.failure
        {
            let said = text::with_hint(message, hint.as_deref());
            self.line(agent, &text::plain(&said));
        }
        if let Some(line) = line {
            self.line(agent, &line);
        }
        match own && outcome.is_err() {
            true => self.drawing.pass_over(block),
            false => {
                let said = self.drawing.block(block);
                self.emit(agent, said);
            }
        }
        self.ask_later(agent);
        let (ready, others): (Vec<_>, _) = std::mem::take(&mut self.prompts)
            .into_iter()
            .partition(|prompt| matches!(&prompt.stage, Stage::Sent(read) if *read == turn));
        self.prompts = others;
        if self.prompts.iter().any(|it| it.stage == Stage::Sending) {
            remember(
                &mut self.over,
                Over {
                    turn: turn.clone(),
                    outcome: outcome.clone(),
                    ran: facts.ran,
                },
            );
            // The message is known to be this turn's only once the session says so.
            if ready.is_empty() {
                return;
            }
        }
        self.settle(agent, turn, ready, outcome, facts.ran);
    }

    /// Show what `turn` changed, and answer the prompts that it read.
    fn settle(
        &mut self,
        agent: &Arc<Agent>,
        turn: TurnId,
        prompts: Vec<Prompt>,
        outcome: Outcome,
        ran: bool,
    ) {
        let answers = prompts
            .into_iter()
            .map(|prompt| match prompt.cancelled {
                true => (prompt.id, Ok(StopReason::Cancelled)),
                false => (prompt.id, outcome.clone()),
            })
            .collect();
        let work = Arc::clone(agent).after_turn(self.id.clone(), turn, ran, answers);
        let before = self.settling.take();
        self.settling = Some(tokio::spawn(async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            work.await;
        }));
    }

    /// Put an entry of its own into the chat.
    pub(crate) fn entry(&mut self, agent: &Agent, call: ToolCall) {
        self.drawing.interrupted();
        self.emit(agent, vec![SessionUpdate::ToolCall(call)]);
    }

    // ---- The owner's messages ----

    /// Take in the prompt that call `id` of the editor is, and give it a number.
    pub(crate) fn prompted(&mut self, id: Value, typed: String) -> u64 {
        self.prompts_given += 1;
        self.prompts.push(Prompt {
            number: self.prompts_given,
            id,
            typed,
            stage: Stage::Making,
            cancelled: false,
        });
        self.prompts_given
    }

    fn prompt(&mut self, number: u64) -> Option<&mut Prompt> {
        let mut prompts = self.prompts.iter_mut();
        prompts.find(|prompt| prompt.number == number)
    }

    /// Send `message`, or run the command that it is.
    pub(crate) fn begin(
        &mut self,
        agent: &Arc<Agent>,
        number: u64,
        message: Message,
        attachments: Vec<AttachmentId>,
    ) {
        // It can have been taken back while its session was opened again.
        if self.prompt(number).is_some_and(|prompt| prompt.cancelled) {
            return self.finish(agent, number, Ok(StopReason::Cancelled));
        }
        let command = match message.is_plain {
            true => self.command_in(&message.text),
            false => None,
        };
        match command {
            Some(Ok(command)) => self.run(agent, number, &command),
            Some(Err(name)) => {
                self.line(agent, &only_in_a_terminal(&format!("/{name}")));
                self.finish(agent, number, Ok(StopReason::EndTurn));
            }
            None => {
                let ready = Ready {
                    text: message.text,
                    typed: message.typed,
                    attachments,
                };
                self.send(agent, number, ready);
            }
        }
    }

    /// The command that `text` runs, unless that takes a screen.
    fn command_in(&self, text: &str) -> Option<Result<RunSlash, String>> {
        let (command, args) = menus::command_in(text, &self.commands)?;
        Some(match command.opens {
            true => Err(command.doc.name.clone()),
            false => Ok(RunSlash::new(command.doc.name.clone(), args)),
        })
    }

    fn send(&mut self, agent: &Arc<Agent>, number: u64, ready: Ready) {
        let handle = self.handle.clone();
        let Some(prompt) = self.prompt(number) else {
            return;
        };
        if prompt.cancelled {
            return self.finish(agent, number, Ok(StopReason::Cancelled));
        }
        let Some(handle) = handle else {
            return self.finish(agent, number, Err(ended()));
        };
        prompt.stage = Stage::Sending;
        let message = SendInput::new(ready.text)
            .with_attachments(ready.attachments)
            .with_typed(ready.typed);
        let id = self.id.clone();
        agent.call_in(&handle, &message, move |agent, sent| {
            agent.with(&id, |chat| chat.sent(agent, number, sent));
        });
    }

    fn sent(&mut self, agent: &Arc<Agent>, number: u64, sent: Result<Sent, RpcError>) {
        match sent {
            Err(error) => self.finish(agent, number, Err(error)),
            Ok(Sent { turn_id, .. }) => {
                remember(&mut self.own, turn_id.clone());
                if let Some(prompt) = self.prompt(number) {
                    prompt.stage = Stage::Sent(turn_id.clone());
                }
                let over = self.over.iter().position(|over| over.turn == turn_id);
                if let Some(over) = over.and_then(|at| self.over.remove(at)) {
                    let at = self.prompts.iter().position(|it| it.number == number);
                    let prompt = at.map(|at| self.prompts.remove(at));
                    let prompts = prompt.into_iter().collect();
                    self.settle(agent, turn_id, prompts, over.outcome, over.ran);
                } else if self.prompt(number).is_some_and(|prompt| prompt.cancelled) {
                    self.take_back(agent);
                }
            }
        }
        self.look(agent);
    }

    fn run(&mut self, agent: &Arc<Agent>, number: u64, command: &RunSlash) {
        let handle = self.handle.clone();
        let Some(prompt) = self.prompt(number) else {
            return;
        };
        let Some(handle) = handle else {
            return self.finish(agent, number, Err(ended()));
        };
        prompt.stage = Stage::Command { printed: false };
        let id = self.id.clone();
        agent.call_in(&handle, command, move |agent, ran| {
            agent.with(&id, |chat| chat.ran(agent, number, ran));
        });
    }

    /// The command that runs asked for a page or a list, which it does not get.
    pub(crate) fn has_no_screen(&mut self, agent: &Agent) {
        let mut prompts = self.prompts.iter_mut();
        let asked = prompts.find_map(|prompt| match &mut prompt.stage {
            Stage::Command { printed } if !*printed => {
                *printed = true;
                Some(prompt.typed.trim().to_owned())
            }
            _ => None,
        });
        if let Some(typed) = asked {
            self.line(agent, &only_in_a_terminal(&typed));
        }
    }

    /// A command is over. The prompt goes on when it sent a message.
    fn ran(&mut self, agent: &Arc<Agent>, number: u64, ran: Result<SlashEnded, RpcError>) {
        let Some(Prompt {
            stage: Stage::Command { printed },
            ..
        }) = self.prompt(number)
        else {
            return;
        };
        let printed = *printed;
        let outcome = match ran {
            Ok(ended) if ended.outcome == SlashOutcome::Cancelled => StopReason::Cancelled,
            Ok(ended) => {
                if ended.done && !printed {
                    self.line(agent, "Done.");
                }
                StopReason::EndTurn
            }
            Err(error) => {
                let error = text::for_editor(&error);
                self.line(agent, &text::plain(&error.message));
                StopReason::EndTurn
            }
        };
        self.finish(agent, number, Ok(outcome));
    }

    /// A command sends `text` as the message of the prompt that ran it.
    fn submitted(&mut self, agent: &Arc<Agent>, text: String) {
        let mut prompts = self.prompts.iter();
        let ran = prompts.find(|prompt| matches!(prompt.stage, Stage::Command { .. }));
        let Some(prompt) = ran else {
            return;
        };
        let typed = Some(prompt.typed.clone()).filter(|typed| *typed != text);
        let ready = Ready {
            text,
            typed,
            attachments: Vec::new(),
        };
        self.send(agent, prompt.number, ready);
    }

    /// Answer a prompt that no turn has read.
    pub(crate) fn finish(&mut self, agent: &Agent, number: u64, outcome: Outcome) {
        let Some(at) = self.prompts.iter().position(|it| it.number == number) else {
            return;
        };
        let prompt = self.prompts.remove(at);
        let outcome = match prompt.cancelled {
            true => Ok(StopReason::Cancelled),
            false => outcome,
        };
        answer(agent, &prompt.id, outcome);
    }

    /// Answer every prompt that waits with `outcome`.
    pub(crate) fn finish_all(&mut self, agent: &Agent, outcome: &Outcome) {
        let numbers: Vec<u64> = self.prompts.iter().map(|it| it.number).collect();
        for number in numbers {
            self.finish(agent, number, outcome.clone());
        }
    }

    fn queued(&mut self, agent: &Arc<Agent>, queue: ViewQueue) {
        let before = std::mem::replace(&mut self.queue, queue);
        // One that waits for a person to send it is read by no turn that this editor knows.
        let unsent = self.queue.unsent.iter().map(|unsent| &unsent.id);
        let gone: HashSet<_> = self.queue.withdrawn.iter().chain(unsent).collect();
        let turns: Vec<TurnId> = before
            .queue
            .into_iter()
            .filter(|queued| !queued.steering && gone.contains(&queued.id))
            .map(|queued| queued.turn_id)
            .collect();
        let taken: Vec<u64> = self
            .prompts
            .iter()
            .filter(|prompt| matches!(&prompt.stage, Stage::Sent(turn) if turns.contains(turn)))
            .map(|prompt| prompt.number)
            .collect();
        for number in taken {
            self.finish(agent, number, Ok(StopReason::Cancelled));
        }
    }

    // ---- Stopping ----

    /// Stop what goes on and take back what waits. The prompts are answered as it stops.
    pub(crate) fn cancel(&mut self, agent: &Arc<Agent>) {
        for prompt in &mut self.prompts {
            prompt.cancelled = true;
        }
        self.take_back(agent);
    }

    /// [`cancel`](Self::cancel) for the editor's call `id`. Whether that is a prompt.
    pub(crate) fn cancel_prompt(&mut self, agent: &Arc<Agent>, id: &Value) -> bool {
        let mut prompts = self.prompts.iter_mut();
        let Some(prompt) = prompts.find(|prompt| prompt.id == *id) else {
            return false;
        };
        prompt.cancelled = true;
        self.take_back(agent);
        true
    }

    fn take_back(&mut self, agent: &Arc<Agent>) {
        let Some(handle) = self.handle.clone() else {
            return;
        };
        let cancelled: Vec<&Prompt> = self.prompts.iter().filter(|it| it.cancelled).collect();
        let mut waiting = 0;
        for prompt in &cancelled {
            let Stage::Sent(turn) = &prompt.stage else {
                continue;
            };
            let mut queued = self.queue.queue.iter();
            let Some(queued) = queued.find(|it| it.turn_id == *turn && !it.steering) else {
                continue;
            };
            waiting += 1;
            let session = handle.clone();
            let dropped = DropQueued::new(queued.id.clone());
            agent.call_in(&handle, &dropped, move |agent, dropped| {
                // A turn has begun to read it meanwhile.
                if dropped.is_err() {
                    interrupt(agent, &session);
                }
            });
        }
        let runs = |prompt: &&&Prompt| matches!(prompt.stage, Stage::Command { .. });
        if cancelled.iter().any(|prompt| runs(&prompt)) {
            agent.call_in(&handle, &CancelSlash::default(), |_, _| {});
        }
        // With one message taken back by itself, the turn before it is to go on.
        if waiting < cancelled.len() || cancelled.len() == self.prompts.len() {
            interrupt(agent, &handle);
        }
    }

    // ---- Questions ----

    /// Whether nobody but this editor could answer.
    fn is_alone(&self) -> bool {
        self.surfaces <= 1
    }

    fn question(&mut self, agent: &Arc<Agent>, block: BlockId, asked: &QuestionBlock) {
        if self.asked.contains_key(&block)
            || self.unasked.contains_key(&block)
            || self.later.contains_key(&block)
        {
            return;
        }
        if asked.later && agent.has_forms() {
            self.later.insert(block, asked.clone());
            let line = asking::waits(asked);
            return self.line(agent, &line);
        }
        self.ask(agent, block, asked);
    }

    /// Ask what waited for the end of the turn.
    fn ask_later(&mut self, agent: &Arc<Agent>) {
        for (block, asked) in std::mem::take(&mut self.later) {
            self.ask(agent, block, &asked);
        }
    }

    fn ask(&mut self, agent: &Arc<Agent>, block: BlockId, asked: &QuestionBlock) {
        let review = asked.page.as_ref().and_then(|page| page.review.as_ref());
        if let Some((review, whole)) =
            review.and_then(|review| Some((review, reviewing::whole(review)?)))
        {
            self.line(agent, &whole);
            return self.review(agent, block, asked, review, false);
        }
        // Its choices count only after the owner has read a page to its end, which nothing here
        // could tell. So it waits for a surface with pages.
        if asked.page.is_some() {
            let kept = Asked {
                call: None,
                entry: None,
            };
            self.asked.insert(block, kept);
            let line = asking::elsewhere(asked, &self.id);
            return self.line(agent, &line);
        }
        // An editor shows and may keep what is typed in a form.
        if !agent.has_forms() || asked.look.secret {
            match self.is_alone() {
                true => {
                    self.unavailable(agent, asked);
                    let kept = Asked {
                        call: None,
                        entry: None,
                    };
                    self.asked.insert(block, kept);
                }
                false => drop(self.unasked.insert(block, asked.clone())),
            }
            return;
        }
        if let Some(previews) = asking::previews(asked) {
            self.line(agent, &previews);
        }
        let (id, about) = (self.id.clone(), asked.clone());
        let form = asking::question(asked);
        let session = FormAbout::Session {
            session_id: self.id.clone(),
        };
        let call = agent.elicit(session, form, move |agent, answer| {
            agent.with(&id, |chat| {
                chat.answered(block);
                match answer {
                    // It was only closed, so it waits on.
                    Ok(FormAnswer::Other) if about.later => {
                        chat.asked.remove(&block);
                        chat.later.insert(block, about);
                    }
                    Ok(answer) => {
                        let reply = asking::replied(&about, Some(answer));
                        chat.reply(agent, &about, reply);
                    }
                    // It could not show the form after all.
                    Err(_) if chat.is_alone() => chat.unavailable(agent, &about),
                    Err(_) => drop(chat.unasked.insert(block, about)),
                }
            });
        });
        self.asked.insert(
            block,
            Asked {
                call: Some(call),
                entry: None,
            },
        );
    }

    /// Ask what to do with the plan that stands in the chat.
    fn review(
        &mut self,
        agent: &Arc<Agent>,
        block: BlockId,
        asked: &QuestionBlock,
        review: &QuestionReview,
        wants: bool,
    ) {
        let question_id = asked.question_id.clone();
        if !agent.has_forms() {
            let question = reviewing::choosing(&asked.question, review);
            let review = review.clone();
            return self.choose(agent, block, question, move |chosen| Answer::Question {
                question_id,
                reply: QuestionReply::Reviewed(reviewing::chosen(&review, chosen)),
            });
        }
        let form = reviewing::form(&asked.question, review, wants);
        let session = FormAbout::Session {
            session_id: self.id.clone(),
        };
        let (id, about, mut review) = (self.id.clone(), asked.clone(), review.clone());
        let call = agent.elicit(session, form, move |agent, answer| {
            agent.with(&id, |chat| {
                chat.answered(block);
                match answer.map(|answer| reviewing::replied(&review, answer)) {
                    Ok(Ok(reply)) => {
                        if reply.answer.is_none() {
                            chat.line(agent, reviewing::WAITS);
                        }
                        chat.reply(agent, &about, QuestionReply::Reviewed(reply));
                    }
                    // It needs notes, so it is asked once more, unless somebody else answered.
                    Ok(Err(later)) if chat.asked.contains_key(&block) => {
                        review.notes = later.notes;
                        chat.review(agent, block, &about, &review, true);
                    }
                    Ok(Err(_)) => {}
                    Err(_) if chat.is_alone() => chat.unavailable(agent, &about),
                    Err(_) => drop(chat.unasked.insert(block, about)),
                }
            });
        });
        let kept = Asked {
            call: Some(call),
            entry: None,
        };
        self.asked.insert(block, kept);
    }

    fn unavailable(&self, agent: &Arc<Agent>, asked: &QuestionBlock) {
        self.reply(agent, asked, QuestionReply::Unavailable);
    }

    fn reply(&self, agent: &Arc<Agent>, asked: &QuestionBlock, reply: QuestionReply) {
        let question_id = asked.question_id.clone();
        self.answer(agent, &Answer::Question { question_id, reply });
    }

    fn answer(&self, agent: &Arc<Agent>, answer: &Answer) {
        if let Some(handle) = &self.handle {
            // One that comes too late is refused, which is how it should be.
            agent.call_in(handle, answer, |_, _| {});
        }
    }

    fn permission(&mut self, agent: &Arc<Agent>, block: BlockId, asked: &PermissionBlock) {
        let about = asked.clone();
        self.choose(agent, block, asking::permission(asked), move |chosen| {
            Answer::Permission {
                permission_id: about.permission_id.clone(),
                answer: asking::permitted(&about, chosen),
            }
        });
    }

    fn sandbox(&mut self, agent: &Arc<Agent>, block: BlockId, asked: &SandboxBlock) {
        let line = self.lines.get(&asked.call_id).map(String::as_str);
        let question = asking::sandbox(asked, line);
        let approval_id = asked.approval_id.clone();
        self.choose(agent, block, question, move |chosen| Answer::Approval {
            approval_id,
            decision: asking::approved(chosen),
        });
    }

    fn grant(&mut self, agent: &Arc<Agent>, block: BlockId, asked: &GrantBlock) {
        let grant_id = asked.grant_id.clone();
        self.choose(agent, block, asking::granting(asked), move |chosen| {
            Answer::Grant {
                grant_id,
                decision: asking::granted(chosen),
            }
        });
    }

    /// Have the editor put `question`, and answer the session with what `reply` makes of it.
    fn choose(
        &mut self,
        agent: &Arc<Agent>,
        block: BlockId,
        question: Choosing,
        reply: impl FnOnce(&str) -> Answer + Send + 'static,
    ) {
        if self.asked.contains_key(&block) {
            return;
        }
        let entry = format!("ask-{block}");
        let offered = question.choices.clone();
        let id = self.id.clone();
        self.drawing.interrupted();
        let call = agent.request_permission(&self.id, &entry, question, move |agent, answer| {
            agent.with(&id, |chat| {
                let outcome = answer.ok().map(|answer: PermissionAnswer| answer.outcome);
                let chosen = asking::chosen(outcome, &offered);
                chat.close_entry(agent, block, !asking::is_no(chosen));
                chat.answer(agent, &reply(chosen));
                chat.answered(block);
            });
        });
        self.asked.insert(
            block,
            Asked {
                call: Some(call),
                entry: Some(entry),
            },
        );
    }

    fn answered(&mut self, block: BlockId) {
        if let Some(asked) = self.asked.get_mut(&block) {
            asked.call = None;
        }
    }

    fn close_entry(&mut self, agent: &Agent, block: BlockId, allowed: bool) {
        let asked = self.asked.get_mut(&block);
        if let Some(entry) = asked.and_then(|asked| asked.entry.take()) {
            let status = match allowed {
                true => ToolStatus::Completed,
                false => ToolStatus::Failed,
            };
            let update = SessionUpdate::ToolCallUpdate(ToolCall {
                tool_call_id: entry,
                status: Some(status),
                ..ToolCall::default()
            });
            self.emit(agent, vec![update]);
        }
    }

    /// The question of `block` is settled, so the editor need not ask it any longer.
    fn withdraw(&mut self, agent: &Agent, block: BlockId) {
        self.unasked.remove(&block);
        self.later.remove(&block);
        let Some(asked) = self.asked.remove(&block) else {
            return;
        };
        if !asked.call.is_some_and(|call| agent.withdraw(call)) {
            return;
        }
        if let Some(entry) = asked.entry {
            let update = SessionUpdate::ToolCallUpdate(ToolCall {
                tool_call_id: entry,
                status: Some(ToolStatus::Completed),
                content: Some(vec![ToolContent::text("This was settled elsewhere.")]),
                ..ToolCall::default()
            });
            self.emit(agent, vec![update]);
        }
    }

    // ---- The end ----

    /// No host has the session any more. The next prompt opens it again.
    pub(crate) fn lost(&mut self, agent: &Agent, problem: RpcError) {
        self.handle = None;
        self.waits = true;
        self.unseen.clear();
        self.over.clear();
        self.queue = ViewQueue::default();
        self.unasked.clear();
        self.later.clear();
        let blocks: Vec<BlockId> = self.asked.keys().copied().collect();
        for block in blocks {
            self.withdraw(agent, block);
        }
        // One that is still being made is what the session is opened again for.
        let numbers: Vec<u64> = self
            .prompts
            .iter()
            .filter(|prompt| prompt.stage != Stage::Making)
            .map(|prompt| prompt.number)
            .collect();
        for number in numbers {
            self.finish(agent, number, Err(problem.clone()));
        }
    }

    /// Whether a command of this editor runs, so that a question of it is the owner's here.
    pub(crate) fn runs_a_command(&self) -> bool {
        let mut prompts = self.prompts.iter();
        prompts.any(|prompt| matches!(prompt.stage, Stage::Command { .. }))
    }
}

/// What is said of `typed`, a slash command that an editor has no place for.
fn only_in_a_terminal(typed: &str) -> String {
    let typed = text::code(typed);
    format!("{typed} doesn't work in an editor. Use it in Servo in a terminal.")
}

/// Answer the prompt that the editor calls `id`.
pub(crate) fn answer(agent: &Agent, id: &Value, outcome: Outcome) {
    let answer = outcome.map(|stop_reason| Prompted { stop_reason });
    let answer = answer.map_err(|error| text::for_editor(&error));
    agent.editor.answer(id, answer);
}

fn interrupt(agent: &Arc<Agent>, handle: &str) {
    agent.call_in(handle, &Interrupt::default(), |_, _| {});
}

fn ended() -> RpcError {
    RpcError::with_code(INVALID_REQUEST, "The session has ended.")
}

fn remember<T>(kept: &mut VecDeque<T>, new: T) {
    if kept.len() >= TURNS_KNOWN {
        kept.pop_front();
    }
    kept.push_back(new);
}
