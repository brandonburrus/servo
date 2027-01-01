//! The other sessions of the owner's: finding them, and asking one what it knows.
//!
//! A session that a host has open is asked there (`others/answering.rs`). For any other one the
//! copy is made here, from its log (`others/saved.rs`), so nothing of its folder is loaded and
//! no hook runs. The contract is `spec/tech/session-messages.md`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::connection::{
    AnswerEnd, AskSession, ClientKind, Hello, ReadLimits, ReadRule, SessionAnswer,
};
use servo_agent_plugin_sdk::{
    ASK_PURPOSE, CommittedPayload, Completions, Error, EventPayload, Logged, ModelRef,
    NamedSession, OtherSession, OtherSessions, OthersListed, PathPlaces, PermissionAccess,
    PermissionVerdict, Result, SessionId, WakeOnSession, visit_committed,
};

use crate::aside::{Seed, can_be_copied};
use crate::backup::NO_PRICE;
use crate::child::Hosting;
use crate::config::SessionMessages;
use crate::connection::{Client, Connected, FromHost};
use crate::events::Emitter;
use crate::host::{HostFiles, HostRecord};
use crate::metering::Meter;
use crate::permissions::Permissions;
use crate::session::blocking;
use crate::side_request::Summarizer;
use crate::store::{EVENTS_FILE, SessionStore};

mod answering;
mod command;
mod finding;
mod naming;
mod saved;
mod sending;
mod waiting;

pub(crate) use answering::answer;
pub(crate) use command::{COMMAND, Sessions};
pub(crate) use finding::title_of;
pub(crate) use naming::Named;
pub(crate) use sending::{Held, Taking, arrived, cut, owner_wrote, take_in};
pub(crate) use waiting::News;

use finding::{Finder, Scope};

/// What the copy is asked. The owner approved it word for word, so a change goes to them.
fn frame(question: &str, again: bool) -> String {
    let again = match again {
        true => "Your last try called a command. Answer in words.\n\n",
        false => "",
    };
    format!(
        "Another session of the user's has a question for this one. Answer it from the \
         conversation so far, in one reply, for someone who hasn't seen that conversation. Name \
         files by path. If the conversation doesn't answer it, say so. No command can be run for \
         it.\n\n{again}Question: {question}"
    )
}

/// The other sessions, as the session `hosting` reaches them.
pub(crate) struct Others {
    pub(crate) hosting: Hosting,
    pub(crate) emitter: Emitter,
    pub(crate) own: Summarizer,
}

/// One that was found, with the host that has it.
struct Found {
    session: OtherSession,
    host: Option<HostRecord>,
}

/// Why a host did not answer.
enum Unasked {
    /// Nobody is there who could, so its log is read as that of a saved one.
    ReadLog,
    Failed(Error),
}

#[async_trait]
impl OtherSessions for Others {
    async fn named(&self, name: &str, is_id: bool) -> Result<Vec<NamedSession>> {
        let (finder, name) = (self.finder()?, name.to_owned());
        blocking(move || finder.named(&name, is_id)).await
    }

    async fn complete(&self, typed: &str, all: bool) -> Result<Completions> {
        let (finder, typed, scope) = (self.finder()?, typed.to_owned(), Scope::of(all));
        let matching = blocking(move || finder.matching(&typed, scope)).await?;
        Ok(naming::rows(matching, scope))
    }

    async fn list(&self, all: bool) -> Result<OthersListed> {
        let finder = self.finder()?;
        blocking(move || finder.list(Scope::of(all))).await
    }

    async fn send(&self, id: &str, text: &str, all: bool) -> Result<String> {
        self.send_to(id, text, all).await
    }

    async fn wake_on(
        &self,
        id: &str,
        within: Option<Duration>,
        all: bool,
    ) -> Result<WakeOnSession> {
        self.wake_when_done(id, within, all).await
    }

    async fn ask(&self, id: &str, question: &str, all: bool) -> Result<String> {
        let (finder, id) = (self.finder()?, id.to_owned());
        let found = blocking(move || finder.find(&id, Scope::of(all))).await?;
        // The shell may have put a secret in it that the model never read.
        let question = self.hosting.redaction().redact_text(question);
        let mut call = AskSession::new(self.hosting.id().clone(), question, self.closed()?)
            .with_title(self.title().await);
        let mut is_counted = false;
        let mut asked = self.ask_once(&found, &call, &mut is_counted).await?;
        if asked.end == AnswerEnd::CalledCommand {
            call = call.with_again(true);
            asked = self.ask_once(&found, &call, &mut is_counted).await?;
        }
        let text = self.hosting.redaction().redact_text(asked.text.trim());
        match asked.end {
            AnswerEnd::Complete if text.is_empty() => {
                Err(Error::Other("the answer was empty".to_owned()))
            }
            AnswerEnd::Complete => Ok(text),
            AnswerEnd::CutOff => Ok(format!("{text}\n\n[The answer was cut off here.]")),
            AnswerEnd::Refused => Err(Error::Other(
                "its model declined to answer the question".to_owned(),
            )),
            AnswerEnd::CalledCommand => Err(Error::Other(
                "its model called a command twice in place of answering".to_owned(),
            )),
            _ => Err(Error::Other(text)),
        }
    }
}

