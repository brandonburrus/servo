//! What a session and everything below it spent, read from their logs.
//!
//! The log of each session says which others it started, so the tree is found by reading
//! from the top. A surface asks again after each reply, and a log that has not grown
//! since is not read again.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::{
    ContentPart, EventPayload, MsgId, SessionId, SpendLimits, Usage, outside_words,
};
use servo_agent_plugin_sdk::{
    Error, Estimated, Result, SessionOps, SpendingCost, SpendingEntry, SpendingLimit,
    SpendingLimitKind, SpendingMessage, SpendingReport, SpendingSession, SpendingSource,
    TITLE_PURPOSE,
};

use crate::cost;
use crate::hooks::Config;
use crate::ledger::{self, LedgerError, RequestRecord};
use crate::settings::Limits;
use crate::usage::Tally;

/// The most of a message that names a row, in characters.
const NAME: usize = 200;

/// A trillionth of a dollar times this is a millionth.
const UNITS_PER_MICRO: u64 = 1_000_000;

/// The source that reads the logs.
pub(crate) struct Logs {
    config: Arc<Config>,
    /// What the last report read.
    kept: Arc<Mutex<Kept>>,
}

type Kept = HashMap<SessionId, (Stamp, Arc<Log>)>;

/// What a log had on disk when it was read.
type Stamp = (u64, Option<SystemTime>);

impl Logs {
    pub(crate) fn new(config: Arc<Config>) -> Self {
        Self {
            config,
            kept: Arc::default(),
        }
    }
}

#[async_trait]
impl SpendingSource for Logs {
    fn id(&self) -> &str {
        "logs"
    }

    async fn report(&self, session: &dyn SessionOps) -> Result<SpendingReport> {
        let top = session.id();
        let (config, kept) = (Arc::clone(&self.config), Arc::clone(&self.kept));
        tokio::task::spawn_blocking(move || report(&top, &config, &kept))
            .await
            .map_err(|error| Error::Other(format!("the session logs could not be read: {error}")))?
    }
}

/// What one session's log says.
#[derive(Default)]
struct Log {
    /// Each request, with the message it was made after.
    requests: Vec<(RequestRecord, Option<MsgId>)>,
    messages: Vec<SpendingMessage>,
    started: Vec<Started>,
    /// The cost limit that the person set for it, in millionths of a US dollar.
    chosen: Option<Option<u64>>,
}

/// An agent, or a session that a plugin started.
struct Started {
    agent: Option<String>,
    label: String,
    task: String,
    limits: SpendLimits,
    sessions: Vec<SessionId>,
    /// When it was told what to do, and the message that was after.
    told: Vec<Told>,
}

#[derive(Clone)]
struct Told {
    at: Option<String>,
    message: Option<MsgId>,
}

impl Log {
    fn read(path: &Path) -> std::result::Result<Self, LedgerError> {
        let mut log = Self::default();
        let mut after = Vec::new();
        let mut copied_through = 0;
        let ledger = ledger::read_with(path, |ledger, line| {
            let last = log.messages.last().map(|message| message.id.clone());
            after.resize(ledger.requests.len(), last.clone());
            if !matches!(
                line.kind(),
                Some(
                    "session.created"
                        | "user.message"
                        | "outside.message"
                        | "agent.queued"
                        | "child.spawned"
                        | "budget.changed"
                )
            ) {
                return Ok(());
            }
            let event = line.event()?;
            // What a fork copied is told of where it was copied from.
            let copied = event.seq().is_some_and(|seq| seq <= copied_through);
            let told = Told {
                at: event.ts().map(ToOwned::to_owned),
                message: last,
            };
            match event.payload {
                EventPayload::SessionCreated { forked_from, .. } => {
                    copied_through = forked_from.map_or(0, |from| from.seq);
                }
                EventPayload::UserMessage {
                    msg_id,
                    content,
                    typed,
                    drafted,
                    ..
                } => {
                    let typed = typed.filter(|typed| !drafted && !typed.trim().is_empty());
                    let text = typed.map_or_else(|| words(&content), |typed| cut(&typed));
                    log.messages.push(SpendingMessage::new(msg_id, text));
                }
                EventPayload::OutsideMessage {
                    msg_id, content, ..
                } => {
                    let text = words(outside_words(&content));
                    log.messages.push(SpendingMessage::new(msg_id, text));
                }
                EventPayload::AgentQueued { id, label, spec } if !copied => {
                    match log.started_as(&id) {
                        Some(known) => {
                            known.limits = spec.limits;
                            known.told.push(told);
                        }
                        None => log.started.push(Started {
                            agent: Some(id),
                            label,
                            task: spec.task,
                            limits: spec.limits,
                            sessions: Vec::new(),
                            told: vec![told],
                        }),
                    }
                }
                EventPayload::BudgetChanged { cost_micros } if !copied => {
                    log.chosen = Some(cost_micros);
                }
                EventPayload::ChildSpawned {
                    child_id,
                    spec,
                    agent_id,
                    ..
                } if !copied => match agent_id.as_deref().and_then(|id| log.started_as(id)) {
                    Some(known) => known.sessions.push(child_id),
                    None => log.started.push(Started {
                        agent: agent_id,
                        label: String::new(),
                        task: spec.task,
                        limits: spec.limits,
                        sessions: vec![child_id],
                        told: vec![told],
                    }),
                },
                _ => {}
            }
            Ok(())
        })?;
        log.requests = ledger.requests.into_iter().zip(after).collect();
        // A title is asked for with the first message, and can come after others.
        let first = log.messages.first().map(|message| &message.id);
        for (record, message) in &mut log.requests {
            if record.purpose.as_deref() == Some(TITLE_PURPOSE) {
                *message = first.cloned();
            }
        }
        Ok(log)
    }

