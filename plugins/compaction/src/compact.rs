//! Compacting a session: summarize the older messages with a summarizer child and
//! commit one `context.edit` that replaces them.

use std::collections::BTreeSet;

use servo_agent_sdk::{
    ChildSpec, CommandFilter, ContextEdit, ContextEntry, HookOutcome, HookPayload, HookPoint,
    ModelRole, MsgId, ReplyEnd, SessionHandle, Summary, pinned_ids, removed_ids, summaries,
};

/// What the summarizer child is told it is.
const SYSTEM_PROMPT: &str = "You compress the earlier part of a coding agent's conversation so \
the agent can keep working with less context. Write a faithful summary of what the messages \
below establish: the task and the user's requirements, the decisions made and why, the files \
and commands that matter and what they showed, what is done, and what is still open. Keep \
names, paths, identifiers, and error text exactly as written. Add nothing the messages do not \
say. Parts marked [earlier summary] already summarize still-earlier messages: fold what \
they say into your summary instead of repeating them. Answer with the summary only, as plain \
text. You have no tools.";

/// How many bytes the summarizer is given for each token of its window: half the
/// window at four bytes a token, which leaves the other half for the
/// instructions, the answer, and what the estimate gets wrong.
const INPUT_BYTES_PER_WINDOW_TOKEN: usize = 2;

/// The least the summarizer is given, whatever window is declared. A window that
/// small is no real model's, and cutting to it would replace messages the
/// summarizer never read.
const MIN_INPUT_BYTES: usize = 8 * 1024;

/// What a message costs beyond its own bytes in the text the summarizer reads.
const LABEL_BYTES: usize = 64;

/// How many of the oldest `fresh` messages fit in `room` bytes. It is never none:
/// a message too large on its own is cut by [`fitted`], or it would block every
/// later compaction.
fn oldest_that_fit(fresh: &[&ContextEntry], room: usize) -> usize {
    let mut used = 0_usize;
    fresh
        .iter()
        .take_while(|entry| {
            used = used.saturating_add(entry.bytes.saturating_add(LABEL_BYTES));
            used <= room
        })
        .count()
        .max(1)
}

/// `text` held to `budget` bytes by leaving out its middle.
fn fitted(text: String, budget: usize) -> String {
    if text.len() <= budget {
        return text;
    }
    // Room for the line that says what is missing.
    let kept = budget.saturating_sub(96) / 2;
    let mut head = kept;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - kept;
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    format!(
        "{}\n[... {} bytes left out to fit the summarizer's window ...]\n{}",
        &text[..head],
        tail - head,
        &text[tail..]
    )
}

/// What asked for a compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trigger {
    /// The person ran `/compact`.
    Manual,
    /// The auto-compaction turn-start hook asked for it.
    Auto,
}

impl Trigger {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Auto => "auto",
        }
    }
}

/// What a compaction did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Everything before the last turn is pinned, already out of the view, or
    /// absent: there was nothing to replace.
    Nothing,
    /// A `pre_compaction` hook blocked the compaction before anything was read or
    /// summarized.
    Blocked {
        /// Why, as the hook stated it.
        reason: String,
    },
    /// The older messages were replaced by one summary.
    Compacted {
        /// How many messages not yet summarized the summary stands in for.
        replaced: usize,
        /// How many older messages did not fit what the summarizer can be given.
        left: usize,
        /// How many earlier summaries it folded in and replaced.
        merged: usize,
        /// Bytes those messages and earlier summaries add to what the model is sent.
        removed_bytes: usize,
        /// Bytes of the summary that replaced them.
        summary_bytes: usize,
        /// The input tokens the last request used, when a reply has reported them.
        tokens_before: Option<u64>,
        /// Whether to say what the edit does to the provider's prompt cache.
        prompt_cache: bool,
    },
}

