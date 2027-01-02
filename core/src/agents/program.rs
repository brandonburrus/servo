//! An agent that is another program: the owner's own Claude Code or Codex.
//!
//! The program runs its own loop with its own tools, outside the sandbox and the permission
//! rules, so the owner says once for each project whether it may. After that it is an agent
//! as any other: it has a number and a slot, it is told things and stopped, and its answer
//! arrives by itself. What it asks about while it works goes to the owner, and what it
//! reports is kept in a file beside the log of the session that started it.

mod log;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use servo_agent_plugin_sdk::{
    AgentProgram, AgentState, AgentWorkspace, ChildSpec, CommittedPayload, ContentPart, Error,
    Event, Executor as _, PermissionCause, PermissionItem, PermissionVerdict, ProgramLaunch,
    ProgramNews, ProgramPlace, ProgramQuestion, ProgramStep, ProgramVersion, ProgramWants,
    QuestionReply, QuestionRequest, Result, Signal, SpawnSpec, Stdin, TurnReason,
};
use tokio::io::{AsyncBufRead, AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, DropGuard};

pub(super) use log::Known;
use log::Log;

use super::{Agent, Ending, Work, listed, stopped, uncommitted_words};
use crate::child::{ChildRequest, Lineage, Place, ProgramFound, ProgramOpen};
use crate::events::Fanout;
use crate::exec::LocalExecutor;
use crate::outside::fenced;
use crate::permissions::{Examined, Surroundings};
use crate::sealed::Sealed;
use crate::session::{Asked, Gate, Settled, Subject, checkout_of};
use crate::socket::{bind_private, same_user, socket_path};
use crate::store::BesideLog;
use crate::supervisor::Supervisor;
use crate::tree::Turnstile;

/// The longest line of a program that is read. One can hold a picture.
const LINE_MAX: usize = 64 * 1024 * 1024;

/// How much of the end of what a program says on its standard error is kept.
const ERRORS_KEPT: usize = 4 * 1024;

/// How long a program has to stop what it does once it was told so in its own protocol.
const HUSH: Duration = Duration::from_secs(2);

/// How long it has to end by itself after its input closed, or after a signal.
const END: Duration = Duration::from_secs(5);

/// How long the last words of one that ended are waited for.
const LAST_WORDS: Duration = Duration::from_millis(500);

/// How many lines may wait to be read before the program has to.
const HEARD: usize = 256;

const IN_WORKTREE: &str = "Use it in a worktree of its own";
const IN_FOLDER: &str = "Use it in this folder";
const NO: &str = "No";

/// What is told to a program that works, and what is shown of it.
pub(super) struct Working {
    pub(super) fanout: Arc<Fanout>,
    pub(super) told: mpsc::UnboundedSender<String>,
}

/// Whether `program` may be an agent of `lineage`'s session as `request` has it, which the
/// owner is asked the first time. `worktree` says after that whether it
/// gets one of its own.
pub(super) async fn admit(
    lineage: &Lineage,
    request: &ChildRequest<'_>,
    program: AgentProgram,
    worktree: &mut bool,
) -> Result<ProgramVersion> {
    refuse_unkept(lineage, request, program)?;
    let place = lineage.hosting.place();
    // Two that start at once ask once.
    let _asking = place.agents.0.asking.lock().await;
    let found = lineage.host.find_program(request).await?;
    let chosen = match found.allowed {
        Some(chosen) => chosen,
        None => ask_first(lineage, program, &found).await?,
    };
    if chosen == ProgramPlace::Worktree && !found.in_git && !*worktree {
        return Err(Error::Invalid(format!(
            "the user lets {} work only in a worktree of its own, and this folder is not in a \
             git repository",
            program.title()
        )));
    }
    *worktree |= chosen == ProgramPlace::Worktree;
    Ok(found.version)
}

