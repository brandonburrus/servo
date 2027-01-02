//! Keeping a host's file right while its session changes.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use futures::{FutureExt as _, StreamExt as _};
use servo_agent_core::host::{HostFile, HostRecord, HostState};
use servo_agent_core::rfc3339_millis;
use servo_agent_plugin_sdk::{
    Activity, AttentionKind, BrowserLink, CallId, Ended, Event, EventPayload, EventStream,
    OwnerNeed, SessionHandle, StreamItem, TransientPayload, TurnReason, WatchFrom,
    question_in_brief,
};
use tokio::time::{Instant, MissedTickBehavior};

use super::notify::Telling;

/// How often the session is looked at. The file is written only when what it says is no
/// longer so, which the events of a turn mostly do not change.
const LOOK: Duration = Duration::from_millis(250);

/// How far apart two changes of only the words in the file are at least.
const WORDS_APART: Duration = Duration::from_secs(1);

/// A host's file, until it is removed. Nothing writes it again after that.
pub(super) type Kept = Arc<Mutex<Option<HostFile>>>;

/// The time as a host file has it.
pub(super) fn now() -> String {
    rfc3339_millis(SystemTime::now())
}

/// What a host knows of its session that the session does not.
pub(super) struct Beside {
    /// How many surfaces it is served to.
    pub(super) surfaces: Box<dyn Fn() -> usize + Send + Sync>,
    /// Whether any of them has it in view.
    pub(super) attended: Box<dyn Fn() -> bool + Send + Sync>,
    /// Whether it is being ended.
    pub(super) closing: Box<dyn Fn() -> bool + Send + Sync>,
    /// Keeps how the work ended while no surface showed it.
    pub(super) ended: Arc<dyn Fn(Ended) + Send + Sync>,
    /// What a plugin waits for the owner with.
    pub(super) needs: Box<dyn Fn() -> Option<OwnerNeed> + Send + Sync>,
    /// The browser that its commands use.
    pub(super) browser: BrowserLink,
}

/// Keep `file`, which says `record`, right until `session` is over, with what the host knows
/// `beside` it. While nobody has it in view, the file says what wants the owner's attention, and
/// while there is no surface, they hear of it by `telling`.
pub(super) async fn keep(
    file: Kept,
    mut record: HostRecord,
    session: Arc<dyn SessionHandle>,
    beside: Beside,
    mut telling: Telling,
) {
    let Beside {
        surfaces,
        attended,
        closing,
        ended,
        needs,
        browser,
    } = beside;
    let mut look = tokio::time::interval(LOOK);
    look.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut from = WatchFrom::Newest(1);
    let mut events: Option<EventStream> = None;
    let mut doing = Doing::default();
    // When the work ended with nobody there, until that is kept.
    let mut over: Option<(String, AttentionKind)> = None;
    let mut worded = None;
    loop {
        tokio::select! {
            item = next_of(&mut events) => {
                if let Some(StreamItem::Event { event, .. }) = &item {
                    telling.follow(&event.payload);
                }
                match item {
                    Some(item) if !attended() => {
                        hear(&mut telling, &mut over, &*session, &item, surfaces() > 0);
                    }
                    Some(_) => {}
                    None => events = None,
                }
                continue;
            }
            _ = look.tick() => {}
        }
        let waiting = match session.watch(from).await {
            Ok(watched) => {
                from = WatchFrom::After(watched.moment.position);
                events.get_or_insert(watched.events);
                doing.follow(&watched.moment.page.events);
                watched.moment.waiting
            }
            Err(_) => Vec::new(),
        };
        let activity = session.activity();
        let (shown, in_view, need) = (surfaces(), attended(), needs());
        let mut next = HostRecord {
            title: session.title().map(|title| session.redact_text(&title)),
            agents: u32::try_from(session.agent_load().running).unwrap_or(u32::MAX),
            surfaces: u32::try_from(shown).unwrap_or(u32::MAX),
            attended: in_view,
            waits_for: session.waits_for(),
            wants_browser: browser.is_wanted(),
            line: match holding_up(&waiting) {
                Some(question) => asks(question),
                None => need.and_then(wants).or_else(|| doing.line(&activity)),
            }
            .map(|line| session.redact_text(&line)),
            news: telling.news(&*session, shown > 0, in_view),
            state: if activity.ended || closing() {
                HostState::Ending
            } else if !waiting.is_empty() || need.is_some() {
                HostState::NeedsYou
            } else if activity.busy || !session.standing().empty {
                HostState::Working
            } else {
                HostState::Idle
            },
            ..record.clone()
        };
        if next.state != record.state {
            next.since = now();
        }
        if let Some((at, kind)) = over.take_if(|_| shown > 0 || !activity.busy)
            && shown == 0
        {
            keep_ended(&ended, at, kind, &doing, &*session).await;
        }
        // What it does in words can change many times a second, and nobody reads that fast.
        if next.line != record.line
            && (next.state, record.state) == (HostState::Working, HostState::Working)
            && worded.is_some_and(|worded: Instant| worded.elapsed() < WORDS_APART)
        {
            next.line.clone_from(&record.line);
        }
        // One that could not be written is tried again at the next look.
        if next != record && write(&file, &next).await {
            if next.line != record.line {
                worded = Some(Instant::now());
            }
            record = next;
        }
        if activity.ended {
            // What it ended with may have come after the last look.
            while let Some(Some(item)) = next_of(&mut events).now_or_never() {
                if let StreamItem::Event { event, .. } = &item {
                    telling.follow(&event.payload);
                }
                if !in_view {
                    hear(&mut telling, &mut over, &*session, &item, shown > 0);
                }
            }
            if let Some((at, kind)) = over.take() {
                keep_ended(&ended, at, kind, &doing, &*session).await;
            }
            telling.finish(&*session).await;
            return;
        }
    }
}