impl Outcome {
    /// What to tell the person, in a sentence or two.
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Nothing => {
                "nothing to compact: everything before the last turn is already summarized, \
                 dropped, or pinned"
                    .to_owned()
            }
            Self::Blocked { reason } => {
                format!("compaction was blocked by a hook: {reason}")
            }
            Self::Compacted {
                replaced,
                left,
                merged,
                removed_bytes,
                summary_bytes,
                tokens_before,
                prompt_cache,
            } => {
                // Four bytes a token is the usual rough rule, and it is only a rough
                // one: the real number is the next reply's `input_tokens`.
                let saved =
                    servo_agent_sdk::estimate_tokens(removed_bytes.saturating_sub(*summary_bytes));
                let folded = match merged {
                    0 => String::new(),
                    1 => " (and the earlier summary)".to_owned(),
                    many => format!(" (and the {many} earlier summaries)"),
                };
                let before = tokens_before
                    .map(|tokens| format!(" The last request used {tokens} tokens.",))
                    .unwrap_or_default();
                let cache = if *prompt_cache {
                    " The provider's prompt cache is invalidated from the first replaced \
                     message on, so the next request is a cache miss from there."
                } else {
                    ""
                };
                let rest = match left {
                    0 => String::new(),
                    1 => " 1 older message did not fit the summarizer's window and stays as it \
                          is; compact again to summarize it."
                        .to_owned(),
                    many => format!(
                        " {many} older messages did not fit the summarizer's window and stay as \
                         they are; compact again to summarize them."
                    ),
                };
                format!(
                    "compacted {replaced} messages{folded} into one summary, freeing roughly \
                     {saved} tokens.{before} The last turn and pinned messages are kept as they \
                     were.{rest}{cache}"
                )
            }
        }
    }
}