/// Refuse to give `program` work of a run that has no network, also when it runs already.
pub(super) fn refuse_offline(lineage: &Lineage, program: AgentProgram) -> Result<()> {
    if lineage.hosting.permissions().is_held() {
        return Err(Error::Invalid(format!(
            "another session wrote to this one, and nothing can hold {} to the limits of that \
             one: wait until the user has written",
            program.title()
        )));
    }
    if !lineage.hosting.is_offline() {
        return Ok(());
    }
    Err(Error::Invalid(format!(
        "{} needs the network, which this run must not have",
        program.title()
    )))
}

/// Refuse what nothing could hold a program to.
fn refuse_unkept(
    lineage: &Lineage,
    request: &ChildRequest<'_>,
    program: AgentProgram,
) -> Result<()> {
    refuse_offline(lineage, program)?;
    let title = program.title();
    let spec = request.spec;
    let why = if spec.read_only || lineage.hosting.place().is_read_only() {
        "works by its own settings, so nothing here can keep it from writing: it cannot be \
         read-only, or work for a session that is"
    } else if spec.step.is_some() || spec.assignment.is_some() {
        "cannot be a step of a workflow"
    } else if spec.fork {
        "cannot start with a copy of this conversation"
    } else if spec.model.is_some() || spec.effort.is_some() {
        "uses the model and the effort of its own settings: neither can be set here"
    } else if !spec.limits.is_empty() {
        "works on a plan, which has no price for a task: nothing here can hold it to a limit"
    } else {
        return Ok(());
    };
    Err(Error::Invalid(format!("{title} {why}")))
}

/// Have the owner say whether `program` may work in this project, and where.
async fn ask_first(
    lineage: &Lineage,
    program: AgentProgram,
    found: &ProgramFound,
) -> Result<ProgramPlace> {
    let title = program.title();
    let choices = [
        found.in_git.then(|| IN_WORKTREE.to_owned()),
        Some(IN_FOLDER.to_owned()),
        Some(NO.to_owned()),
    ];
    let question = QuestionRequest::new(format!(
        "Use {title} as an agent?\n\nIt is your own {title} {}, with its own sign-in and plan. \
         It runs commands and edits files itself, by its own settings. Servo sees only what it \
         asks about.",
        found.version.version
    ))
    .with_title(title)
    .with_choices(choices.into_iter().flatten().collect(), false)
    .with_warning(Some(
        "Servo's permissions and sandbox do not cover the rest.".to_owned(),
    ))
    .with_only_choices();
    let hosting = &lineage.hosting;
    let own = &hosting.place().own;
    let reply = own
        .ask(question, &lineage.emitter, &hosting.redaction())
        .await?;
    let place = match reply {
        Some(QuestionReply::AnsweredChoices { choices, .. }) => {
            match choices.first().map(String::as_str) {
                Some(IN_WORKTREE) => ProgramPlace::Worktree,
                Some(IN_FOLDER) => ProgramPlace::Folder,
                _ => return Err(Error::Invalid(format!("the user said no to {title}"))),
            }
        }
        Some(_) => return Err(Error::Invalid(format!("the user said no to {title}"))),
        None => {
            return Err(Error::Invalid(format!(
                "the user has to allow {title} in this project first, and nobody is here to ask"
            )));
        }
    };
    lineage
        .host
        .allow_program(hosting.cwd_path(), program, place)
        .await?;
    Ok(place)
}

/// Whether the program that `agent` is can go on, as what is installed now.
pub(super) async fn admit_again(lineage: &Lineage, agent: &Agent) -> Result<ProgramVersion> {
    let recorded = agent.cell().spec.clone();
    let spec = ChildSpec::recorded(&recorded, String::new());
    let program = spec
        .program
        .ok_or_else(|| Error::Other("the agent is no program".to_owned()))?;
    let lent = lineage.lend();
    let depth = lineage.hosting.depth().saturating_add(1);
    let request = lineage.request(&lent, &spec, depth, Place::default());
    admit(
        lineage,
        &request,
        program,
        &mut (spec.workspace == AgentWorkspace::Own),
    )
    .await
}