impl Others {
    fn messages(&self) -> SessionMessages {
        self.own.providers.session_messages()
    }

    fn home(&self) -> Result<PathBuf> {
        let home = self.own.providers.home();
        home.ok_or_else(|| Error::Invalid("there is no Servo home".to_owned()))
    }

    fn finder(&self) -> Result<Finder> {
        if self.messages().is_off() {
            return Err(Error::Invalid(
                "messages between sessions are turned off".to_owned(),
            ));
        }
        Ok(Finder {
            store: SessionStore::new(self.home()?),
            hosts: HostFiles::new(&self.home()?),
            this: self.hosting.id().clone(),
            cwd: self.hosting.folder().to_path_buf(),
            user_home: self.own.providers.user_home(),
            closed: self.closed()?,
        })
    }

    /// What this session may not read.
    fn closed(&self) -> Result<ReadLimits> {
        let posture = self.hosting.posture();
        limits(
            self.hosting.permissions(),
            self.hosting.read_denied(),
            posture.is_none_or(|posture| posture.sandboxed),
        )
    }

    async fn title(&self) -> Option<String> {
        let (home, id) = (self.home().ok()?, self.hosting.id().clone());
        let title = blocking(move || Ok(title_of(&home, &id))).await.ok()??;
        Some(self.hosting.redaction().redact_text(&title))
    }

    fn meter(&self) -> Meter {
        Meter::new(
            self.emitter.clone(),
            self.hosting.place().tree.clone(),
            self.hosting.id().clone(),
        )
    }

    /// Note that `to` is asked, unless that was done as often as the owner lets it be without
    /// a word from them. Called right before the first request, so a question that is refused
    /// here uses up nothing.
    async fn count(&self, to: &OtherSession, is_counted: &mut bool) -> Result<()> {
        if *is_counted {
            return Ok(());
        }
        // Two questions at once must not both find the last place free.
        static COUNTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _counting = COUNTING.lock().await;
        let limit = self.messages().limit;
        if let Some(dir) = self.hosting.session_dir() {
            let (log, to) = (dir.join(EVENTS_FILE), to.id.clone());
            let asked = blocking(move || questions(&log, &to)).await?;
            if asked >= limit {
                return Err(Error::Invalid(format!(
                    "it was asked {asked} times since the user last wrote, which is the limit: \
                     tell the user what you still need from it"
                )));
            }
        }
        self.emitter
            .commit(CommittedPayload::SessionQuestioned { to: to.id.clone() });
        *is_counted = true;
        Ok(())
    }

    /// Refuse a request that a limit of this session leaves no room for.
    async fn has_room(&self, id: &SessionId) -> Result<()> {
        let tree = &self.hosting.place().tree;
        if let Some(limit) = tree.limit_reached(self.hosting.id()) {
            return Err(Error::Invalid(format!("it was not asked: {limit}")));
        }
        let (store, id) = (SessionStore::new(self.home()?), id.clone());
        let model = blocking(move || store.model_in_use(&id).map_err(unread)).await?;
        let model = ModelRef::new(model.provider, model.model);
        if !tree.counts_cost(self.hosting.id(), &model) {
            return Err(Error::Invalid(format!("it was not asked: {NO_PRICE}")));
        }
        Ok(())
    }

    /// One request, on this session's account.
    async fn ask_once(
        &self,
        found: &Found,
        call: &AskSession,
        is_counted: &mut bool,
    ) -> Result<SessionAnswer> {
        let id = &found.session.id;
        self.has_room(id).await?;
        if let Some(host) = &found.host {
            match self.dial(host).await {
                Ok(client) => {
                    self.count(&found.session, is_counted).await?;
                    match self.ask_host(client, call).await {
                        Ok(answer) => return Ok(answer),
                        Err(Unasked::Failed(error)) => return Err(error),
                        Err(Unasked::ReadLog) => {}
                    }
                }
                Err(Unasked::Failed(error)) => return Err(error),
                Err(Unasked::ReadLog) => {}
            }
        }
        self.ask_saved(found, call, is_counted).await
    }

