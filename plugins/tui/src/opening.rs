//! From the first frame until there is a session to show.
//!
//! The surface goes up at once and can be typed into, because what a session waits for
//! takes as long as the project is large: deciding what the project may bring, loading
//! it, and replaying the log of a session that is brought back. All of that is a task of
//! its own ([`prepare`]). The loop here draws, edits the line being written, and hears
//! how far the task has come. It waits for none of it, so a key always lands.
//!
//! A line sent meanwhile is held ([`crate::held`]) until the session is there to take it.

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{Event as Input, KeyCode, KeyEventKind};
use futures::future::{BoxFuture, OptionFuture};
use servo_agent_plugin_sdk::signals::{ShutdownSignal, SignalWatcher};
use servo_agent_plugin_sdk::{
    Dictation, EndReason, Error, EventStream, FrontendServices, FrontendStart, ImportFrom, Opened,
    PromptAdornment, ProviderAdmin, ProviderSetUp, Result, ResumeTarget, SessionControl,
    SessionHandle, SessionId, SlashCommandEntry, StartupAnswer, StartupQuestion, StartupStep,
    StatusContribution, TurnReason, Warning,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::app::{Action, App};
use crate::frontend::attaching::Reading;
use crate::frontend::{
    Beside, Capabilities, NOTICE, TICK, edit_line, end_reason, exit_code, finish, here, open,
    pressed,
};
use crate::held::{self, Ahead};
use crate::history::History;
use crate::joining::join;
use crate::keymap::{Key, Keymap};
use crate::leaving::goes_on_unseen;
use crate::sessions::{Ask, Chosen, Place, Screen as List, Watch, why};
use crate::setup::Purpose;
use crate::surface::{NOT_TRUSTED, Shared, Signals, Tty, tty};
use crate::terminal::{Events, Screen};

/// The terminal, once the surface has taken it.
pub(crate) struct Taken {
    pub(crate) screen: Screen,
    pub(crate) terminal: Tty,
    /// Where its keys come from, when that is not the terminal itself.
    pub(crate) keys: Option<Events>,
}

impl Taken {
    pub(crate) fn take() -> io::Result<Self> {
        Ok(Self {
            screen: Screen::enter()?,
            terminal: tty()?,
            keys: None,
        })
    }
}

/// How the opening ended.
pub(crate) enum Ended {
    Ready(Box<Ready>),
    /// Without a session, and what the process exits with.
    Left(u8),
}

/// A session that is open, with everything it takes to put it on screen.
pub(crate) struct Ready {
    pub(crate) session: Arc<dyn SessionHandle>,
    pub(crate) stream: EventStream,
    app: App,
    /// When its log was read into `app`.
    folded: std::time::Instant,
    commands: Option<Vec<Arc<SlashCommandEntry>>>,
    adornments: Option<Vec<Arc<dyn PromptAdornment>>>,
    statuses: Option<Vec<Arc<dyn StatusContribution>>>,
    dictations: Option<Vec<Arc<dyn Dictation>>>,
    /// Whether the person declined what the start asked, and it goes on all the same.
    declined: bool,
    /// The agent to show, which is what the person asked for and runs in this session.
    agent: Option<SessionId>,
}

impl Ready {
    /// Close a session nobody will see, saying how to come back to one that is stored.
    ///
    /// One that nobody chose to leave goes on by itself if it can. So does one that is at
    /// work or shown somewhere else, whoever left.
    async fn close(self, caps: &Capabilities, reason: TurnReason) -> u8 {
        let id = self.session.id();
        let (session, sessions) = (self.session, &caps.sessions);
        let stays = goes_on_unseen(&*session);
        let closed = match reason {
            TurnReason::Completed if !stays => sessions.close(session, end_reason(reason)).await,
            _ => sessions.leave(session, end_reason(reason)).await,
        };
        let committed = self.app.committed();
        finish(
            &id,
            committed,
            reason,
            closed.as_ref().err(),
            &self.app.palette,
            self.app.machine.as_deref(),
        )
    }

    /// Put the session up in place of the opening, which gives it the line being written,
    /// lets what was held go to it, and leaves it whatever the opening had to say.
    pub(crate) fn show(self, shared: &Shared) -> EventStream {
        let mut app = self.app;
        shared.set_level(app.commands);
        // Installed before the app goes up, which takes its completion list from
        // whatever is installed.
        if let Some(commands) = self.commands {
            shared.replace_slash_commands(commands);
        }
        if let Some(adornments) = self.adornments {
            shared.replace_prompt_adornments(adornments);
        }
        if let Some(statuses) = self.statuses {
            shared.replace_statuses(statuses);
        }
        if let Some(dictations) = self.dictations {
            shared.replace_dictations(dictations);
        }
        app.blocks.extend(shared.take_since(0));
        shared.replace(app);
        // What was sent ahead of the answer was written for the project with its config.
        if self.declined {
            shared
                .app()
                .give_back_because(None, "the project is not trusted");
        }
        if let Some(agent) = self.agent {
            // What was sent ahead was written for the agent, not for the session it runs in.
            shared
                .app()
                .give_back_because(None, "the agent runs in this session");
            let place = Place::of_agent(agent);
            shared.places().set(&self.session.id(), Some(place));
        }
        shared.app().waiting.unbar();
        // The first frame of the session says how long its replay waited for one.
        shared.folded_at(self.folded);
        shared.attached();
        self.stream
    }
}

/// The surface before it knows its session: the person's own theme and keys, the prompt,
/// and the directory. What the session will say, which model, how much effort, which
/// branch and for one brought back which directory, is left blank rather than guessed.
pub(crate) fn blank(start: &FrontendStart, keymap: Keymap, history: History) -> App {
    let mut app = App::new(String::new(), history);
    app.branch = None;
    app.machine = start.machine.clone().map(Arc::new);
    // Neither is in the folder that this was started in.
    if start.resume.is_some() || app.machine.is_some() {
        app.cwd.clear();
    }
    app.keymap = Arc::new(keymap);
    app.set_theme(start.theme.clone());
    app.present(&start.presentation);
    // Then a task that was named goes first.
    app.waiting.bar(match start.task {
        Some(_) => Ahead::Work(held::Work::Turn),
        None => Ahead::Answer(None),
    });
    app.notice = start.notice.clone();
    app.news = start.news.clone();
    // `--prompt` is a line sent before anything else could be typed, so it waits like one.
    // It takes the attached files with it, as it would have typed behind them, but a
    // command carries none, so they stay for the next line.
    let command = start
        .prompt
        .as_deref()
        .filter(|line| line.starts_with(['/', '!']));
    if let Some(line) = command {
        app.hold(line);
    }
    for file in &start.attachments {
        app.input.attach(file.clone());
    }
    // They came with the start, so there is no line from before them to undo to.
    app.input.start_over();
    if let (Some(line), None) = (&start.prompt, command) {
        app.hold(line);
    }
    app
}

/// Draw, and take what is typed, until the session is open or there will be none.
///
/// Without one the terminal is the person's again when this returns, and so it is
/// before anything that can take long is waited for.
pub(crate) async fn begin(
    shared: &Shared,
    signals: &Signals,
    caps: &Capabilities,
    start: FrontendStart,
    warnings: Vec<Warning>,
) -> Result<Ended> {
    // The first frame goes up before anything else is begun: neither what a terminal
    // takes to say what it can do, nor what the host is asked for, holds it up.
    if start.resume.is_none() && start.task.is_none() {
        shared.app().choose_early_tip();
    }
    if let Err(error) = shared.draw() {
        shared.give_back().await;
        return Err(error);
    }
    shared.ask_terminal();
    let mut work = Work::begin(caps.clone(), start, Project::OfStart, warnings);
    let over = wait(shared, signals, &mut work).await;
    if let Ok(Over::Came(Ok(Some(ready)))) = over {
        return Ok(Ended::Ready(ready));
    }
    // Before the terminal is given back, because from then on Ctrl+C is a signal.
    let mut again = Again::install(over.is_err());
    // No prompt is left to give them back to. Whoever leaves on purpose has let go of them.
    let kept = match &over {
        Ok(Over::Came(_)) | Err(_) => shared.app().keep_queued(),
        Ok(Over::Left | Over::Signalled) => None,
    };
    let last = shared.app().last_words.take();
    shared.give_back().await;
    if let Some(kept) = last
        .into_iter()
        .chain(kept)
        .reduce(|a, b| format!("{a}\n{b}"))
    {
        // Not `eprintln`, which panics once the terminal is gone.
        let _ = writeln!(io::stderr(), "{kept}");
    }
    let (reason, ended) = match over {
        Ok(Over::Came(came)) => return came.map(|_| Ended::Left(0)),
        Ok(Over::Left) => (TurnReason::Completed, None),
        Ok(Over::Signalled) => (TurnReason::Interrupted, None),
        Err(error) => (TurnReason::Error, Some(error)),
    };
    let code = work.abandon(caps, reason, &mut again).await;
    match ended {
        Some(error) => Err(error),
        None => Ok(Ended::Left(code)),
    }
}

/// Let the person choose a session, and open it. One that cannot be opened leaves them where
/// they were, with the reason. Leaving the list ends the start with no session.
pub(crate) async fn choose(
    shared: &Arc<Shared>,
    signals: &Signals,
    caps: &Capabilities,
    start: FrontendStart,
    warnings: Vec<Warning>,
) -> Result<Ended> {
    let project = match &start.machine {
        // No folder of this machine is one there.
        Some(machine) => machine.home.clone().unwrap_or_default(),
        None => here()?,
    };
    {
        let app = &mut *shared.app();
        app.sessions = Some(List::new(app, project, None, shared.drafts()));
    }
    let mut choosing = Choosing {
        shared,
        caps,
        start,
        warnings,
        watch: Watch::default(),
        work: None,
        asked: None,
    };
    let over = match shared.draw() {
        Ok(()) => {
            shared.ask_terminal();
            choosing.wait(signals).await
        }
        Err(error) => Err(error),
    };
    if let Ok(Over::Came(Ok(Some(ready)))) = over {
        return Ok(Ended::Ready(ready));
    }
    // Before the terminal is given back, because from then on Ctrl+C is a signal.
    let mut again = Again::install(over.is_err());
    shared.give_back().await;
    let (reason, ended) = match over {
        Ok(Over::Signalled) => (TurnReason::Interrupted, None),
        Ok(Over::Came(_) | Over::Left) => (TurnReason::Completed, None),
        Err(error) => (TurnReason::Error, Some(error)),
    };
    drop(choosing.asked.take());
    let code = match choosing.work.take() {
        Some(work) => work.abandon(caps, reason, &mut again).await,
        None => exit_code(reason),
    };
    match ended {
        Some(error) => Err(error),
        None => Ok(Ended::Left(code)),
    }
}

/// The list of sessions while there is none behind it.
struct Choosing<'a> {
    shared: &'a Arc<Shared>,
    caps: &'a Capabilities,
    start: FrontendStart,
    warnings: Vec<Warning>,
    watch: Watch,
    /// The session that is being opened.
    work: Option<Work>,
    /// What waits for the person's answer about its project.
    asked: Option<oneshot::Sender<bool>>,
}