/// What the file of agent `number` of `session` has.
pub(super) async fn events(
    host: &Arc<dyn crate::ChildHost>,
    session: &servo_agent_plugin_sdk::SessionId,
    number: u64,
) -> Result<Vec<Event>> {
    let path = host.program_log(session, number)?;
    blocking(move || BesideLog::events(&path)).await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Error::Other(error.to_string()))?
        .map_err(|error| Error::Other(format!("the agent's log could not be used: {error}")))
}

/// One stretch of the work of `agent`, which has its slot, from its start to its end.
pub(super) async fn work(
    lineage: &Lineage,
    agent: &Sealed<Agent>,
    stop: &CancellationToken,
) -> Ending {
    let building = match lineage.children.begin_build() {
        Ok(building) => building,
        Err(error) => return failed(error.to_string()),
    };
    let started = tokio::select! {
        biased;
        () = stop.cancelled() => return stopped(agent),
        started = Run::start(lineage, agent) => started,
    };
    drop(building);
    let mut run = match started {
        Ok(run) => run,
        Err(error) => return failed(error.to_string()),
    };
    let ending = run.follow(stop).await;
    run.close(ending).await
}

fn failed(reason: String) -> Ending {
    Ending::new(AgentState::Failed, Some(reason))
}

/// What reached Servo from a program.
enum Heard {
    Line(String),
    /// Something at its side connected, which `Side` lines come from.
    Joined(mpsc::UnboundedSender<String>),
    Side(String),
    /// Its output ended, and why when that is not because it did.
    Over(Option<String>),
}

/// The answer to a question of a program, when somebody gave one.
type Reply = (String, Option<std::result::Result<(), String>>);

/// A program at work.
struct Run<'a> {
    lineage: &'a Lineage,
    agent: &'a Sealed<Agent>,
    child: Supervisor,
    driver: Box<dyn servo_agent_plugin_sdk::ProgramDriver>,
    input: Option<mpsc::UnboundedSender<String>>,
    side: Option<mpsc::UnboundedSender<String>>,
    heard: mpsc::Receiver<Heard>,
    told: mpsc::UnboundedReceiver<String>,
    errors: Arc<std::sync::Mutex<Vec<u8>>>,
    /// Ends once all of its standard error was read.
    reads_errors: Option<tokio::task::JoinHandle<Option<()>>>,
    log: Log,
    asks: Asks,
    waiting: FuturesUnordered<BoxFuture<'static, Reply>>,
    questions: BTreeMap<String, CancellationToken>,
    /// Ends the tasks that read and write for it.
    over: CancellationToken,
    _guard: DropGuard,
    _socket: Option<Socket>,
    title: &'static str,
}

/// A socket, which goes with whoever listened at it.
struct Socket(PathBuf);

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// How a program is through with what it was told, or cannot go on.
enum Outcome {
    Done(Option<String>),
    Ended(Ending),
}