    async fn dial(&self, host: &HostRecord) -> std::result::Result<(Client, FromHost), Unasked> {
        let home = self.home().map_err(Unasked::Failed)?;
        let stream = match Client::dial(&home, &host.socket, host.pid).await {
            Ok(stream) => stream,
            Err(error @ Error::Invalid(_)) => return Err(Unasked::Failed(error)),
            Err(_) => return Err(Unasked::ReadLog),
        };
        let hello = Hello::new(ClientKind::Script, env!("CARGO_PKG_VERSION"));
        match Client::over(stream, hello).await {
            Ok(Connected::Ready {
                client, from_host, ..
            }) => Ok((client, from_host)),
            Ok(Connected::Incompatible { .. }) => Err(Unasked::ReadLog),
            Err(error) => Err(Unasked::Failed(error)),
        }
    }

    /// Ask the session that `connection` leads to, and count what that used here. A question
    /// that is given up is heard out all the same, or this session would not learn what it
    /// owes for it.
    async fn ask_host(
        &self,
        connection: (Client, FromHost),
        call: &AskSession,
    ) -> std::result::Result<SessionAnswer, Unasked> {
        let (meter, call) = (self.meter(), call.clone());
        let answered = tokio::spawn(async move {
            // What the host tells meanwhile is nothing without `open`, and is held until the
            // answer is here.
            let (client, _from_host) = connection;
            let answer = client.call(call).await?;
            for used in &answer.used {
                meter.used_by_other(ASK_PURPOSE, used);
            }
            Ok::<_, Error>(answer)
        });
        match answered.await {
            Ok(Ok(answer)) => Ok(answer),
            // It is an older Servo.
            Ok(Err(error)) if error.to_string().contains("there is no method") => {
                Err(Unasked::ReadLog)
            }
            Ok(Err(error)) => Err(Unasked::Failed(error)),
            Err(_) => Err(Unasked::Failed(Error::Other(
                "asking it broke down".to_owned(),
            ))),
        }
    }

    async fn ask_saved(
        &self,
        found: &Found,
        call: &AskSession,
        is_counted: &mut bool,
    ) -> Result<SessionAnswer> {
        let folder = PathBuf::from(&found.session.cwd);
        let providers = Arc::clone(&self.own.providers);
        let there = blocking(move || Ok(providers.read_limits_in(&folder))).await?;
        let there = there.ok_or_else(|| {
            Error::Invalid(
                "what it may read could not be found out: the settings of its folder could not \
                 be read"
                    .to_owned(),
            )
        })?;
        let own =
            self.own.aside.get().ok_or_else(|| {
                Error::Invalid("this session cannot ask another one yet".to_owned())
            })?;
        let providers = Arc::clone(&self.own.providers);
        let (store, id) = (SessionStore::new(self.home()?), found.session.id.clone());
        let meter = self.meter();
        let read = move || saved::read(&store, &id, own, providers.as_ref(), meter);
        let saved = blocking(read).await?;
        // The paths were closed only as far as a sandbox closed them.
        let there = match saved::was_confined(&saved.events) {
            true => there,
            false => ReadLimits::new(Vec::new(), there.rules),
        };
        may_be_told(&call.closed, &there)?;
        has_said_something(&saved.events)?;
        self.count(&found.session, is_counted).await?;
        let calls = Arc::new(AtomicBool::new(false));
        let answered = ask_copy(&saved.seed, &saved.events, call, &calls).await;
        match answered {
            Ok((end, text)) => Ok(SessionAnswer::new(end, text, Vec::new())),
            Err(error) => Err(error),
        }
    }
}

/// Have a copy of what `seed` and `events` say answer `call`, in one request.
async fn ask_copy(
    seed: &Seed,
    events: &[servo_agent_plugin_sdk::Event],
    call: &AskSession,
    called: &Arc<AtomicBool>,
) -> Result<(AnswerEnd, String)> {
    use servo_agent_plugin_sdk::ReplyEnd;

    let copy = seed.copy(events, ASK_PURPOSE, Some(Arc::clone(called)))?;
    let answered = copy.ask_detailed(&frame(&call.question, call.again)).await;
    if called.load(Ordering::SeqCst) {
        return Ok((AnswerEnd::CalledCommand, String::new()));
    }
    let answered = answered?;
    let text = copy.session.redact_text(answered.text.trim());
    Ok(match answered.end {
        ReplyEnd::Refused => (AnswerEnd::Refused, text),
        ReplyEnd::Interrupted => (AnswerEnd::Failed, "it was interrupted".to_owned()),
        ReplyEnd::Truncated => (AnswerEnd::CutOff, text),
        _ => (AnswerEnd::Complete, text),
    })
}