impl Choosing<'_> {
    /// The loop itself, until a session is open or the person has left.
    async fn wait(&mut self, signals: &Signals) -> Result<Over> {
        let library = self.shared.library();
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut dirty = true;
        loop {
            if std::mem::take(&mut dirty) {
                self.shared.draw()?;
            }
            dirty |= self
                .watch
                .follow(self.shared.app().sessions.as_mut(), library.as_ref());
            if dirty {
                continue;
            }
            tokio::select! {
                biased;
                () = signals.shutdown() => return Ok(Over::Signalled),
                heard = Work::heard(&mut self.work) => {
                    dirty = true;
                    match heard {
                        Heard::News(News::Asked(question, answer)) => {
                            self.shared.app().asking(question);
                            self.asked = Some(answer);
                        }
                        // A stored session has its model, so this is never asked for one.
                        Heard::News(News::Setup(..) | News::Import(..)) => {}
                        Heard::News(News::Settled) => {
                            if let Some(work) = &mut self.work {
                                work.settled = true;
                            }
                        }
                        Heard::Done(done) => {
                            self.work = None;
                            match done {
                                Ok(Some(ready)) => return Ok(Over::Came(Ok(Some(ready)))),
                                // Nobody left, or this loop would be over, so they said no.
                                Ok(None) => self.stays(NOT_TRUSTED),
                                Err(error) => self.stays(&why(&error)),
                            }
                        }
                    }
                }
                event = self.shared.next_key() => {
                    let Some(event) = event else {
                        return Err(Error::Other("the terminal was closed".to_owned()));
                    };
                    dirty = true;
                    self.takes(event);
                    if self.shared.app().sessions.is_none() {
                        return Ok(Over::Left);
                    }
                }
                news = self.watch.next() => {
                    let heard = self.watch.heard(
                        self.shared.app().sessions.as_mut(),
                        &self.shared.drafts(),
                        news,
                    );
                    dirty = heard.changed;
                    if let Some(chosen) = heard.open {
                        self.opens(chosen);
                    }
                }
                // A message to a session that has to be started asks about its project.
                () = self.shared.frame_asked() => dirty = true,
                _ = tick.tick() => dirty = self.shared.app().spin(),
            }
        }
    }

    fn takes(&mut self, event: Input) {
        if self.asked.is_some() {
            let answered = self.shared.app().answer_startup(&event);
            if let Some(accept) = answered
                && let Some(answer) = self.asked.take()
            {
                let _ = answer.send(accept);
            }
            return;
        }
        let done = match event {
            Input::Key(key) => Some(pressed(self.shared, key)),
            Input::Mouse(mouse) => self.shared.app().mouse(&mouse),
            Input::Paste(text) => {
                self.shared.app().paste(&text);
                None
            }
            _ => None,
        };
        match done {
            Some(Action::Sessions(Ask::Open(chosen))) => self.opens(chosen),
            Some(Action::Sessions(ask)) => self.watch.ask(ask, self.shared),
            _ => {}
        }
    }

    fn opens(&mut self, chosen: Chosen) {
        self.shared.places().set(&chosen.id, chosen.place);
        let start = self.start.clone();
        let start = start.with_resume(Some(ResumeTarget::Id(chosen.id.to_string())));
        let project = chosen.dir.map_or(Project::Settled, Project::At);
        let warnings = self.warnings.clone();
        self.work = Some(Work::begin(self.caps.clone(), start, project, warnings));
    }

    /// Go back to the list, and say why.
    fn stays(&self, why: &str) {
        if let Some(screen) = &mut self.shared.app().sessions {
            screen.not_opened();
            screen.refuse(why);
        }
    }
}