impl<'a> Run<'a> {
    async fn start(lineage: &'a Lineage, agent: &'a Sealed<Agent>) -> Result<Self> {
        let hosting = &lineage.hosting;
        let recorded = agent.cell().spec.clone();
        let title = recorded
            .program
            .as_ref()
            .map_or("the program", |program| program.name.title());
        let path = lineage.host.program_log(hosting.id(), agent.number)?;
        let redaction = hosting.redaction();
        let mut log = blocking(move || Log::open(&path, redaction)).await?;
        let task = {
            let mut cell = agent.cell();
            cell.known = Some(log.known().clone());
            cell.task.clone()
        };
        let spec = ChildSpec::recorded(&recorded, task.clone());
        let lent = lineage.lend();
        let depth = hosting.depth().saturating_add(1);
        let session = log.known().session.clone();
        let (lines, around) = hosting.lines()?;
        let launch = Arc::clone(&lineage.host)
            .open_program(ProgramOpen {
                child: lineage.request(&lent, &spec, depth, Place::default()),
                recorded: &recorded,
                session: session.as_deref(),
                side: socket_path(),
            })
            .await?;
        let ProgramLaunch {
            program,
            args,
            env,
            cwd,
            driver,
            side: socket,
            about,
            notes,
            warnings,
            ..
        } = launch;
        for warning in warnings {
            let redaction = hosting.redaction();
            lineage.emitter.commit(CommittedPayload::Warning {
                code: "session".to_owned(),
                message: redaction.redact_text(&warning.message),
                hint: Some(redaction.redact_text(&warning.hint)),
            });
        }

        let over = CancellationToken::new();
        // A start that is given up leaves nothing either.
        let guard = over.clone().drop_guard();
        let socket = socket.map(Socket);
        let (hear, heard) = mpsc::channel(HEARD);
        if let Some(Socket(path)) = &socket {
            let listener = bind_private(path).map_err(|error| {
                Error::Other(format!("a socket for {title} could not be made: {error:?}"))
            })?;
            tokio::spawn(over.clone().run_until_cancelled_owned(serve(
                listener,
                hear.clone(),
                over.clone(),
            )));
        }
        let command = SpawnSpec::new(program.display().to_string(), &cwd)
            .with_args(args)
            .with_env(env)
            .with_stdin(Stdin::Piped)
            .with_errors_apart(true);
        let child = LocalExecutor::new().spawn(command)?;
        let mut child = Supervisor::start(child, lines.guard_dir.as_deref())
            .await
            .map_err(|failure| {
                Error::Process(format!(
                    "the process of {title} could not be recorded in {}",
                    failure.path.display()
                ))
            })?;
        let (input, writes) = mpsc::unbounded_channel();
        if let Some(stdin) = child.stdin() {
            tokio::spawn(write_lines(stdin, writes));
        }
        let errors = Arc::<std::sync::Mutex<Vec<u8>>>::default();
        let reads_errors = child.errors().map(|stream| {
            let keep = keep_end(stream, Arc::clone(&errors));
            tokio::spawn(over.clone().run_until_cancelled_owned(keep))
        });
        let output = read_lines(child.output(), hear);
        tokio::spawn(over.clone().run_until_cancelled_owned(output));

        let checkout = checkout_of(&cwd, &cwd);
        let asks = Asks {
            gate: Gate {
                agent: agent.named_below(lineage),
                ..lines.gate.clone()
            },
            around: Surroundings {
                workspace: checkout.clone(),
                checkout,
                dir: cwd,
                ..around
            },
            seat: agent.seat.clone(),
            place: match recorded.worktree {
                Some(_) => "in its worktree",
                None => "in this folder",
            },
        };

        // Taken in one step with the program becoming reachable: a message sent now either
        // joins the task or reaches it, and is not left in between.
        let (tell, told) = mpsc::unbounded_channel();
        let first = {
            let mut cell = agent.cell();
            let working = Arc::new(Working {
                fanout: Arc::clone(&log.fanout),
                told: tell,
            });
            let mut words = vec![task];
            words.append(&mut agent.runs(&mut cell, Work::Program(working)));
            words.join("\n\n")
        };
        log.told(&first);
        let before = match session {
            None => about,
            Some(_) => notes.join("\n\n"),
        };
        let first = [before, first]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");

        let mut run = Self {
            lineage,
            agent,
            child,
            driver,
            input: Some(input),
            side: None,
            heard,
            told,
            errors,
            reads_errors,
            log,
            asks,
            waiting: FuturesUnordered::new(),
            questions: BTreeMap::new(),
            over,
            _guard: guard,
            _socket: socket,
            title,
        };
        let step = run.driver.begin();
        run.take(step);
        let step = run.driver.tell(&first);
        run.take(step);
        Ok(run)
    }