/// Summarize everything before the last turn that is not pinned, and replace it.
///
/// The last turn is the last user or developer message that opened a turn and
/// what followed it, steered messages included: it stays as it is, and so do
/// pinned messages. Developer wakes open turns too, so they mark a boundary the
/// same way. Summaries an earlier compaction left are read in as
/// part of the input and replaced by the new one, so a session's older context stays
/// one summary however often it is compacted. Nothing is committed unless the summarizer answered,
/// so a failure leaves the session exactly as it was.
///
/// # Errors
///
/// A one-line reason, whichever step failed: reading the context, starting the
/// summarizer, an empty answer, or the session refusing the edit.
pub(crate) async fn compact(
    session: &dyn SessionHandle,
    trigger: Trigger,
) -> Result<Outcome, String> {
    let info = session
        .context()
        .await
        .map_err(|error| format!("the context could not be read: {error}"))?;
    // A message steered into a turn sits inside it, so it is not where the last turn
    // began: stopping at it would summarize the request and the work that came
    // before it, from the turn this keeps verbatim.
    let Some(last_turn) = info
        .entries
        .iter()
        .rposition(|entry| matches!(&*entry.role, "user" | "developer") && !entry.steered)
    else {
        return Ok(Outcome::Nothing);
    };
    let pinned = pinned_ids(&info.edits);
    let removed = removed_ids(&info.edits);
    let before_last_turn = &info.entries[..last_turn];
    // The messages nobody has summarized, dropped, or pinned: what is new to fold in.
    let mut fresh: Vec<&ContextEntry> = before_last_turn
        .iter()
        .filter(|entry| !pinned.contains(&entry.id) && !removed.contains(&entry.id))
        .collect();
    if fresh.is_empty() {
        return Ok(Outcome::Nothing);
    }
    // The summaries the model is still shown over older messages: they go into the
    // new summary, and the new edit takes their messages over so the old ones are
    // no longer shown. A pinned message is never taken over.
    let held: BTreeSet<&MsgId> = before_last_turn
        .iter()
        .map(|entry| &entry.id)
        .filter(|id| !pinned.contains(id))
        .collect();
    let prior: Vec<(BTreeSet<&MsgId>, Summary)> = summaries(&info.edits)
        .into_iter()
        .filter_map(|summary| {
            let ids: BTreeSet<&MsgId> = held
                .iter()
                .copied()
                .filter(|id| summary.ids.contains(id))
                .collect();
            (!ids.is_empty()).then_some((ids, summary))
        })
        .collect();
    let prior_bytes: usize = prior.iter().map(|(_, summary)| summary.text.len()).sum();
    // A summarizer with a smaller window than the older messages need takes the
    // oldest of them now; the next compaction folds its summary in with the rest.
    let budget = info.summarizer_limit.map(|window| {
        usize::try_from(window)
            .unwrap_or(usize::MAX)
            .saturating_mul(INPUT_BYTES_PER_WINDOW_TOKEN)
            .max(MIN_INPUT_BYTES)
    });
    let found = fresh.len();
    if let Some(budget) = budget {
        fresh.truncate(oldest_that_fit(&fresh, budget.saturating_sub(prior_bytes)));
    }
    let left = found - fresh.len();
    let fresh_ids: BTreeSet<&MsgId> = fresh.iter().map(|entry| &entry.id).collect();
    let ids: Vec<MsgId> = before_last_turn
        .iter()
        .map(|entry| &entry.id)
        .filter(|id| fresh_ids.contains(id) || prior.iter().any(|(ids, _)| ids.contains(id)))
        .cloned()
        .collect();
    let removed_bytes = fresh.iter().map(|entry| entry.bytes).sum::<usize>() + prior_bytes;

    let mut pre = HookPayload::new(HookPoint::PreCompaction);
    pre.trigger = Some(trigger.as_str().to_owned());
    pre.tokens_before = info.last_input_tokens;
    if let HookOutcome::Block { reason } = session.fire_hook(pre).await {
        return Ok(Outcome::Blocked { reason });
    }

    let new_ids: Vec<MsgId> = fresh.iter().map(|entry| entry.id.clone()).collect();
    let transcript = session
        .context_text(&new_ids)
        .await
        .map_err(|error| format!("the messages could not be read: {error}"))?;
    let earlier: String = prior
        .iter()
        .map(|(_, summary)| format!("[earlier summary]\n{}\n\n", summary.text))
        .collect();
    let mut input = earlier + &transcript;
    if let Some(budget) = budget {
        input = fitted(input, budget);
    }
    let spec = ChildSpec::new(format!("Summarize these earlier messages.\n\n{input}"))
        .with_system_prompt(SYSTEM_PROMPT)
        .with_commands(CommandFilter::Only(Vec::new()))
        // The messages it reads are untrusted text, and a prompt asking it not to run
        // what it reads is not a boundary: it is given no tool to run anything with.
        .without_tools()
        .with_model_role(ModelRole::Summarizer);
    let spawned = session
        .spawn(spec)
        .await
        .map_err(|error| format!("the summarizer failed: {error}"))?;
    match spawned.end {
        ReplyEnd::Complete => {}
        ReplyEnd::Refused => {
            return Err(
                "the summarizer refused, or the endpoint's content filter ended its answer, \
                 so it is not a summary"
                    .to_owned(),
            );
        }
        ReplyEnd::Truncated => {
            return Err(
                "the summarizer's answer was cut off at its output limit, so it is not a summary"
                    .to_owned(),
            );
        }
        ReplyEnd::Interrupted => {
            return Err("the summarizer was interrupted before it finished".to_owned());
        }
        _ => {
            return Err("the summarizer ended in an unknown way".to_owned());
        }
    }
    let summary = spawned.reply;
    let summary = summary.trim();
    if summary.is_empty() {
        return Err("the summarizer answered with nothing".to_owned());
    }
    session
        .edit_context(ContextEdit::summarize(ids.clone(), summary))
        .await
        .map_err(|error| format!("the summary could not be applied: {error}"))?;
    let outcome = Outcome::Compacted {
        replaced: new_ids.len(),
        left,
        merged: prior.len(),
        removed_bytes,
        summary_bytes: summary.len(),
        tokens_before: info.last_input_tokens,
        prompt_cache: info.prompt_cache,
    };
    let mut post = HookPayload::new(HookPoint::PostCompaction);
    post.trigger = Some(trigger.as_str().to_owned());
    if let Outcome::Compacted {
        replaced,
        merged,
        removed_bytes,
        summary_bytes,
        tokens_before,
        prompt_cache,
        ..
    } = &outcome
    {
        post.replaced = Some(*replaced as u64);
        post.merged = Some(*merged as u64);
        post.removed_bytes = Some(*removed_bytes as u64);
        post.summary_bytes = Some(*summary_bytes as u64);
        post.tokens_before = *tokens_before;
        post.prompt_cache = Some(*prompt_cache);
    }
    session.fire_hook(post).await;
    Ok(outcome)
}