/// Why the loop is over.
enum Over {
    /// The work is, one way or the other.
    Came(Result<Option<Box<Ready>>>),
    /// The person left.
    Left,
    /// The process was told to end.
    Signalled,
}

/// The loop itself. It awaits nothing the host does: that is all in `work`.
async fn wait(shared: &Shared, signals: &Signals, work: &mut Work) -> Result<Over> {
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // What the host waits for the person to answer, while it does.
    let mut asked: Option<oneshot::Sender<bool>> = None;
    let mut doing = "Checking project trust";
    // How long the person has been waiting, which they are not while they are asked.
    let mut since = Instant::now();
    let mut dirty = false;
    let mut reading = Reading::default();
    // The person setting up a provider, without which no session opens, while they do.
    let mut setup = OptionFuture::default();
    // Whether the last key pressed was an interrupt that did not leave, such as one that
    // threw away a draft. The next one leaves whatever is on screen: nothing the surface is
    // showing may keep somebody in a start that does not end.
    let mut interrupted = false;
    loop {
        reading.probe(&mut shared.app());
        if std::mem::take(&mut dirty) {
            shared.draw()?;
        }
        let holds = reading.holds_the_keys(&shared.app());
        tokio::select! {
            biased;
            () = signals.shutdown() => return Ok(Over::Signalled),
            done = &mut work.done => return Ok(Over::Came(came(done))),
            Some(news) = work.news.recv() => {
                match news {
                    News::Asked(question, answer) => {
                        let mut app = shared.app();
                        app.activity = None;
                        app.asking(question);
                        asked = Some(answer);
                    }
                    News::Setup(admin, done) => {
                        shared.app().activity = None;
                        setup = Some(Box::pin(async move {
                            let set_up = shared.set_up(&*admin, Purpose::First).await;
                            let _ = done.send(set_up);
                        }) as BoxFuture<'_, ()>)
                        .into();
                    }
                    News::Import(from, done) => {
                        shared.app().activity = None;
                        setup = Some(Box::pin(async move {
                            let _ = done.send(shared.import_alone(from.only()).await);
                        }) as BoxFuture<'_, ()>)
                        .into();
                    }
                    News::Settled => {
                        doing = work.opens;
                        work.settled = true;
                    }
                }
                dirty = true;
            }
            Some(()) = &mut setup => {
                setup = OptionFuture::default();
                since = Instant::now();
                dirty = true;
            }
            () = shared.frame_asked() => dirty = true,
            event = shared.next_key(), if !holds => {
                let Some(event) = event else {
                    return Err(Error::Other("the terminal was closed".to_owned()));
                };
                dirty = true;
                if asked.is_some() {
                    let answered = shared.app().answer_startup(&event);
                    if let Some(accept) = answered
                        && let Some(answer) = asked.take()
                    {
                        since = Instant::now();
                        if accept {
                            doing = "Loading the project";
                        }
                        let _ = answer.send(accept);
                    }
                    continue;
                }
                let again = is_press(&event).then(|| {
                    let interrupts = shared.app().interrupts(&event);
                    std::mem::replace(&mut interrupted, interrupts) && interrupts
                });
                if again == Some(true) {
                    return Ok(Over::Left);
                }
                let done = match event {
                    Input::Key(key) => {
                        let action = pressed(shared, key);
                        // Nothing is open yet that a press too many could lose.
                        Some(match shared.app().is_about_to_leave() {
                            true => Action::Quit,
                            false => action,
                        })
                    }
                    Input::Mouse(mouse) => shared.app().mouse(&mouse),
                    Input::Paste(text) => {
                        shared.app().paste(&text);
                        None
                    }
                    _ => None,
                };
                if let Some(action) = done
                    && does(shared, action).await
                {
                    return Ok(Over::Left);
                }
                let mut app = shared.app();
                if interrupted || app.activity.is_some() {
                    app.activity = Some(waiting_for(doing, interrupted));
                }
            }
            (read, came) = reading.landed(), if reading.is_waiting() => {
                if let Some(came) = came {
                    let action = shared.app().read_came(read, came);
                    if does(shared, action).await {
                        return Ok(Over::Left);
                    }
                    dirty = true;
                }
            }
            _ = tick.tick() => {
                let mut app = shared.app();
                // A wait the person would not notice is not worth a word about it.
                if asked.is_none() && since.elapsed() >= NOTICE {
                    let said = waiting_for(doing, interrupted);
                    dirty = app.activity.as_ref() != Some(&said);
                    app.activity = Some(said);
                }
                dirty |= app.spin();
                drop(app);
                dirty |= shared.plugin_adornments() || shared.plugin_status_changed();
            }
        }
    }
}

/// Do what a key asks for while there is no session. Says whether it is to leave.
async fn does(shared: &Shared, action: Action) -> bool {
    match action {
        Action::Quit => return true,
        Action::Edit => edit_line(shared).await,
        Action::Suspend => shared.stops().await,
        // Not remembered for the session: the mode is not on screen yet,
        // so the press could loosen one the person has not seen.
        Action::CyclePermissions => shared.app().warning(
            "The session is not open yet",
            "wait for the session to open, then change the permission mode",
        ),
        // Nothing waits that is known of: a session says what does.
        Action::Queue(_) => {}
        // No key asks for these yet: a line is held, and there is nothing
        // running to stop and no box to answer. Named one by one so that an
        // action a key can ask for is not dropped without a word.
        Action::None
        | Action::Detach
        | Action::Send(_)
        | Action::Steer(_)
        | Action::Copy(_)
        | Action::PressWidget { .. }
        | Action::Slash(_)
        | Action::Open(_)
        | Action::OpenPicture(_)
        | Action::OpenWaiting
        | Action::Inspect(_)
        | Action::InlineSkills { .. }
        | Action::Shell(_)
        | Action::Interrupt
        | Action::Dictate
        | Action::Cancel
        | Action::Resolve(..)
        | Action::ResolveQuestion(..)
        | Action::ResolvePermission(..)
        | Action::ResolveGrant(..)
        | Action::ForceStop
        | Action::Agents(_)
        | Action::ShowSessions
        | Action::Sessions(_) => {}
    }
    false
}

/// Whether `event` is a key going down that is more than a modifier: the terminals that
/// report every key say `Ctrl` by itself before each `Ctrl+C`.
fn is_press(event: &Input) -> bool {
    matches!(event, Input::Key(key)
        if key.kind != KeyEventKind::Release && !matches!(key.code, KeyCode::Modifier(_)))
}

/// What the activity line says while the start is `doing` something.
fn waiting_for(doing: &str, interrupted: bool) -> String {
    match interrupted {
        true => {
            format!("{doing}, press {} again to quit", Key::ctrl('c').spelled())
        }
        false => doing.to_owned(),
    }
}

/// The opening of a surface that has no terminal to go up on, which is why it ends in
/// `error`.
///
/// The project is settled and the session opened all the same: what is wrong with either
/// is what the person has to put right first, and it is said before `error` is.
pub(crate) async fn without_terminal(
    caps: Capabilities,
    start: FrontendStart,
    signals: &Signals,
    error: Error,
) -> Result<u8> {
    let mut work = Work::begin(caps.clone(), start, Project::OfStart, Vec::new());
    let (reason, ended) = loop {
        tokio::select! {
            biased;
            () = signals.shutdown() => break (TurnReason::Interrupted, None),
            done = &mut work.done => match came(done)? {
                Some(ready) => {
                    ready.close(&caps, TurnReason::Error).await;
                    return Err(error);
                }
                None => return Ok(0),
            },
            Some(news) = work.news.recv() => match news {
                // There is nobody to ask.
                News::Asked(..) | News::Setup(..) | News::Import(..) => break (TurnReason::Error, Some(error)),
                News::Settled => work.settled = true,
            },
        }
    };
    let mut again = Again::install(false);
    let code = work.abandon(&caps, reason, &mut again).await;
    match ended {
        Some(error) => Err(error),
        None => Ok(code),
    }
}

/// What the work says while it goes on.
enum News {
    /// The person has to be asked this first. It waits for the answer.
    Asked(StartupQuestion, oneshot::Sender<bool>),
    /// There is no model for a session to ask. It waits for whether there is one now.
    Setup(
        Arc<dyn ProviderAdmin>,
        oneshot::Sender<Result<Option<ProviderSetUp>>>,
    ),
    /// The person came to bring a setup from other tools, and for nothing else. It waits for
    /// that to be over.
    Import(ImportFrom, oneshot::Sender<Result<()>>),
    /// What the project may bring is decided and loaded.
    Settled,
}

/// What comes of the work, for a loop that goes on when it fails.
enum Heard {
    News(News),
    Done(Result<Option<Box<Ready>>>),
}

/// Whose project has to be settled before the session is opened.
enum Project {
    /// The one the frontend was started for.
    OfStart,
    /// The one of the session that was picked, which works here.
    At(PathBuf),
    /// Nobody's: the session runs already.
    Settled,
}

/// The work beside the loop.
struct Work {
    news: mpsc::UnboundedReceiver<News>,
    /// Dropped once nobody is waiting, which stops the work where it can be stopped.
    awaited: oneshot::Sender<()>,
    /// No session when the person was not there, or chose, to have one.
    done: JoinHandle<Result<Option<Box<Ready>>>>,
    /// Whether it has said that the project is settled, after which it opens the session.
    settled: bool,
    /// What opening the session is, for a person.
    opens: &'static str,
}

impl Work {
    fn begin(
        caps: Capabilities,
        start: FrontendStart,
        project: Project,
        warnings: Vec<Warning>,
    ) -> Self {
        let (tell, news) = mpsc::unbounded_channel();
        let (awaited, left) = oneshot::channel();
        let opens = match start.resume {
            Some(_) => "Opening the session",
            None => "Starting a new session",
        };
        Self {
            opens,
            news,
            awaited,
            done: tokio::spawn(prepare(caps, start, project, warnings, tell, left)),
            settled: false,
        }
    }

    /// What `work` says next, which with none is nothing, ever.
    async fn heard(work: &mut Option<Self>) -> Heard {
        let Some(work) = work else {
            return std::future::pending().await;
        };
        tokio::select! {
            biased;
            Some(news) = work.news.recv() => Heard::News(news),
            done = &mut work.done => Heard::Done(came(done)),
        }
    }

    /// Stop the work, for `reason`, answering what the process exits with.
    ///
    /// What is being opened can only be put away once it is open, so that is waited for.
    /// Why it did not open is no news to somebody who no longer wants it.
    async fn abandon(self, caps: &Capabilities, reason: TurnReason, again: &mut Again) -> u8 {
        drop(self.awaited);
        let what = match self.settled {
            true => "closing the session you left",
            false => "acting on your trust answer",
        };
        see_out(what, again, async {
            match came(self.done.await) {
                Ok(Some(ready)) => ready.close(caps, reason).await,
                Ok(None) | Err(_) => exit_code(reason),
            }
        })
        .await
    }
}

/// How long a wait with nothing on screen goes on before the person is told of it.
const PATIENCE: Duration = Duration::from_secs(1);

/// Hears the person who is tired of waiting for a surface that is being left.
pub(crate) struct Again {
    watcher: Option<SignalWatcher>,
    /// Whether the terminal went, of which the signal can still be on its way: that is why
    /// the surface is left and not somebody who will not wait.
    owed: bool,
}

impl Again {
    /// Listen from now on. `went` is whether the terminal was lost.
    pub(crate) fn install(went: bool) -> Self {
        Self {
            watcher: SignalWatcher::install(),
            owed: went,
        }
    }

    /// Wait for somebody to say that they will not wait, for ever if nobody can.
    async fn heard(&mut self) {
        if let Some(watcher) = &mut self.watcher {
            while let Some(signal) = watcher.recv().await {
                let is_the_loss = signal == ShutdownSignal::Hangup;
                if !(is_the_loss && std::mem::take(&mut self.owed)) {
                    return;
                }
            }
        }
        std::future::pending().await
    }
}

/// Do `work` for somebody who has left, and say that servo is still doing `what` once
/// that has taken long enough to wonder at.
///
/// The next signal `again` hears ends the process, as a second one ends `servo run`:
/// nobody reads [`Signals`] any more, and what a signal does by itself is gone with it.
pub(crate) async fn see_out<T>(what: &str, again: &mut Again, work: impl Future<Output = T>) -> T {
    let told = async {
        tokio::time::sleep(PATIENCE).await;
        // Not `eprintln`, which panics once the terminal is gone.
        let _ = writeln!(
            io::stderr(),
            "servo is still {what}; press Ctrl+C to stop waiting"
        );
        std::future::pending().await
    };
    let stopped = async {
        again.heard().await;
        std::process::exit(exit_code(TurnReason::Interrupted).into())
    };
    tokio::select! {
        biased;
        done = work => done,
        done = stopped => done,
        done = told => done,
    }
}

/// What the work came to. A panic in it goes on here, as it would have in the loop.
fn came(
    done: std::result::Result<Result<Option<Box<Ready>>>, tokio::task::JoinError>,
) -> Result<Option<Box<Ready>>> {
    done.unwrap_or_else(|error| match error.try_into_panic() {
        Ok(panic) => std::panic::resume_unwind(panic),
        Err(error) => Err(Error::Other(format!("the start did not finish: {error}"))),
    })
}

/// Settle the project, open the session, and read its log into an app that is ready to go
/// up.
///
/// Only finding out what the project is can be abandoned, which changes nothing. What the
/// person then answers is written down by the host, and a session half open may hold a
/// lock, a worktree or a process: both are always seen through, and whoever waits for
/// this closes the session.
async fn prepare(
    caps: Capabilities,
    mut start: FrontendStart,
    project: Project,
    key_warnings: Vec<Warning>,
    news: mpsc::UnboundedSender<News>,
    mut left: oneshot::Receiver<()>,
) -> Result<Option<Box<Ready>>> {
    // The first fenced block of a reply must not pay for the syntax set on a frame's
    // path, and building it overlaps with the rest of this. A session with nothing in it
    // has no use for it before its first turn, and it is megabytes.
    let warming = start
        .resume
        .is_some()
        .then(|| tokio::task::spawn_blocking(crate::markdown::warm_syntaxes));
    if let Some(from) = start.import.take() {
        let (done, came) = oneshot::channel();
        let _ = news.send(News::Import(from, done));
        return came.await.unwrap_or(Ok(())).map(|()| None);
    }
    let settled = match caps.control.as_deref() {
        Some(control) => settle(control, &project, &news, &mut left).await?,
        None => Some((StartupAnswer::proceed(), false)),
    };
    let Some((answer, declined)) =
        settled.filter(|(answer, _)| answer.proceed && still_awaited(&mut left))
    else {
        return Ok(None);
    };
    let mut said = None;
    if let Some(providers) = &caps.providers
        && start.model.is_none()
        && start.resume.is_none()
        // A config that cannot be read is what opening the session says.
        && providers.needs_setup().await.unwrap_or(false)
    {
        let (done, set_up) = oneshot::channel();
        let _ = news.send(News::Setup(Arc::clone(providers), done));
        let there = match set_up.await {
            Ok(set_up) => set_up?,
            Err(_) => None,
        };
        let Some(there) = there.filter(|_| still_awaited(&mut left)) else {
            return Ok(None);
        };
        said = there.said;
    }
    if start.setup {
        return Ok(None);
    }
    let _ = news.send(News::Settled);
    if let Some(presentation) = answer.presentation {
        start.presentation = presentation;
    }
    let Opened {
        session,
        mut warnings,
        notes,
        agent,
        ..
    } = open(&*caps.sessions, &start, &here()?).await?;
    if let Some(warming) = warming {
        let _ = warming.await;
    }
    warnings.extend(answer.warnings);
    warnings.extend(key_warnings);
    let mut ready = match read(Arc::clone(&session), &start, &warnings).await {
        Ok(ready) => ready,
        // The manager holds the closer, so a session returned without one keeps its
        // teardown, and whatever runs at the end of a session, from happening.
        Err(error) => {
            let _ = caps.sessions.leave(session, EndReason::Error).await;
            return Err(error);
        }
    };
    // The session's own plugins are what its first frame must show. A host that cannot
    // say leaves what settling the project came to, and that leaves what was installed.
    let surfaces = caps.surfaces.as_deref();
    ready.declined = declined;
    ready.agent = agent;
    // What the start asked for and did, such as the worktree it made.
    if !notes.is_empty() {
        ready.app.feedback(notes.join("\n"));
    }
    if let Some(said) = said {
        ready.app.feedback(said);
    }
    let session = &ready.session;
    ready.commands = surfaces
        .and_then(|surfaces| surfaces.slash_commands(session))
        .or(answer.commands);
    ready.adornments = surfaces
        .and_then(|surfaces| surfaces.prompt_adornments(session))
        .or(answer.prompt_adornments);
    ready.statuses = surfaces
        .and_then(|surfaces| surfaces.statuses(session))
        .or(answer.statuses);
    ready.dictations = surfaces
        .and_then(|surfaces| surfaces.dictations(session))
        .or(answer.dictations);
    Ok(Some(Box::new(ready)))
}

/// Decide what the project may bring, asking the person when the host has to, and say
/// whether they declined. `None` when they are not there to answer.
async fn settle(
    control: &dyn SessionControl,
    project: &Project,
    news: &mpsc::UnboundedSender<News>,
    left: &mut oneshot::Receiver<()>,
) -> Result<Option<(StartupAnswer, bool)>> {
    let asked = async {
        match project {
            Project::OfStart => control.startup().await,
            Project::At(dir) => control.startup_in(dir).await,
            Project::Settled => Ok(StartupStep::ready(StartupAnswer::proceed())),
        }
    };
    let step = tokio::select! {
        biased;
        _ = left => return Ok(None),
        step = asked => step?,
    };
    let question = match step {
        StartupStep::Ready(answer) => return Ok(Some((*answer, false))),
        StartupStep::Ask(question) => question,
        // It may be something a person has to agree to, so no session is opened.
        _ => {
            return Err(Error::Invalid(
                "this surface does not know what the start asks for".to_owned(),
            ));
        }
    };
    let (answer, answered) = oneshot::channel();
    let _ = news.send(News::Asked(question, answer));
    match answered.await {
        Ok(accept) => Ok(Some((control.answer_startup(accept).await?, !accept))),
        Err(_) => Ok(None),
    }
}

/// Whether somebody still waits for the work.
fn still_awaited(left: &mut oneshot::Receiver<()>) -> bool {
    matches!(left.try_recv(), Err(oneshot::error::TryRecvError::Empty))
}

/// Read `session` into an app for it.
///
/// The view is rebuilt from the committed events, because the transcript says what was
/// said but not how each command ended or where its output went.
async fn read(
    session: Arc<dyn SessionHandle>,
    start: &FrontendStart,
    warnings: &[Warning],
) -> Result<Ready> {
    let folded = std::time::Instant::now();
    let (mut app, stream) = join(
        &*session,
        start.model.as_deref(),
        warnings,
        start.machine.clone().map(Arc::new),
    )
    .await?;
    app.set_theme(start.theme.clone());
    app.present(&start.presentation);
    Beside::of(&*session).show(&mut app);
    Ok(Ready {
        session,
        stream,
        app,
        folded,
        commands: None,
        adornments: None,
        statuses: None,
        dictations: None,
        declined: false,
        agent: None,
    })
}

#[cfg(test)]
pub(crate) mod tests;