    /// Write what `step` has to be written, and give the first of its news that ends the
    /// work.
    fn take(&mut self, step: ProgramStep) -> Option<Outcome> {
        for line in step.input {
            if let Some(input) = &self.input {
                let _ = input.send(line);
            }
        }
        for line in step.side {
            if let Some(side) = &self.side {
                let _ = side.send(line);
            }
        }
        let mut outcome = None;
        for news in step.news {
            let ends = self.note(news);
            outcome = outcome.or(ends);
        }
        outcome
    }

    fn note(&mut self, news: ProgramNews) -> Option<Outcome> {
        match news {
            ProgramNews::Session(id) => {
                self.log.session(id);
                self.known();
            }
            ProgramNews::Said(text) => self.log.said(&text),
            ProgramNews::Began { id, what, about } => self.log.began(id, &what, &about),
            ProgramNews::Ended { id, output, failed } => self.log.ended(&id, &output, failed),
            ProgramNews::Used { input, output } => {
                self.log.used(input, output);
                self.known();
            }
            ProgramNews::Asks(question) => {
                let cancel = self.over.child_token();
                self.questions.insert(question.id.clone(), cancel.clone());
                self.waiting
                    .push(Box::pin(self.asks.clone().ask(question, cancel)));
            }
            ProgramNews::Withdrew(id) => {
                if let Some(question) = self.questions.remove(&id) {
                    question.cancel();
                }
            }
            ProgramNews::Done(answer) => return Some(Outcome::Done(answer)),
            ProgramNews::Limited { why, until } => {
                let until = until.and_then(crate::clock::local_moment);
                let until = until.map_or_else(String::new, |until| format!(" until {until}"));
                let why = format!("its plan limit is reached{until}: {why}");
                return Some(Outcome::Ended(Ending::new(AgentState::Limited, Some(why))));
            }
            ProgramNews::Failed(why) => return Some(Outcome::Ended(failed(why))),
            _ => {}
        }
        None
    }

    /// Let whoever lists the agent see what it says of itself.
    fn known(&self) {
        self.agent.cell().known = Some(self.log.known().clone());
    }

    /// Tell it `text`, which somebody said.
    fn tell(&mut self, text: &str) -> Option<Outcome> {
        self.log.told(text);
        let step = self.driver.tell(text);
        self.take(step)
    }

    /// Pass everything on until nothing is left to do or something ends it.
    async fn follow(&mut self, stop: &CancellationToken) -> Ending {
        // How it would have ended when it was told what it had not committed.
        let mut before: Option<Ending> = None;
        loop {
            let outcome = tokio::select! {
                biased;
                () = stop.cancelled() => Some(Outcome::Ended(stopped(self.agent))),
                Some(text) = self.told.recv() => {
                    before = None;
                    self.tell(&text)
                }
                Some((id, reply)) = self.waiting.next(), if !self.waiting.is_empty() => {
                    self.questions.remove(&id);
                    reply.and_then(|reply| {
                        let step = self.driver.answer(&id, reply);
                        self.take(step)
                    })
                }
                heard = self.heard.recv() => self.hear(heard).await,
            };
            let outcome = match self.log.failure() {
                Some(error) => Some(Outcome::Ended(failed(format!(
                    "what it did could not be written down: {error}"
                )))),
                None => outcome,
            };
            match outcome {
                None => {}
                Some(Outcome::Done(answer)) => {
                    let turn = self.log.over(TurnReason::Completed);
                    let mut ending = Ending::new(AgentState::Finished, None);
                    ending.answer = answer
                        .map(|text| self.lineage.hosting.redaction().redact_text(&text))
                        .filter(|text| !text.trim().is_empty());
                    ending.turn = turn;
                    if before.is_none()
                        && let Some(text) = uncommitted(self.lineage, self.agent, stop).await
                    {
                        before = Some(ending);
                        self.tell(&text);
                        continue;
                    }
                    if self.is_quiet() {
                        return ending;
                    }
                }
                Some(Outcome::Ended(ending)) => return self.cut_short(ending, before),
            }
        }
    }