fn unread(error: crate::store::StoreError) -> Error {
    Error::Other(error.to_string())
}

/// How often the session whose log is at `path` asked `to` since its owner last wrote.
fn questions(path: &Path, to: &SessionId) -> Result<u64> {
    let mut asked = 0;
    let visited = visit_committed(path, |_, line| {
        if let Logged::Known(event) = Logged::parse_line(line)? {
            match event.payload {
                EventPayload::UserMessage { .. } => asked = 0,
                EventPayload::SessionQuestioned { to: other } if other == *to => asked += 1,
                _ => {}
            }
        }
        Ok::<_, serde_json::Error>(())
    });
    visited
        .map_err(|_| Error::Other("the log of this session could not be read".to_owned()))
        .map(|_| asked)
}

/// What a session with `permissions` may not read, `denied` being the paths that its sandbox
/// closes when it `is_confined`. An error when that is not known.
pub(crate) fn limits(
    permissions: &Permissions,
    denied: Option<Vec<PathBuf>>,
    is_confined: bool,
) -> Result<ReadLimits> {
    let paths = match is_confined {
        true => denied.ok_or_else(|| {
            Error::Invalid("which files are closed to this session is not known".to_owned())
        })?,
        false => Vec::new(),
    };
    Ok(ReadLimits::new(
        paths,
        closing(permissions.current_file_rules().iter()),
    ))
}

/// Those of `rules` that close something to a read.
pub fn closing<'a>(
    rules: impl Iterator<Item = &'a servo_agent_plugin_sdk::FileRule>,
) -> Vec<ReadRule> {
    rules
        .filter(|rule| {
            rule.access == PermissionAccess::Read && rule.verdict != PermissionVerdict::Allow
        })
        .map(|rule| ReadRule::new(rule.pattern.as_str(), rule.verdict))
        .collect()
}

/// Refuse when the session that `there` holds for may read something that `asking` closes to
/// the one that asks, since the answer could quote it.
pub(crate) fn may_be_told(asking: &ReadLimits, there: &ReadLimits) -> Result<()> {
    let is_closed = |path: &PathBuf| there.paths.iter().any(|closed| path.starts_with(closed));
    if let Some(path) = asking.paths.iter().find(|path| !is_closed(path)) {
        return Err(Error::Invalid(format!(
            "it may read {}, which is closed to this session, so its answer could quote that",
            path.display()
        )));
    }
    let holds = |rule: &ReadRule| {
        there.rules.iter().any(|other| {
            other.pattern == rule.pattern
                && (other.verdict == rule.verdict || other.verdict == PermissionVerdict::Deny)
        })
    };
    if let Some(rule) = asking.rules.iter().find(|rule| !holds(rule)) {
        return Err(Error::Invalid(format!(
            "this session has a rule about reading \"{}\" that the other one hasn't, so its answer \
             could quote what the rule closes",
            rule.pattern
        )));
    }
    Ok(())
}

/// Refuse to copy a session in which nothing was said.
fn has_said_something(committed: &[servo_agent_plugin_sdk::Event]) -> Result<()> {
    match can_be_copied(committed) {
        true => Ok(()),
        false => Err(Error::Invalid(
            "nothing was said in it yet, so it can't answer".to_owned(),
        )),
    }
}

/// Whether `folder` is closed to a session of the checkout `root` that `limits` holds for. A
/// rule that cannot be read closes it.
fn is_closed(limits: &ReadLimits, folder: &Path, root: &Path, home: Option<&Path>) -> bool {
    let folder = &folder
        .canonicalize()
        .unwrap_or_else(|_| folder.to_path_buf());
    if limits.paths.iter().any(|closed| folder.starts_with(closed)) {
        return true;
    }
    let places = PathPlaces::new(root, home, &[]);
    // A rule names the folder itself, one above it, or whatever is in it.
    let inside = folder.join("x");
    limits.rules.iter().any(|rule| {
        let glob = servo_agent_plugin_sdk::PathGlob::parse(&rule.pattern);
        let Ok(glob) = glob.and_then(|glob| glob.resolve(&places)) else {
            return true;
        };
        inside.ancestors().any(|path| glob.is_match(path))
    })
}

#[cfg(test)]
mod tests;