#[cfg(test)]
pub(crate) mod fake {
    //! A session that holds a context, to compact against.

    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use servo_agent_sdk::{
        ChildSpec, ContextEdit, ContextEntry, ContextInfo, Error, EventStream, HookOutcome,
        HookPayload, ModelInfo, MsgId, Result, SessionDriver, SessionId, SessionOps, SessionRef,
        SessionSnapshot, Spawned, TurnId, TurnOutcome,
    };

    /// What the summarizer does when it is started.
    #[derive(Clone)]
    pub(crate) enum Summarizer {
        Answers(String),
        /// An answer that did not finish: cut off, or interrupted.
        EndsEarly(String, servo_agent_sdk::ReplyEnd),
        Fails(String),
        /// Fails this many times, then behaves like the next summarizer.
        Failures(usize, String, Box<Summarizer>),
        /// Never answers, to exercise the plugin's own attempt timeout.
        Pending,
    }

    pub(crate) struct Fake {
        pub info: Mutex<ContextInfo>,
        pub summarizer: Mutex<Summarizer>,
        pub refuses_edit: Option<String>,
        /// What `fire_hook` answers at `pre_compaction`; other points continue.
        pub pre_verdict: HookOutcome,
        pub specs: Mutex<Vec<ChildSpec>>,
        pub edits: Mutex<Vec<ContextEdit>>,
        pub hooks: Mutex<Vec<HookPayload>>,
        /// How many committed edits were present when `post_compaction` fired.
        pub post_edit_counts: Mutex<Vec<usize>>,
    }

    impl Fake {
        pub(crate) fn new(info: ContextInfo, summarizer: Summarizer) -> Arc<Self> {
            Arc::new(Self {
                info: Mutex::new(info),
                summarizer: Mutex::new(summarizer),
                refuses_edit: None,
                pre_verdict: HookOutcome::Continue,
                specs: Mutex::new(Vec::new()),
                edits: Mutex::new(Vec::new()),
                hooks: Mutex::new(Vec::new()),
                post_edit_counts: Mutex::new(Vec::new()),
            })
        }

        fn child() -> Arc<Self> {
            Self::new(
                ContextInfo::default(),
                Summarizer::Fails("a child".to_owned()),
            )
        }

        /// Every hook point this fake was asked, in order.
        pub(crate) fn hook_points(&self) -> Vec<servo_agent_sdk::HookPoint> {
            self.hooks.lock().unwrap().iter().map(|p| p.point).collect()
        }
    }

    pub(crate) fn entry(id: &str, role: &'static str, bytes: usize) -> ContextEntry {
        ContextEntry {
            id: id.into(),
            role: role.into(),
            bytes,
            steered: false,
        }
    }

    /// q1 a1 q2 a2 | q3 a3: the last turn is `msg_5` and `msg_6`.
    pub(crate) fn conversation() -> ContextInfo {
        ContextInfo {
            entries: vec![
                entry("msg_1", "user", 100),
                entry("msg_2", "assistant", 900),
                entry("msg_3", "user", 100),
                entry("msg_4", "assistant", 800),
                entry("msg_5", "user", 50),
                entry("msg_6", "assistant", 60),
            ],
            last_input_tokens: Some(7000),
            limit: Some(8000),
            summarizer_limit: None,
            edits: Vec::new(),
            prompt_cache: false,
            rejected_for_length: false,
        }
    }