/// The next of `events`, which never comes while there are none.
async fn next_of(events: &mut Option<EventStream>) -> Option<StreamItem> {
    match events {
        Some(events) => events.next().await,
        None => std::future::pending().await,
    }
}

/// Take in `item` if it is something to tell the owner, who does not have the session in view,
/// or says that the work is `over`. A surface can have it open and be `shown` nowhere in front.
fn hear(
    telling: &mut Telling,
    over: &mut Option<(String, AttentionKind)>,
    session: &dyn SessionHandle,
    item: &StreamItem,
    shown: bool,
) {
    if let StreamItem::Event { event, .. } = item
        && let EventPayload::Transient(what) = &event.payload
    {
        if let TransientPayload::Attention { kind, .. } = what
            && !shown
            && matches!(kind, AttentionKind::Finished | AttentionKind::Error)
        {
            *over = Some((now(), kind.clone()));
        }
        telling.happened(session, what, shown);
    }
}

/// Keep that the work of `session` ended `at` that time, and what it came to.
async fn keep_ended(
    ended: &Arc<dyn Fn(Ended) + Send + Sync>,
    at: String,
    kind: AttentionKind,
    doing: &Doing,
    session: &dyn SessionHandle,
) {
    let line = doing.line(&session.activity()).unwrap_or_default();
    let what = Ended::new(at, kind, session.redact_text(&line));
    let ended = Arc::clone(ended);
    // One that cannot be kept is lost: nobody is there to be told of that.
    let _ = tokio::task::spawn_blocking(move || ended(what)).await;
}

/// What the session does in words, as far as its log says.
#[derive(Default)]
struct Doing {
    /// The commands that run, with what the model says they do, the oldest first.
    commands: Vec<(CallId, String)>,
    /// What the last request failed with, until a turn begins or another succeeds.
    error: Option<String>,
}

impl Doing {
    /// Go on with `events`, which the log has since the last ones.
    fn follow(&mut self, events: &[Event]) {
        for event in events {
            match &event.payload {
                EventPayload::ToolStarted {
                    call_id,
                    description,
                    ..
                } => self.commands.push((call_id.clone(), description.clone())),
                EventPayload::ToolFinished { call_id, .. } => {
                    self.commands.retain(|(running, _)| running != call_id);
                }
                EventPayload::ModelError { message, .. } => {
                    self.error = Some(message.clone());
                }
                EventPayload::ModelResponse { .. } => self.error = None,
                EventPayload::TurnStarted { .. } => *self = Self::default(),
                EventPayload::TurnFinished { .. } => self.commands.clear(),
                _ => {}
            }
        }
    }

    /// The command that began last while one runs, and once the session is at rest what it
    /// said last, or failed with.
    fn line(&self, now: &Activity) -> Option<String> {
        if let Some((_, description)) = self.commands.last() {
            return Some(description.clone());
        }
        if now.busy {
            return None;
        }
        let last = now.last.as_ref()?;
        match last.reason {
            TurnReason::Error => self.error.clone(),
            _ => first_words(&last.text),
        }
    }
}

/// The first line of `text` that says something, without the marks of a Markdown heading or
/// list before it.
fn first_words(text: &str) -> Option<String> {
    let marks = |c: char| c.is_whitespace() || matches!(c, '#' | '*' | '-' | '>');
    text.lines()
        .map(|line| line.trim_matches(marks))
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// The oldest question that holds up the work, or else the oldest one.
fn holding_up(waiting: &[Event]) -> Option<&Event> {
    let is_later = |it: &&Event| {
        matches!(
            it.payload,
            EventPayload::QuestionRequested { later: true, .. }
        )
    };
    waiting
        .iter()
        .find(|it| !is_later(it))
        .or_else(|| waiting.first())
}

/// What the owner is asked by `question`, which waits for them, in one line.
fn asks(question: &Event) -> Option<String> {
    match &question.payload {
        EventPayload::PermissionRequested { line, rerun, .. } => Some(match rerun {
            true => format!("Run `{line}` again?"),
            false => format!("Run `{line}`?"),
        }),
        EventPayload::ApprovalRequested { .. } => {
            Some("Run a command again with more access?".to_owned())
        }
        EventPayload::GrantRequested { request, .. } => Some(request.question()),
        EventPayload::QuestionRequested { question, look, .. } => Some(match look.markdown {
            true => question_in_brief(question),
            false => question.clone(),
        }),
        _ => None,
    }
}

/// What a plugin that waits with `need` wants of the owner. A question is one of the
/// session's, and says so itself.
fn wants(need: OwnerNeed) -> Option<String> {
    (need == OwnerNeed::Keychain).then(|| "Unlock the OS keychain".to_owned())
}

/// Write `record`, unless the file was removed, and say whether it is written now.
async fn write(file: &Kept, record: &HostRecord) -> bool {
    let (file, record) = (Arc::clone(file), record.clone());
    let writing = tokio::task::spawn_blocking(move || {
        let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
        file.as_mut()
            .is_some_and(|file| file.update(&record).is_ok())
    });
    writing.await.unwrap_or(false)
}

#[cfg(test)]
mod tests;