    fn started_as(&mut self, id: &str) -> Option<&mut Started> {
        self.started
            .iter_mut()
            .find(|started| started.agent.as_deref() == Some(id))
    }
}

/// The text of a message, with the name of each file where it stands.
fn words(content: &[ContentPart]) -> String {
    let parts = content.iter().map(|part| match part {
        ContentPart::Text { text } => text.clone(),
        ContentPart::Image { name, .. } => format!("[{}]", name.as_deref().unwrap_or("image")),
        ContentPart::Document { name, .. } | ContentPart::Audio { name, .. } => format!("[{name}]"),
        _ => "[file]".to_owned(),
    });
    cut(&parts.collect::<Vec<_>>().join("\n"))
}

fn cut(text: &str) -> String {
    text.trim().chars().take(NAME).collect()
}

/// A session of the tree with what is needed to count it.
struct Counted {
    about: SpendingSession,
    /// The place of the session above it.
    above: Option<usize>,
    limits: Vec<(SpendingLimitKind, u64)>,
    used: Used,
}

/// What counts toward the limits of a session.
#[derive(Clone, Copy, Default)]
struct Used {
    requests: u64,
    tokens: u64,
    cost: u64,
    turns: u64,
    /// Whether there is a model in it with no known price.
    unpriced: bool,
    /// Whether there is a log in it that could not be read.
    unread: bool,
}

impl Used {
    /// Count what a session below this one used. Its turns are its own.
    fn add(&mut self, below: &Self) {
        self.requests = self.requests.saturating_add(below.requests);
        self.tokens = self.tokens.saturating_add(below.tokens);
        self.cost = self.cost.saturating_add(below.cost);
        self.unpriced |= below.unpriced;
        self.unread |= below.unread;
    }

    fn of(&self, kind: SpendingLimitKind) -> Option<u64> {
        if self.unread {
            return None;
        }
        match kind {
            SpendingLimitKind::Cost => (!self.unpriced).then_some(self.cost),
            SpendingLimitKind::Requests => Some(self.requests),
            SpendingLimitKind::Tokens => Some(self.tokens),
            SpendingLimitKind::Turns => Some(self.turns),
            _ => None,
        }
    }
}

/// A session to read next.
struct Next {
    about: SpendingSession,
    above: Option<usize>,
    limits: Vec<(SpendingLimitKind, u64)>,
    /// Which messages of the top session it was working for, and from when. None for the
    /// top session itself, which has the messages.
    told: Option<Vec<Told>>,
}