    /// `ending`, with the turn it ended. `before` is how it would have ended before it was
    /// told what it had not committed, and has the answer when it gave no other.
    fn cut_short(&mut self, mut ending: Ending, before: Option<Ending>) -> Ending {
        let reason = match ending.state {
            AgentState::Stopped | AgentState::Interrupted => TurnReason::Interrupted,
            _ => TurnReason::Error,
        };
        ending.turn = self.log.over(reason);
        if let Some(before) = before {
            ending.answer = before.answer;
            ending.turn = before.turn;
        }
        ending
    }

    /// Whether nobody told it more. It hears nothing after that.
    fn is_quiet(&mut self) -> bool {
        let mut cell = self.agent.cell();
        if self.told.is_empty() {
            cell.life.close(false);
            return true;
        }
        false
    }

    async fn hear(&mut self, heard: Option<Heard>) -> Option<Outcome> {
        let step = match heard {
            Some(Heard::Line(line)) => self.driver.read(&line),
            Some(Heard::Side(line)) => self.driver.read_side(&line),
            Some(Heard::Joined(side)) => {
                self.side = Some(side);
                return None;
            }
            Some(Heard::Over(Some(why))) => {
                return Some(Outcome::Ended(failed(format!("{} {why}", self.title))));
            }
            Some(Heard::Over(None)) | None => return Some(self.gone().await),
        };
        self.take(step)
    }

    /// It ended without being asked to.
    async fn gone(&mut self) -> Outcome {
        let status = tokio::time::timeout(END, self.child.wait()).await;
        let how = match status {
            Ok(Ok(status)) => match (status.code, status.signal) {
                (Some(code), _) => format!("ended with exit code {code}"),
                (None, Some(signal)) => format!("was ended by signal {signal}"),
                (None, None) => "ended".to_owned(),
            },
            _ => "closed its output".to_owned(),
        };
        // Its last words can be on their way still. Something it left behind may hold them open.
        if let Some(reads) = self.reads_errors.take() {
            let _ = tokio::time::timeout(LAST_WORDS, reads).await;
        }
        let said = self.last_errors();
        let said = match said.is_empty() {
            true => String::new(),
            false => format!(": {said}"),
        };
        Outcome::Ended(failed(format!(
            "{} {how} before it was done{said}",
            self.title
        )))
    }

    /// The end of what it said on its standard error.
    fn last_errors(&self) -> String {
        let errors = self
            .errors
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let text = String::from_utf8_lossy(&errors);
        self.lineage.hosting.redaction().redact_text(text.trim())
    }

    /// Have it end, and see that nothing it started goes on.
    async fn close(mut self, ending: Ending) -> Ending {
        self.agent.cell().life.close(false);
        for question in self.questions.values() {
            question.cancel();
        }
        // What recorded the questions has to say what became of them.
        let _ =
            tokio::time::timeout(END, async { while self.waiting.next().await.is_some() {} }).await;
        if ending.state != AgentState::Finished {
            let step = self.driver.interrupt();
            let has_word = !step.input.is_empty();
            for line in step.input {
                if let Some(input) = &self.input {
                    let _ = input.send(line);
                }
            }
            if has_word {
                self.hush().await;
            }
        }
        self.input = None;
        let grace = match ending.state {
            AgentState::Finished => END,
            // It would finish what it runs first.
            _ => Duration::ZERO,
        };
        if !self.ends_in(grace).await {
            let _ = self.child.signal_group(Signal::Term);
            self.ends_in(END).await;
        }
        let _ = self.child.signal_group(Signal::Kill);
        let _ = self.child.wait().await;
        self.child.disarm();
        ending
    }

