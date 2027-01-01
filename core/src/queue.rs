//! The messages a person sent that the model has not read yet, as a surface sees them.
//!
//! What waits is in two places: turns queued behind the running one, which the session's
//! handles share with the task that drives it, and input steered into the running turn,
//! which is in its inbox ([`Steering`](crate::steer::Steering)). A surface wants one list, and
//! one that joins late wants it as it stands. Both places therefore keep a [`Board`]
//! up to date, and the board tells the session's stream each time it changes.
//!
//! The board only describes. What a message is taken back from is still the queue or
//! the inbox, so the answer to "has the model read it" has one owner. Each of them
//! takes a message off the board in the same hold of its own lock that removes it, so
//! what is listed can be taken back.
//!
//! What still waited when the session was last open is on the board as well, in a list of
//! its own. It is in neither place: nothing reads it until a person sends it.
//!
//! The board also writes the log's account of a message that waits, since it has both
//! the name and the redacted text. A message is in the log before anything can read it
//! and before its sender is told that it was taken.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use servo_agent_plugin_sdk::view::NamedFile;
use servo_agent_plugin_sdk::{
    Attachment, BlobRef, CommittedPayload, ContentPart, Error, Event, EventPayload, Excerpt, Input,
    LineRange, OutsideText, QueueId, QueuedFile, QueuedInput, Result, TransientPayload, TurnId,
    UnsentInput, Withdrawal,
};

use crate::events::Emitter;
use crate::keyed;
use crate::names;
use crate::plugins::without_notices;
use crate::session::{BlobStore, blocking, store_error, stored_attachment};
use crate::steer::Accepted;

/// The list of what waits, shared by the queue and the inbox.
#[derive(Clone, Default)]
pub(crate) struct Board {
    lists: Arc<Mutex<Lists>>,
    /// Where a change is told, or nothing for a session nobody watches.
    told: Option<Told>,
    /// Whether a turn waits that reads what another session said, which is no message.
    brings: Arc<OnceLock<Box<dyn Fn() -> bool + Send + Sync>>>,
}

/// The session a board speaks for.
#[derive(Clone)]
struct Told {
    emitter: Emitter,
    /// What a message says to a reader that did not type it.
    redact: Arc<dyn Fn(&str) -> String + Send + Sync>,
    /// Writes what a log has to begin with, for a message that waits in a session with no
    /// turn yet.
    begin: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct Lists {
    /// How many messages have been named.
    named: u64,
    /// In the running turn's inbox, which reads them before any queued turn runs.
    steered: Vec<QueuedInput>,
    /// Turns of their own.
    queued: Vec<QueuedInput>,
    /// Left from when the session was last open, for a person to decide about.
    unsent: Vec<Described>,
    /// Where each message that is not its owner's came from, also once it was read: what
    /// a message is does not change with where it waits.
    outside: BTreeMap<QueueId, String>,
    /// The messages that their senders named, with the turn that each was to be read in and
    /// whether that was running. A repeat is answered with it.
    sent: BTreeMap<QueueId, (TurnId, bool)>,
}

impl fmt::Debug for Board {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lists = self.lists();
        f.debug_struct("Board")
            .field("steered", &lists.steered.len())
            .field("queued", &lists.queued.len())
            .field("unsent", &lists.unsent.len())
            .finish_non_exhaustive()
    }
}