fn report(top: &SessionId, config: &Config, kept: &Mutex<Kept>) -> Result<SpendingReport> {
    let Some(home) = &config.servo_home else {
        return Err(Error::Other(
            "there is nowhere that sessions are kept".to_owned(),
        ));
    };
    let mut report = SpendingReport::default();
    let mut unpriced = BTreeSet::new();
    let mut tree: Vec<Counted> = Vec::new();
    let mut seen = HashSet::from([top.clone()]);
    let mut messages = Vec::new();
    let mut read = Kept::new();
    let mut next = vec![Next {
        about: SpendingSession::new(top.clone()),
        above: None,
        limits: configured(&config.limits),
        told: None,
    }];
    while let Some(session) = next.pop() {
        let id = session.about.id.clone();
        let log = match of(home, &id, kept) {
            Ok((stamp, log)) => {
                read.insert(id.clone(), (stamp, Arc::clone(&log)));
                log
            }
            Err(error) if session.above.is_none() => {
                return Err(Error::Other(format!(
                    "the log of this session could not be read: {error}"
                )));
            }
            Err(_) => {
                report.unreadable.push(id.clone());
                Arc::new(Log::default())
            }
        };
        let for_message = |at: Option<&str>, own: &Option<MsgId>| match &session.told {
            Some(told) => told_at(told, at),
            None => own.clone(),
        };
        let mut used = entries(
            &mut report.entries,
            &mut unpriced,
            &id,
            &log,
            config,
            |at, own| for_message(at, own),
        );
        used.unread = report.unreadable.last() == Some(&id);
        if session.told.is_none() {
            messages.clone_from(&log.messages);
        }
        // The last to be put on is read first, and the first that was started is to be.
        for started in log.started.iter().rev() {
            let told: Vec<Told> = started
                .told
                .iter()
                .map(|told| Told {
                    at: told.at.clone(),
                    message: for_message(told.at.as_deref(), &told.message),
                })
                .collect();
            for child in started.sessions.iter().rev() {
                if seen.insert(child.clone()) {
                    next.push(Next {
                        about: SpendingSession::new(child.clone())
                            .with_above(Some(id.clone()))
                            .with_label(started.label.clone())
                            .with_task(started.task.clone()),
                        above: Some(tree.len()),
                        limits: given(started.limits),
                        told: Some(told.clone()),
                    });
                }
            }
        }
        tree.push(Counted {
            about: session.about,
            above: session.above,
            limits: match log.chosen {
                Some(cost) => in_place(cost, session.limits),
                None => session.limits,
            },
            used,
        });
    }
    *held(kept) = read;
    // Each one is after the one above it, so from the end everything below is counted.
    for at in (0..tree.len()).rev() {
        let used = tree[at].used;
        if let Some(above) = tree[at].above {
            tree[above].used.add(&used);
        }
    }
    for session in tree {
        for (kind, limit) in session.limits {
            let id = session.about.id.clone();
            let used = session.used.of(kind);
            report
                .limits
                .push(SpendingLimit::new(id, kind, used, limit));
        }
        report.sessions.push(session.about);
    }
    let named: HashSet<&MsgId> = report
        .entries
        .iter()
        .filter_map(|entry| entry.message.as_ref())
        .collect();
    messages.retain(|message| named.contains(&message.id));
    report.messages = messages;
    report.unpriced_models = unpriced.into_iter().collect();
    Ok(report)
}

/// Put what `log` says that the session `id` used at the end of `entries`, and say what of
/// it counts toward a limit.
fn entries(
    entries: &mut Vec<SpendingEntry>,
    unpriced: &mut BTreeSet<String>,
    id: &SessionId,
    log: &Log,
    config: &Config,
    message: impl Fn(Option<&str>, &Option<MsgId>) -> Option<MsgId>,
) -> Used {
    let from = entries.len();
    let mut tally = Tally::default();
    let mut used = Used::default();
    // Models whose provider says what it charged. A reply of theirs that says nothing
    // was not charged for, which is not the same as an unknown price.
    let charging: HashSet<(&str, &str)> = log
        .requests
        .iter()
        .filter(|(record, _)| charge(record).is_some())
        .map(|(record, _)| (record.provider.as_str(), record.model.as_str()))
        .collect();
    for (record, own) in &log.requests {
        let model = format!("{}/{}", record.provider, record.model);
        let price = config.prices.get(&record.provider, &record.model);
        tally.record(0, record, price.as_ref());
        let usage = record.usage.unwrap_or_default();
        let charges = charging.contains(&(record.provider.as_str(), record.model.as_str()));
        let cost = match (charge(record), &price) {
            (Some(charged), _) => Some(SpendingCost::charged(charged)),
            (None, Some(price)) => Some(price.spending_of(usage, record.cache_ttl)),
            (None, None) => charges.then(SpendingCost::default),
        };
        let message = message(record.at.as_deref(), own);
        let known = entries[from..].iter().position(|entry| {
            entry.message == message && entry.model == model && entry.purpose == record.purpose
        });
        let at = known.map_or(entries.len(), |known| from + known);
        if known.is_none() {
            entries.push(
                SpendingEntry::new(id.clone(), model.clone())
                    .with_message(message)
                    .with_purpose(record.purpose.clone())
                    .with_cost(cost.map(|_| SpendingCost::default())),
            );
        }
        let entry = &mut entries[at];
        if record.estimated {
            let cost = cost.map(|cost| cost.total());
            entry.estimated.add(&Estimated::new(1, cost));
        } else {
            entry.requests += 1;
        }
        add(&mut entry.usage, usage);
        match (cost, &mut entry.cost) {
            (Some(cost), Some(sum)) => sum.add(&cost),
            _ => {
                used.unpriced = true;
                unpriced.insert(model);
            }
        }
    }
    let costs = entries[from..].iter().filter_map(|entry| entry.cost);
    used.cost = costs.fold(0, |sum, cost| sum.saturating_add(cost.total()));
    used.requests = tally.requests;
    used.tokens = tally.tokens();
    used.turns = tally.turns;
    used
}