    /// Wait until it has stopped what it does, for as long as that may take.
    async fn hush(&mut self) {
        let until = Instant::now() + HUSH;
        while let Ok(Some(heard)) = tokio::time::timeout_at(until, self.heard.recv()).await {
            let Heard::Line(line) = heard else { continue };
            let news = self.driver.read(&line).news;
            if news.iter().any(|news| {
                matches!(
                    news,
                    ProgramNews::Done(_) | ProgramNews::Failed(_) | ProgramNews::Limited { .. }
                )
            }) {
                return;
            }
        }
    }

    /// Whether it ends within `grace`. What it still says is let go of, so that it does not
    /// wait to be read.
    async fn ends_in(&mut self, grace: Duration) -> bool {
        let Self { child, heard, .. } = self;
        let drained = async {
            while heard.recv().await.is_some() {}
            std::future::pending::<()>().await;
        };
        tokio::select! {
            ended = tokio::time::timeout(grace, child.wait()) => ended.is_ok(),
            () = drained => false,
        }
    }
}

/// What to say about files that it has not committed in its worktree, when it has one.
async fn uncommitted(lineage: &Lineage, agent: &Agent, stop: &CancellationToken) -> Option<String> {
    let spec = agent.cell().spec.clone();
    spec.worktree.as_ref()?;
    let files = tokio::select! {
        biased;
        () = stop.cancelled() => return None,
        files = lineage.host.uncommitted(&spec) => files,
    };
    let mut text = uncommitted_words(&files, false)?;
    let redaction = lineage.hosting.redaction();
    for part in fenced(
        "git-status",
        Vec::new(),
        redaction.redact_text(&listed(&files)),
    ) {
        if let ContentPart::Text { text: part } = part {
            text.push_str("\n\n");
            text.push_str(&part);
        }
    }
    Some(text)
}

/// Where the questions of a program go.
#[derive(Clone)]
struct Asks {
    gate: Gate,
    around: Surroundings,
    seat: crate::tree::Seat,
    /// Where it works, as the owner is told.
    place: &'static str,
}

impl Asks {
    async fn ask(self, question: ProgramQuestion, cancel: CancellationToken) -> Reply {
        let id = question.id.clone();
        let reply = self.settle(question, &cancel).await;
        if reply.is_some() {
            self.seat.take(Turnstile::Returning).await;
        }
        (id, reply)
    }

    /// The owner's answer, unless a rule of theirs refuses it already. `None` when the
    /// question was taken back.
    async fn settle(
        &self,
        question: ProgramQuestion,
        cancel: &CancellationToken,
    ) -> Option<std::result::Result<(), String>> {
        let answers = self.gate.permissions.follow_answers();
        // How the rules and the owner read it, and what they are asked.
        let (line, shown, asks) = match &question.wants {
            ProgramWants::Run(command) => (
                Some(command.clone()),
                command.clone(),
                format!("Run `{}` {}?", one_line(command), self.place),
            ),
            ProgramWants::Edit(files) => {
                let writes: Vec<String> = files
                    .iter()
                    .map(|file| format!(": > '{}'", file.replace('\'', r"'\''")))
                    .collect();
                let named = files.join(", ");
                (
                    Some(writes.join("; ")).filter(|line| !line.is_empty()),
                    format!("edit {named}"),
                    format!("Edit {} {}?", one_line(&named), self.place),
                )
            }
            ProgramWants::Use { tool, input } => (
                None,
                format!("{tool} {input}").trim().to_owned(),
                format!("Use {} {}?", one_line(tool), self.place),
            ),
            _ => return Some(Err("Servo does not know what this is".to_owned())),
        };
        let refused = match &line {
            Some(line) => self
                .gate
                .examine(line, self.around.clone(), cancel)
                .await
                .filter(|examined| examined.verdict() == PermissionVerdict::Deny),
            None => None,
        };
        let examined = refused.unwrap_or_else(|| {
            let about = question.reason.iter().map(|why| one_line(why)).collect();
            let cause = PermissionCause::start(asks, about);
            let words = vec![Some(shown.clone())];
            let mut examined = Examined::clear();
            examined.items.push(PermissionItem::command(
                words,
                PermissionVerdict::Ask,
                cause,
            ));
            examined
        });
        self.seat.release();
        let asked = Asked {
            line: &shown,
            call_id: None,
            examined,
            rerun: false,
            around: self.around.clone(),
            subject: Subject::Once,
            answers,
            view: None,
        };
        match self.gate.settle(asked, cancel).await {
            Settled::Runs(_) => Some(Ok(())),
            Settled::Refused(refusal) => Some(Err(refusal.reason)),
            Settled::Cancelled => None,
        }
    }
}