impl Board {
    /// A board that tells `emitter` each change, with the text passed through `redact`,
    /// and has `begin` start a log that is still empty.
    pub(crate) fn telling(
        emitter: Emitter,
        redact: impl Fn(&str) -> String + Send + Sync + 'static,
        begin: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            lists: Arc::default(),
            brings: Arc::default(),
            told: Some(Told {
                emitter,
                redact: Arc::new(redact),
                begin: Arc::new(begin),
            }),
        }
    }

    /// List what `left` says was not sent, and go on naming messages from there.
    pub(crate) fn restore(&self, left: Left) {
        self.change(|lists| {
            lists.named = left.named;
            lists.sent = left.sent;
            let outside = left.messages.iter();
            let outside = outside.filter_map(|left| Some((left.id.clone(), left.from.clone()?)));
            lists.outside = outside.collect();
            lists.unsent = left.messages;
            !lists.unsent.is_empty()
        });
    }

    /// Where the message `id` came from, if that is not its owner.
    pub(crate) fn outside(&self, id: &QueueId) -> Option<String> {
        self.lists().outside.get(id).cloned()
    }

    /// Have [`has_one_of_a_session`](Self::has_one_of_a_session) ask `brings` too, which locks
    /// the queue of turns.
    pub(crate) fn brought_by(&self, brings: impl Fn() -> bool + Send + Sync + 'static) {
        let _ = self.brings.set(Box::new(brings));
    }

    /// Whether something that another session wrote waits to be read, or for the owner to say
    /// whether it is sent after all.
    pub(crate) fn has_one_of_a_session(&self) -> bool {
        if self.brings.get().is_some_and(|brings| brings()) {
            return true;
        }
        let lists = self.lists();
        let waiting = lists.steered.iter().chain(&lists.queued);
        let waiting = waiting.filter_map(|message| lists.outside.get(&message.id));
        let unsent = lists.unsent.iter().filter_map(|left| left.from.as_ref());
        let mut from = waiting.chain(unsent);
        from.any(|from| servo_agent_plugin_sdk::sending_session(from).is_some())
    }

    /// The turn that the message its sender called `id` was to be read in, and whether it was
    /// steered into it, if there was one.
    pub(crate) fn sent(&self, id: &QueueId) -> Option<(TurnId, bool)> {
        self.lists().sent.get(id).cloned()
    }

    /// The unsent message `id`, if nobody has decided about it.
    pub(crate) fn unsent(&self, id: &QueueId) -> Option<Described> {
        let lists = self.lists();
        lists.unsent.iter().find(|left| left.id == *id).cloned()
    }

    /// Take the unsent message `id` to be sent. `false` when somebody else has decided
    /// about it.
    pub(crate) fn claim(&self, id: &QueueId) -> bool {
        self.change(|lists| lists.claim(id))
    }

    /// Take the unsent message `id` away and record `why`, as [`claim`](Self::claim).
    pub(crate) fn withdraw_unsent(&self, id: &QueueId, why: Withdrawal) -> bool {
        self.change(|lists| {
            let claimed = lists.claim(id);
            if claimed {
                self.strike(id, why);
            }
            claimed
        })
    }

    /// Describe `message` by the name it has, or give it one, before it is known where it
    /// will wait.
    pub(crate) fn describe(&self, message: &Accepted) -> Described {
        let named = message.queue_id.as_ref();
        let named = named.or(message.input.send_id.as_ref());
        let id = named.cloned().unwrap_or_else(|| {
            let mut lists = self.lists();
            lists.named += 1;
            QueueId::from(format!("{NAMED}{}", lists.named))
        });
        let redacted = |text: &String| match &self.told {
            Some(told) => (told.redact)(text),
            None => text.clone(),
        };
        let text = redacted(&message.input.text);
        let typed = message.input.typed.as_ref().map(redacted);
        let keyed = keyed::of(&message.input, typed.as_deref().unwrap_or(&text));
        let from = message.input.from.as_ref();
        let from = from.map(|from| without_notices(&redacted(from)));
        if let Some(from) = &from {
            self.lists().outside.insert(id.clone(), from.clone());
        }
        let excerpts = message.input.excerpts.iter().map(|excerpt| {
            let mut excerpt = excerpt.clone();
            excerpt.text = without_notices(&redacted(&excerpt.text));
            excerpt
        });
        let beside = message.input.beside.iter().map(|outside| {
            let mut outside = outside.clone();
            outside.from = without_notices(&redacted(&outside.from));
            outside.text = without_notices(&redacted(&outside.text));
            outside
        });
        Described {
            id,
            expand: names::moved(&message.input.text, &text, &message.input.expand),
            excerpts: excerpts.collect(),
            beside: beside.collect(),
            text,
            files: message.files.clone(),
            sizes: message
                .input
                .attachments
                .iter()
                .map(|file| file.bytes().len() as u64)
                .collect(),
            front: message.input.front,
            typed,
            keyed,
            from,
        }
    }

    /// Write to the log that `message` waits for the turn `reader`, `steering` it because it
    /// runs or opening it. An error when the log did not take it, and then it is not safe.
    pub(crate) fn record(
        &self,
        message: &Described,
        steering: bool,
        reader: &TurnId,
    ) -> Result<()> {
        let Some(told) = &self.told else {
            return Ok(());
        };
        (told.begin)();
        told.emitter.commit(CommittedPayload::MessageQueued {
            queue_id: message.id.clone(),
            text: message.text.clone(),
            attachments: message.files.clone(),
            expand: message.expand.clone(),
            keyed: message.keyed.clone(),
            excerpts: message.excerpts.clone(),
            beside: message.beside.clone(),
            steering,
            front: message.front && !steering,
            from: message.from.clone(),
            typed: message.typed.clone(),
            reader: (!is_own(&message.id)).then(|| reader.clone()),
        });
        if let Some(failure) = told.emitter.failure() {
            return Err(store_error(failure));
        }
        if !is_own(&message.id) {
            let first = (reader.clone(), steering);
            self.lists().sent.insert(message.id.clone(), first);
        }
        Ok(())
    }

    /// The message waits as `turn`, behind every other or ahead of them.
    pub(crate) fn queued(&self, message: Described, turn: TurnId) {
        self.change(|lists| {
            let at = if message.front { 0 } else { lists.queued.len() };
            lists.queued.insert(at, message.reading_in(turn, false));
            true
        });
    }

    /// The message waits in the inbox of the running `turn`.
    pub(crate) fn steered(&self, message: Described, turn: TurnId) {
        self.change(|lists| {
            lists.steered.push(message.reading_in(turn, true));
            true
        });
    }

    /// The running turn ended without reading these, so each is a turn of its own
    /// now, ahead of what was queued and in the order given. The stream is told of each.
    pub(crate) fn requeued(&self, messages: Vec<(QueueId, TurnId)>) {
        self.change(|lists| {
            let mut ahead: Vec<QueuedInput> = Vec::new();
            for (id, turn_id) in messages {
                if let Some(at) = lists.steered.iter().position(|waits| waits.id == id) {
                    let mut waits = lists.steered.remove(at);
                    let from_turn = std::mem::replace(&mut waits.turn_id, turn_id.clone());
                    if let Some(told) = &self.told {
                        told.emitter
                            .transient(TransientPayload::SteeringRequeued { from_turn, turn_id });
                    }
                    waits.steering = false;
                    ahead.push(waits);
                }
            }
            let moved = !ahead.is_empty();
            lists.queued.splice(0..0, ahead);
            moved
        });
    }

    /// The message will not be sent, and the log says `why`.
    pub(crate) fn withdrawn(&self, id: &QueueId, why: Withdrawal) {
        self.strike(id, why);
        self.settled(id);
    }

    fn strike(&self, id: &QueueId, why: Withdrawal) {
        if let Some(told) = &self.told {
            told.emitter.commit(CommittedPayload::MessageWithdrawn {
                queue_id: id.clone(),
                why,
            });
        }
    }

    /// The message is off the queue, and its record says or will say how. One that is not
    /// listed changes nothing.
    pub(crate) fn settled(&self, id: &QueueId) {
        self.change(|lists| {
            let waited = lists.len();
            lists.steered.retain(|waits| waits.id != *id);
            lists.queued.retain(|waits| waits.id != *id);
            lists.len() != waited
        });
    }

    /// The session ended, and nothing will be read.
    pub(crate) fn clear(&self) {
        self.change(|lists| {
            let waited = lists.len() + lists.unsent.len();
            lists.steered.clear();
            lists.queued.clear();
            lists.unsent.clear();
            waited > 0
        });
    }

    /// Make a change, tell of it if `make` says there was one, and say so here too.
    fn change(&self, make: impl FnOnce(&mut Lists) -> bool) -> bool {
        // Told under the lock: two changes that raced would otherwise reach the
        // stream in the other order, and a surface keeps the last list it was given.
        let mut lists = self.lists();
        let changed = make(&mut lists);
        if changed && let Some(told) = &self.told {
            told.emitter.transient(TransientPayload::QueueChanged {
                queue: lists.all(),
                unsent: lists.unsent.iter().map(Described::unsent).collect(),
            });
        }
        changed
    }

    fn lists(&self) -> MutexGuard<'_, Lists> {
        self.lists.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Lists {
    fn len(&self) -> usize {
        self.steered.len() + self.queued.len()
    }

    fn claim(&mut self, id: &QueueId) -> bool {
        let at = self.unsent.iter().position(|left| left.id == *id);
        at.map(|at| self.unsent.remove(at)).is_some()
    }

    fn all(&self) -> Vec<QueuedInput> {
        self.steered.iter().chain(&self.queued).cloned().collect()
    }
}