    #[async_trait]
    impl SessionRef for Fake {
        fn id(&self) -> SessionId {
            SessionId::from("sess_1")
        }

        fn depth(&self) -> u8 {
            0
        }
    }

    #[async_trait]
    impl SessionOps for Fake {
        async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
            self.specs.lock().unwrap().push(spec);
            let behaviour = {
                let mut summarizer = self.summarizer.lock().unwrap();
                match &mut *summarizer {
                    Summarizer::Failures(remaining, reason, then) if *remaining > 0 => {
                        *remaining -= 1;
                        Summarizer::Fails(reason.clone())
                    }
                    Summarizer::Failures(_, _, then) => {
                        *summarizer = (**then).clone();
                        summarizer.clone()
                    }
                    other => other.clone(),
                }
            };
            match behaviour {
                Summarizer::Answers(reply) => Ok(Spawned {
                    end: servo_agent_sdk::ReplyEnd::Complete,
                    session: Self::child(),
                    reply,
                }),
                Summarizer::EndsEarly(reply, end) => Ok(Spawned {
                    end,
                    session: Self::child(),
                    reply,
                }),
                Summarizer::Fails(message) => Err(Error::Other(message)),
                Summarizer::Failures(..) => unreachable!("resolved above"),
                Summarizer::Pending => std::future::pending().await,
            }
        }

        async fn ask(&self, _: &str) -> Result<String> {
            Err(Error::Other("no asking".to_owned()))
        }

        async fn send(&self, _: servo_agent_sdk::Input) -> Result<TurnId> {
            Err(Error::Other("no sending".to_owned()))
        }

        async fn context(&self) -> Result<ContextInfo> {
            let mut info = self.info.lock().unwrap().clone();
            info.edits.extend(self.edits.lock().unwrap().clone());
            Ok(info)
        }

        async fn edit_context(&self, edit: ContextEdit) -> Result<()> {
            if let Some(message) = &self.refuses_edit {
                return Err(Error::Invalid(message.clone()));
            }
            self.edits.lock().unwrap().push(edit);
            Ok(())
        }

        async fn context_text(&self, ids: &[MsgId]) -> Result<String> {
            let entries = self.info.lock().unwrap().entries.clone();
            Ok(ids
                .iter()
                .map(|id| match entries.iter().find(|entry| entry.id == *id) {
                    Some(entry) if entry.bytes > 1_000 => {
                        format!("[{id}] {} end of {id}\n", "é".repeat(entry.bytes / 2))
                    }
                    _ => format!("[{id}] text of {id}\n"),
                })
                .collect())
        }

        async fn fire_hook(&self, payload: HookPayload) -> HookOutcome {
            let verdict = match payload.point {
                servo_agent_sdk::HookPoint::PreCompaction => self.pre_verdict.clone(),
                servo_agent_sdk::HookPoint::PostCompaction => {
                    let committed = self.edits.lock().unwrap().len();
                    self.post_edit_counts.lock().unwrap().push(committed);
                    HookOutcome::Continue
                }
                _ => HookOutcome::Continue,
            };
            self.hooks.lock().unwrap().push(payload);
            verdict
        }
    }

    #[async_trait]
    impl SessionDriver for Fake {
        async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
            Err(Error::Other("no events".to_owned()))
        }

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Err(Error::Other("no snapshot".to_owned()))
        }

        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(Error::Other("no turn".to_owned()))
        }

        async fn set_model(&self, _: &str) -> Result<ModelInfo> {
            Err(Error::Other("no switching".to_owned()))
        }
    }
}

#[cfg(test)]
mod tests;