/// `text` on one line, and not a long one.
fn one_line(text: &str) -> String {
    const LONGEST: usize = 200;
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(LONGEST) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

/// Write each line of `lines` to `to`, and close it when no more can come.
async fn write_lines(mut to: impl AsyncWrite + Unpin, mut lines: mpsc::UnboundedReceiver<String>) {
    while let Some(mut line) = lines.recv().await {
        line.push('\n');
        if to.write_all(line.as_bytes()).await.is_err() || to.flush().await.is_err() {
            return;
        }
    }
    let _ = to.shutdown().await;
}

/// The next line of `from`, without its end. `None` when there is none.
async fn next_line(
    from: &mut (impl AsyncBufRead + Unpin),
) -> std::result::Result<Option<String>, String> {
    let mut line = Vec::new();
    let mut held = from.take(LINE_MAX as u64);
    let read = held
        .read_until(b'\n', &mut line)
        .await
        .map_err(|error| format!("could not be read: {error}"))?;
    if read == 0 {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    } else if read == LINE_MAX {
        return Err("sent a line that is too long to read".to_owned());
    }
    Ok(Some(String::from_utf8_lossy(&line).into_owned()))
}

/// Pass on what the program writes.
async fn read_lines(from: Box<dyn AsyncRead + Send + Unpin>, hear: mpsc::Sender<Heard>) {
    let mut from = BufReader::new(from);
    loop {
        let heard = match next_line(&mut from).await {
            Ok(Some(line)) => Heard::Line(line),
            Ok(None) => Heard::Over(None),
            Err(why) => Heard::Over(Some(why)),
        };
        let over = matches!(heard, Heard::Over(_));
        if hear.send(heard).await.is_err() || over {
            return;
        }
    }
}

/// Keep the end of what the program says beside its output.
async fn keep_end(
    mut from: Box<dyn AsyncRead + Send + Unpin>,
    kept: Arc<std::sync::Mutex<Vec<u8>>>,
) {
    let mut buffer = vec![0; ERRORS_KEPT];
    while let Ok(count) = from.read(&mut buffer).await {
        if count == 0 {
            return;
        }
        let mut kept = kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        kept.extend_from_slice(&buffer[..count]);
        let over = kept.len().saturating_sub(ERRORS_KEPT);
        kept.drain(..over);
    }
}

/// Pass on what comes from the side of the program, from one after the other.
async fn serve(listener: UnixListener, hear: mpsc::Sender<Heard>, over: CancellationToken) {
    while let Ok((stream, _)) = listener.accept().await {
        if !same_user(&stream).unwrap_or(false) {
            continue;
        }
        let (from, to) = stream.into_split();
        let (side, lines) = mpsc::unbounded_channel();
        tokio::spawn(
            over.clone()
                .run_until_cancelled_owned(write_lines(to, lines)),
        );
        if hear.send(Heard::Joined(side)).await.is_err() {
            return;
        }
        let mut from = BufReader::new(from);
        while let Ok(Some(line)) = next_line(&mut from).await {
            if hear.send(Heard::Side(line)).await.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