/// What every message's name starts with, before its number.
const NAMED: &str = "queue_";

/// Whether the session named the message `id` itself.
pub(crate) fn is_own(id: &QueueId) -> bool {
    id.as_str().starts_with(NAMED)
}

/// The messages that waited at the end of a log.
#[derive(Clone, Debug, Default)]
pub(crate) struct Left {
    /// The highest number a message was named by.
    named: u64,
    /// In the order they would have been read.
    pub(crate) messages: Vec<Described>,
    /// As in [`Lists::sent`], of all that were ever sent.
    sent: BTreeMap<QueueId, (TurnId, bool)>,
}

impl Left {
    /// What `events` say was still waiting after the last of them.
    pub(crate) fn by(events: &[Event]) -> Self {
        let mut left = Self::default();
        // How many of the first ones wait in the running turn's inbox, which is read
        // before the queue.
        let mut steered = 0;
        for event in events {
            match &event.payload {
                EventPayload::MessageQueued {
                    queue_id,
                    text,
                    attachments,
                    expand,
                    keyed,
                    excerpts,
                    beside,
                    steering,
                    front,
                    from,
                    typed,
                    reader,
                } => {
                    if let Some(reader) = reader {
                        let first = (reader.clone(), *steering);
                        left.sent.insert(queue_id.clone(), first);
                    }
                    // An unsent one that was sent behind a turn is queued again, at its
                    // new place.
                    left.remove(queue_id, &mut steered);
                    let number = queue_id.as_str().strip_prefix(NAMED);
                    let number = number.and_then(|number| number.parse().ok());
                    left.named = left.named.max(number.unwrap_or_default());
                    let at = if *steering || *front {
                        steered
                    } else {
                        left.messages.len()
                    };
                    steered += usize::from(*steering);
                    let message = Described {
                        id: queue_id.clone(),
                        text: text.clone(),
                        // A log can be edited, and these are cut out of the text.
                        expand: names::held(text, expand.clone()),
                        keyed: keyed::held(typed.as_deref().unwrap_or(text), keyed),
                        excerpts: excerpts.clone(),
                        beside: beside.clone(),
                        files: attachments.clone(),
                        sizes: Vec::new(),
                        front: *front,
                        from: from.clone(),
                        typed: typed.clone(),
                    };
                    left.messages.insert(at, message);
                }
                EventPayload::UserMessage {
                    queue_id: Some(id), ..
                }
                | EventPayload::OutsideMessage {
                    queue_id: Some(id), ..
                }
                | EventPayload::MessageWithdrawn { queue_id: id, .. } => {
                    left.remove(id, &mut steered);
                }
                // What the turn left unread is queued ahead of the others.
                EventPayload::TurnFinished { .. } => steered = 0,
                _ => {}
            }
        }
        left
    }