/// What its provider says it charged for the reply, in trillionths of a dollar.
fn charge(record: &RequestRecord) -> Option<u64> {
    let usage = record.usage?;
    usage.charged_nano_usd?;
    let units = cost::of_usage(usage, None, None)?;
    Some(u64::try_from(units).unwrap_or(u64::MAX))
}

fn add(sum: &mut Usage, usage: Usage) {
    let both = |one: Option<u64>, other: Option<u64>| match (one, other) {
        (None, None) => None,
        (one, other) => Some(one.unwrap_or(0).saturating_add(other.unwrap_or(0))),
    };
    sum.input_tokens = sum.input_tokens.saturating_add(usage.input_tokens);
    sum.output_tokens = sum.output_tokens.saturating_add(usage.output_tokens);
    sum.reasoning_tokens = both(sum.reasoning_tokens, usage.reasoning_tokens);
    sum.cached_tokens = both(sum.cached_tokens, usage.cached_tokens);
    sum.cache_write_tokens = both(sum.cache_write_tokens, usage.cache_write_tokens);
}

/// What a session was working for at `at`: the last thing it was told before that. The
/// times are all written the same way, so they compare as text.
fn told_at(told: &[Told], at: Option<&str>) -> Option<MsgId> {
    let last = told.iter().rfind(|told| told.at.as_deref() <= at);
    last.or(told.first())?.message.clone()
}

/// The limits of the config, in the order to show them.
fn configured(limits: &Limits) -> Vec<(SpendingLimitKind, u64)> {
    let cap = limits.cap();
    let cost = cap.cost.map(|cost| u64::try_from(cost).unwrap_or(u64::MAX));
    listed(cost, cap.requests, cap.tokens, limits.turns)
}

/// `limits` with the cost limit that the person set for the session in place of theirs.
fn in_place(
    cost_micros: Option<u64>,
    limits: Vec<(SpendingLimitKind, u64)>,
) -> Vec<(SpendingLimitKind, u64)> {
    let cost = cost_micros.map(|micros| micros.saturating_mul(UNITS_PER_MICRO));
    let chosen = cost.map(|cost| (SpendingLimitKind::Cost, cost));
    let rest = limits
        .into_iter()
        .filter(|(kind, _)| *kind != SpendingLimitKind::Cost);
    chosen.into_iter().chain(rest).collect()
}

/// The limits that a session was started with.
fn given(limits: SpendLimits) -> Vec<(SpendingLimitKind, u64)> {
    let cost = limits
        .cost_micros
        .map(|micros| micros.saturating_mul(UNITS_PER_MICRO));
    listed(cost, limits.requests, limits.tokens, None)
}

fn listed(
    cost: Option<u64>,
    requests: Option<u64>,
    tokens: Option<u64>,
    turns: Option<u64>,
) -> Vec<(SpendingLimitKind, u64)> {
    [
        (SpendingLimitKind::Cost, cost),
        (SpendingLimitKind::Requests, requests),
        (SpendingLimitKind::Tokens, tokens),
        (SpendingLimitKind::Turns, turns),
    ]
    .into_iter()
    .filter_map(|(kind, limit)| Some((kind, limit?)))
    .collect()
}

/// The log of `session`, from the last report when it is as it was then.
fn of(
    home: &Path,
    session: &SessionId,
    kept: &Mutex<Kept>,
) -> std::result::Result<(Stamp, Arc<Log>), LedgerError> {
    let path = ledger::log_path(home, session.as_str());
    // Taken first, so that a line which comes in between is read by the next report.
    let stamp = std::fs::symlink_metadata(&path)
        .map(|about| (about.len(), about.modified().ok()))
        .unwrap_or_default();
    if let Some((then, log)) = held(kept).get(session)
        && *then == stamp
    {
        return Ok((stamp, Arc::clone(log)));
    }
    match Log::read(&path) {
        Ok(log) => Ok((stamp, Arc::new(log))),
        // One that has not written anything yet.
        Err(error) if error.is_missing() => Ok((stamp, Arc::default())),
        Err(error) => Err(error),
    }
}

fn held(kept: &Mutex<Kept>) -> MutexGuard<'_, Kept> {
    kept.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