    /// Say how large each file is that `blobs` still has.
    pub(crate) fn measure(&mut self, blobs: &dyn BlobStore) {
        for message in &mut self.messages {
            let sizes = message.stored();
            let sizes = sizes.map(|(_, _, blob)| blobs.size(blob).unwrap_or_default());
            message.sizes = sizes.collect();
        }
    }

    fn remove(&mut self, id: &QueueId, steered: &mut usize) {
        if let Some(at) = self.messages.iter().position(|left| left.id == *id) {
            self.messages.remove(at);
            *steered -= usize::from(at < *steered);
        }
    }
}

/// A message that has a name, and is not in the queue yet or not any more.
#[derive(Clone, Debug)]
pub(crate) struct Described {
    pub(crate) id: QueueId,
    text: String,
    /// Where its names are in `text`.
    expand: Vec<Range<usize>>,
    /// What of `typed`, or else of `text`, came from the keyboard.
    keyed: Vec<Range<usize>>,
    excerpts: Vec<Excerpt>,
    /// What goes with it and is not its owner's.
    beside: Vec<OutsideText>,
    files: Vec<ContentPart>,
    /// How large each of `files` is.
    sizes: Vec<u64>,
    /// Whether it goes ahead of what is queued.
    front: bool,
    /// Where it came from, when it is not its owner's.
    from: Option<String>,
    /// The line as its owner typed it, when `text` is not that.
    typed: Option<String>,
}

impl Described {
    fn reading_in(self, turn: TurnId, steering: bool) -> QueuedInput {
        let files = self.described_files();
        QueuedInput::new(self.id.clone(), turn, self.shown())
            .with_steering(steering)
            .with_attachments(called(&files))
            .with_files(files)
            .with_excerpts(self.selected())
            .with_expand(self.expand)
    }

    /// The message as it can be sent or edited again, with its files read from `blobs`.
    pub(crate) async fn reread(self, blobs: Option<Arc<dyn BlobStore>>) -> Result<Input> {
        let mut input = Input::new(self.text.clone())
            .with_expand(self.expand.clone())
            .with_keyed(self.keyed.clone())
            .with_excerpts(self.excerpts.clone())
            .with_from(self.from.clone())
            .with_beside(self.beside.clone());
        input.typed.clone_from(&self.typed);
        if self.files.is_empty() {
            return Ok(input);
        }
        let blobs = blobs.ok_or_else(|| {
            Error::Other("this session has no blob store, so its attachments are gone".to_owned())
        })?;
        let read = move || {
            let files = self.stored().map(|(name, _, blob)| {
                stored_attachment(blobs.as_ref(), blob).map(|bytes| Attachment::new(name, bytes))
            });
            files.collect::<Result<Vec<_>>>()
        };
        Ok(input.with_attachments(blocking(read).await?))
    }

    fn unsent(&self) -> UnsentInput {
        let files = self.described_files();
        UnsentInput::new(self.id.clone(), self.shown())
            .with_attachments(called(&files))
            .with_files(files)
            .with_expand(self.expand.clone())
            .with_excerpts(self.selected())
    }

    /// Which lines of files go with it, without what they say.
    fn selected(&self) -> Vec<NamedFile> {
        let selected = self.excerpts.iter().map(|excerpt| {
            let range = LineRange::from(excerpt);
            let lines = range.last.saturating_sub(range.first).saturating_add(1);
            let lines = usize::try_from(lines).unwrap_or(usize::MAX);
            NamedFile::new(&excerpt.path, lines, None).with_range(Some(range))
        });
        selected.collect()
    }

    /// What a list of what waits says of it. Whoever reads that is told what is not their
    /// own.
    fn shown(&self) -> String {
        match &self.from {
            Some(from) => format!("from {from}: {}", self.text),
            None => self.text.clone(),
        }
    }

    /// What a list of what waits says of its files.
    fn described_files(&self) -> Vec<QueuedFile> {
        let sizes = self.sizes.iter().copied().chain(std::iter::repeat(0));
        let files = self.stored().zip(sizes);
        let files = files.map(|((name, kind, blob), bytes)| {
            let hash = blob.as_str();
            QueuedFile::new(name)
                .with_kind(kind.to_owned())
                .with_bytes(bytes)
                .with_sha256(hash.strip_prefix("sha256:").unwrap_or(hash).to_owned())
        });
        files.collect()
    }

    /// The name and the media type of each of its files, and where the bytes are.
    fn stored(&self) -> impl Iterator<Item = (&str, &str, &BlobRef)> {
        self.files.iter().filter_map(|part| match part {
            ContentPart::Document {
                name,
                blob,
                media_type,
            }
            | ContentPart::Audio {
                name,
                blob,
                media_type,
            } => Some((name.as_str(), media_type.as_str(), blob)),
            ContentPart::Image {
                name,
                blob,
                media_type,
            } => Some((
                name.as_deref().unwrap_or_default(),
                media_type.as_str(),
                blob,
            )),
            _ => None,
        })
    }
}

/// What `files` are called.
fn called(files: &[QueuedFile]) -> Vec<String> {
    files.iter().map(|file| file.name.clone()).collect()
}

#[cfg(test)]
mod tests;
