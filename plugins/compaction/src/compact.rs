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
                merged,
                removed_bytes,
                summary_bytes,
                tokens_before,
                prompt_cache,
            } => {
                // Four bytes a token is the usual rough rule, and it is only a rough
                // one: the real number is the next reply's `input_tokens`.
                let saved = removed_bytes.saturating_sub(*summary_bytes) / 4;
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
                format!(
                    "compacted {replaced} messages{folded} into one summary, freeing roughly \
                     {saved} tokens.{before} The last turn and pinned messages are kept as they \
                     were.{cache}"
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
        .rposition(|entry| matches!(entry.role, "user" | "developer") && !entry.steered)
    else {
        return Ok(Outcome::Nothing);
    };
    let pinned = pinned_ids(&info.edits);
    let removed = removed_ids(&info.edits);
    let before_last_turn = &info.entries[..last_turn];
    // The messages nobody has summarized, dropped, or pinned: what is new to fold in.
    let fresh: Vec<&ContextEntry> = before_last_turn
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
    let fresh_ids: BTreeSet<&MsgId> = fresh.iter().map(|entry| &entry.id).collect();
    let ids: Vec<MsgId> = before_last_turn
        .iter()
        .map(|entry| &entry.id)
        .filter(|id| fresh_ids.contains(id) || prior.iter().any(|(ids, _)| ids.contains(id)))
        .cloned()
        .collect();
    let removed_bytes = fresh.iter().map(|entry| entry.bytes).sum::<usize>()
        + prior
            .iter()
            .map(|(_, summary)| summary.text.len())
            .sum::<usize>();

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
    let spec = ChildSpec::new(format!(
        "Summarize these earlier messages.\n\n{earlier}{transcript}"
    ))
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
        HookPayload, ModelInfo, MsgId, Result, SessionHandle, SessionId, SessionSnapshot, Spawned,
        TurnId, TurnOutcome,
    };

    /// What the summarizer does when it is started.
    #[derive(Clone)]
    pub(crate) enum Summarizer {
        Answers(String),
        /// An answer that did not finish: cut off, or interrupted.
        EndsEarly(String, servo_agent_sdk::ReplyEnd),
        Fails(String),
    }

    pub(crate) struct Fake {
        pub info: ContextInfo,
        pub summarizer: Summarizer,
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
                info,
                summarizer,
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
            role,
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
            edits: Vec::new(),
            prompt_cache: false,
            rejected_for_length: false,
        }
    }

    #[async_trait]
    impl SessionHandle for Fake {
        fn id(&self) -> SessionId {
            SessionId::from("sess_1")
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
            self.specs.lock().unwrap().push(spec);
            match &self.summarizer {
                Summarizer::Answers(reply) => Ok(Spawned {
                    end: servo_agent_sdk::ReplyEnd::Complete,
                    session: Self::child(),
                    reply: reply.clone(),
                }),
                Summarizer::EndsEarly(reply, end) => Ok(Spawned {
                    end: *end,
                    session: Self::child(),
                    reply: reply.clone(),
                }),
                Summarizer::Fails(message) => Err(Error::Other(message.clone())),
            }
        }

        async fn ask(&self, _: &str) -> Result<String> {
            Err(Error::Other("no asking".to_owned()))
        }

        async fn send(&self, _: &str) -> Result<TurnId> {
            Err(Error::Other("no sending".to_owned()))
        }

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

        async fn context(&self) -> Result<ContextInfo> {
            let mut info = self.info.clone();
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
            Ok(ids
                .iter()
                .map(|id| format!("[{id}] text of {id}\n"))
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
}

#[cfg(test)]
mod tests {
    use servo_agent_sdk::{ContextEdit, ContextInfo};

    use super::fake::{Fake, Summarizer, conversation, entry};
    use super::*;

    fn answers(text: &str) -> Summarizer {
        Summarizer::Answers(text.to_owned())
    }

    fn ids(names: &[&str]) -> Vec<MsgId> {
        names.iter().map(|name| (*name).into()).collect()
    }

    #[tokio::test]
    async fn everything_before_the_last_turn_is_replaced_by_the_summarizers_answer() {
        let session = Fake::new(conversation(), answers("  the build was fixed \n"));

        let outcome = compact(&*session, Trigger::Manual).await.expect("compacts");

        assert_eq!(
            outcome,
            Outcome::Compacted {
                replaced: 4,
                merged: 0,
                removed_bytes: 1900,
                summary_bytes: "the build was fixed".len(),
                tokens_before: Some(7000),
                prompt_cache: false,
            }
        );
        assert_eq!(
            *session.edits.lock().unwrap(),
            [ContextEdit::summarize(
                ids(&["msg_1", "msg_2", "msg_3", "msg_4"]),
                "the build was fixed"
            )],
            "one edit, naming the older messages, never the last turn"
        );
    }

    /// q1 a1 | q2 a2 q3(steered) a3: the last turn began at `msg_3`, and the message
    /// steered into it does not move that.
    fn steered_conversation() -> ContextInfo {
        let mut info = conversation();
        info.entries = vec![
            entry("msg_1", "user", 100),
            entry("msg_2", "assistant", 900),
            entry("msg_3", "user", 100),
            entry("msg_4", "assistant", 800),
            ContextEntry {
                steered: true,
                ..entry("msg_5", "user", 50)
            },
            entry("msg_6", "assistant", 60),
        ];
        info
    }

    /// The turn this keeps verbatim begins at the message that opened it. A message
    /// steered in later is part of it, so the request that opened the turn and the
    /// work before the steering are not summarized away.
    #[tokio::test]
    async fn a_message_steered_into_the_last_turn_does_not_start_it() {
        let session = Fake::new(steered_conversation(), answers("the build was fixed"));

        compact(&*session, Trigger::Manual).await.expect("compacts");

        assert_eq!(
            *session.edits.lock().unwrap(),
            [ContextEdit::summarize(
                ids(&["msg_1", "msg_2"]),
                "the build was fixed"
            )],
            "the opening request and what came before the steering stay as they were"
        );
    }

    #[tokio::test]
    async fn a_turn_with_only_steered_messages_after_its_opener_has_nothing_older() {
        let mut info = steered_conversation();
        info.entries.drain(..2);
        let session = Fake::new(info, answers("summary"));

        assert_eq!(
            compact(&*session, Trigger::Manual).await.unwrap(),
            Outcome::Nothing
        );
        assert!(session.specs.lock().unwrap().is_empty());
        assert!(session.edits.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_summarizer_is_a_toolless_child_on_the_summarizer_role_told_what_to_read() {
        let session = Fake::new(conversation(), answers("summary"));

        compact(&*session, Trigger::Manual).await.expect("compacts");

        let specs = session.specs.lock().unwrap();
        let [spec] = &specs[..] else {
            panic!("one child: {specs:?}");
        };
        assert_eq!(spec.model_role, ModelRole::Summarizer);
        assert_eq!(spec.model, None, "the role picks the model, not the plugin");
        assert_eq!(spec.commands, CommandFilter::Only(Vec::new()));
        assert!(
            spec.system_prompt
                .as_deref()
                .is_some_and(|prompt| prompt.contains("summary"))
        );
        assert!(spec.task.contains("text of msg_1") && spec.task.contains("text of msg_4"));
        assert!(
            !spec.task.contains("text of msg_5"),
            "the last turn is not summarized: {}",
            spec.task
        );
    }

    #[tokio::test]
    async fn a_developer_wake_opens_the_last_turn_like_a_user_message() {
        let mut info = conversation();
        info.entries[4] = entry("msg_5", "developer", 40);
        let session = Fake::new(info, answers("the build was fixed"));

        compact(&*session, Trigger::Manual).await.expect("compacts");

        assert_eq!(
            *session.edits.lock().unwrap(),
            [ContextEdit::summarize(
                ids(&["msg_1", "msg_2", "msg_3", "msg_4"]),
                "the build was fixed"
            )],
            "the last turn opens at the developer wake"
        );
    }

    #[tokio::test]
    async fn pinned_and_already_removed_messages_are_left_alone() {
        let mut info = conversation();
        info.edits = vec![
            ContextEdit::pin(ids(&["msg_2"])),
            ContextEdit::drop_messages(ids(&["msg_1"])),
        ];
        let session = Fake::new(info, answers("summary"));

        let outcome = compact(&*session, Trigger::Manual).await.expect("compacts");

        let edits = session.edits.lock().unwrap().clone();
        assert_eq!(
            edits,
            [ContextEdit::summarize(ids(&["msg_3", "msg_4"]), "summary")],
            "msg_1 is gone and msg_2 is pinned"
        );
        assert!(matches!(outcome, Outcome::Compacted { replaced: 2, .. }));
    }

    /// A conversation compacted once: msg_1 to msg_4 are under the summary "S1", and
    /// msg_5 and msg_6 have been said since; msg_7 and msg_8 are the last turn.
    fn compacted_once() -> servo_agent_sdk::ContextInfo {
        let mut info = conversation();
        info.entries = (1..=8)
            .map(|n| {
                entry(
                    &format!("msg_{n}"),
                    if n % 2 == 1 { "user" } else { "assistant" },
                    100,
                )
            })
            .collect();
        info.edits = vec![ContextEdit::summarize(
            ids(&["msg_1", "msg_2", "msg_3", "msg_4"]),
            "S1: the build was broken and is fixed",
        )];
        info
    }

    /// A second compaction does not leave the first summary behind to be stacked
    /// under: the new summary is told the old one, and one edit over the old messages
    /// and the new ones takes them all over.
    #[tokio::test]
    async fn a_second_compaction_folds_the_earlier_summary_into_one() {
        let session = Fake::new(compacted_once(), answers("S2: broken, fixed, then tested"));

        let outcome = compact(&*session, Trigger::Manual).await.expect("compacts");

        assert_eq!(
            *session.edits.lock().unwrap().last().unwrap(),
            ContextEdit::summarize(
                ids(&["msg_1", "msg_2", "msg_3", "msg_4", "msg_5", "msg_6"]),
                "S2: broken, fixed, then tested"
            ),
            "the old messages ride along so the old summary is superseded"
        );
        let specs = session.specs.lock().unwrap();
        let task = &specs[0].task;
        assert!(
            task.contains("[earlier summary]\nS1: the build was broken"),
            "{task}"
        );
        assert!(
            task.contains("text of msg_5") && task.contains("text of msg_6"),
            "{task}"
        );
        assert!(
            !task.contains("text of msg_1"),
            "the messages the old summary stands for are not read again: {task}"
        );
        assert!(matches!(
            outcome,
            Outcome::Compacted {
                replaced: 2,
                merged: 1,
                ..
            }
        ));
        assert!(outcome.describe().contains("earlier summary"));
    }

    #[tokio::test]
    async fn an_earlier_summary_alone_is_not_compacted_again() {
        let mut info = compacted_once();
        info.entries.truncate(4);
        info.entries.push(entry("msg_5", "user", 100));
        let session = Fake::new(info, answers("summary"));

        assert_eq!(
            compact(&*session, Trigger::Manual).await.unwrap(),
            Outcome::Nothing
        );
        assert!(session.specs.lock().unwrap().is_empty());
    }

    /// A message pinned after it was summarized is never taken over, and a message
    /// that was dropped is not folded back in.
    #[tokio::test]
    async fn pinned_and_dropped_messages_are_not_taken_into_the_merge() {
        let mut info = compacted_once();
        info.edits.push(ContextEdit::pin(ids(&["msg_2"])));
        info.edits.push(ContextEdit::drop_messages(ids(&["msg_5"])));
        let session = Fake::new(info, answers("S2"));

        compact(&*session, Trigger::Manual).await.expect("compacts");

        let edits = session.edits.lock().unwrap().clone();
        assert_eq!(
            edits.last().unwrap(),
            &ContextEdit::summarize(ids(&["msg_1", "msg_3", "msg_4", "msg_6"]), "S2"),
        );
    }

    #[tokio::test]
    async fn with_nothing_older_than_the_last_turn_nothing_is_asked_or_committed() {
        for entries in [
            vec![entry("msg_1", "user", 10), entry("msg_2", "assistant", 10)],
            Vec::new(),
            vec![entry("msg_1", "assistant", 10)],
        ] {
            let mut info = conversation();
            info.entries = entries;
            let session = Fake::new(info, answers("summary"));

            assert_eq!(
                compact(&*session, Trigger::Manual).await.unwrap(),
                Outcome::Nothing
            );
            assert!(session.specs.lock().unwrap().is_empty());
            assert!(session.edits.lock().unwrap().is_empty());
        }

        let mut only_pins = conversation();
        only_pins.edits = vec![ContextEdit::pin(ids(&["msg_1", "msg_2", "msg_3", "msg_4"]))];
        let session = Fake::new(only_pins, answers("summary"));
        assert_eq!(
            compact(&*session, Trigger::Manual).await.unwrap(),
            Outcome::Nothing
        );
        assert!(
            session.specs.lock().unwrap().is_empty(),
            "only pins before the last turn"
        );
    }

    #[tokio::test]
    async fn a_summarizer_that_fails_or_says_nothing_commits_nothing() {
        let failing = Fake::new(conversation(), Summarizer::Fails("no route".to_owned()));
        let error = compact(&*failing, Trigger::Manual).await.unwrap_err();
        assert!(
            error.contains("summarizer failed") && error.contains("no route"),
            "{error}"
        );
        assert!(failing.edits.lock().unwrap().is_empty());

        let silent = Fake::new(conversation(), answers("  \n"));
        let error = compact(&*silent, Trigger::Manual).await.unwrap_err();
        assert!(error.contains("nothing"), "{error}");
        assert!(silent.edits.lock().unwrap().is_empty());
    }

    /// A summary that was cut off by the output limit, or by an interrupt, is not
    /// the summary of anything: committing it would replace the older context with
    /// half a thought.
    #[tokio::test]
    async fn a_summary_that_did_not_finish_replaces_nothing() {
        for (end, said) in [
            (servo_agent_sdk::ReplyEnd::Truncated, "cut off"),
            (servo_agent_sdk::ReplyEnd::Interrupted, "interrupted"),
        ] {
            let session = Fake::new(
                conversation(),
                Summarizer::EndsEarly("the build was fi".to_owned(), end),
            );

            let error = compact(&*session, Trigger::Manual).await.unwrap_err();

            assert!(error.contains(said), "{end:?}: {error}");
            assert!(session.edits.lock().unwrap().is_empty(), "{end:?}");
        }
    }

    /// A refusal is ordinary reply text, so without its own ending it would be
    /// committed as the summary and the model would never see the history again.
    #[tokio::test]
    async fn a_summarizer_that_refused_or_was_filtered_replaces_nothing() {
        for said in ["I can't help with that", ""] {
            let session = Fake::new(
                conversation(),
                Summarizer::EndsEarly(said.to_owned(), servo_agent_sdk::ReplyEnd::Refused),
            );

            let error = compact(&*session, Trigger::Manual).await.unwrap_err();

            assert!(
                error.contains("refus") && error.contains("content filter"),
                "{said:?}: {error}"
            );
            assert!(session.edits.lock().unwrap().is_empty(), "{said:?}");
        }
    }

    #[tokio::test]
    async fn the_summarizer_is_offered_no_tools_at_all() {
        let session = Fake::new(conversation(), answers("summary"));

        compact(&*session, Trigger::Manual).await.expect("compacts");

        assert!(session.specs.lock().unwrap()[0].no_tools);
    }

    #[tokio::test]
    async fn a_refused_edit_is_a_failure_not_a_success() {
        let mut session = Fake::new(conversation(), answers("summary"));
        Arc::get_mut(&mut session).unwrap().refuses_edit = Some("`msg_9` is not here".to_owned());

        let error = compact(&*session, Trigger::Manual).await.unwrap_err();

        assert!(
            error.contains("could not be applied") && error.contains("msg_9"),
            "{error}"
        );
    }

    #[test]
    fn an_endpoint_with_no_prompt_cache_hears_nothing_about_one() {
        let report = Outcome::Compacted {
            replaced: 4,
            merged: 0,
            removed_bytes: 4_000,
            summary_bytes: 400,
            tokens_before: Some(7000),
            prompt_cache: false,
        }
        .describe();
        assert!(report.contains("compacted 4 messages"), "{report}");
        assert!(!report.contains("cache"), "{report}");
        assert!(report.ends_with("kept as they were."), "{report}");
    }

    #[tokio::test]
    async fn the_outcome_carries_whether_the_session_speaks_of_a_cache() {
        for held in [true, false] {
            let mut context = conversation();
            context.prompt_cache = held;
            let session = Fake::new(context, answers("a summary"));
            let outcome = compact(&*session, Trigger::Manual).await.expect("compacts");
            assert!(
                matches!(outcome, Outcome::Compacted { prompt_cache, .. } if prompt_cache == held),
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn the_report_says_what_was_replaced_roughly_what_it_saved_and_the_cache_cost() {
        let report = Outcome::Compacted {
            replaced: 4,
            merged: 0,
            removed_bytes: 4_000,
            summary_bytes: 400,
            tokens_before: Some(7000),
            prompt_cache: true,
        }
        .describe();
        assert!(report.contains("compacted 4 messages"), "{report}");
        assert!(report.contains("roughly 900 tokens"), "{report}");
        assert!(report.contains("7000 tokens"), "{report}");
        assert!(
            report.contains("prompt cache is invalidated from the first replaced message on"),
            "{report}"
        );

        let no_usage = Outcome::Compacted {
            replaced: 1,
            merged: 0,
            removed_bytes: 10,
            summary_bytes: 50,
            tokens_before: None,
            prompt_cache: false,
        }
        .describe();
        assert!(
            no_usage.contains("roughly 0 tokens"),
            "a summary longer than its source saves none: {no_usage}"
        );
        assert!(!no_usage.contains("last request used"), "{no_usage}");

        assert!(Outcome::Nothing.describe().contains("nothing to compact"));
    }

    #[tokio::test]
    async fn pre_and_post_compaction_fire_with_the_trigger_and_payload() {
        for (trigger, label) in [(Trigger::Manual, "manual"), (Trigger::Auto, "auto")] {
            let session = Fake::new(conversation(), answers("the build was fixed"));

            compact(&*session, trigger).await.expect("compacts");

            let hooks = session.hooks.lock().unwrap().clone();
            assert_eq!(
                session.hook_points(),
                [HookPoint::PreCompaction, HookPoint::PostCompaction],
                "{label}"
            );
            assert_eq!(hooks[0].trigger.as_deref(), Some(label));
            assert_eq!(hooks[0].tokens_before, Some(7000));
            assert_eq!(hooks[1].trigger.as_deref(), Some(label));
            assert_eq!(hooks[1].replaced, Some(4));
            assert_eq!(hooks[1].merged, Some(0));
            assert_eq!(hooks[1].removed_bytes, Some(1900));
            assert_eq!(
                hooks[1].summary_bytes,
                Some("the build was fixed".len() as u64)
            );
            assert_eq!(hooks[1].tokens_before, Some(7000));
            assert_eq!(hooks[1].prompt_cache, Some(false));
            assert_eq!(
                *session.post_edit_counts.lock().unwrap(),
                [1],
                "{label}: post fires only after the edit committed"
            );
        }
    }

    #[tokio::test]
    async fn post_compaction_payload_carries_merged_prior_summaries_and_cache_flag() {
        let mut info = compacted_once();
        info.prompt_cache = true;
        info.last_input_tokens = None;
        let session = Fake::new(info, answers("S2"));

        compact(&*session, Trigger::Manual).await.expect("compacts");

        let hooks = session.hooks.lock().unwrap().clone();
        let post = &hooks[1];
        assert_eq!(post.point, HookPoint::PostCompaction);
        assert_eq!(post.merged, Some(1));
        assert_eq!(post.tokens_before, None);
        assert_eq!(post.prompt_cache, Some(true));
        assert_eq!(post.replaced, Some(2));
    }

    #[tokio::test]
    async fn nothing_to_compact_fires_no_hooks() {
        let mut only_pins = conversation();
        only_pins.edits = vec![ContextEdit::pin(ids(&["msg_1", "msg_2", "msg_3", "msg_4"]))];
        for info in [only_pins, ContextInfo::default()] {
            let session = Fake::new(info, answers("summary"));

            assert_eq!(
                compact(&*session, Trigger::Manual).await.unwrap(),
                Outcome::Nothing
            );
            assert!(session.hooks.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn a_blocked_pre_compaction_reads_or_commits_nothing_and_fires_no_post() {
        let mut session = Fake::new(conversation(), answers("summary"));
        Arc::get_mut(&mut session).unwrap().pre_verdict = HookOutcome::Block {
            reason: "freeze window".to_owned(),
        };

        let outcome = compact(&*session, Trigger::Manual).await.expect("answered");

        assert_eq!(
            outcome,
            Outcome::Blocked {
                reason: "freeze window".to_owned()
            }
        );
        assert!(session.specs.lock().unwrap().is_empty());
        assert!(session.edits.lock().unwrap().is_empty());
        assert_eq!(session.hook_points(), [HookPoint::PreCompaction]);
        assert!(session.post_edit_counts.lock().unwrap().is_empty());

        let report = outcome.describe();
        assert!(report.contains("freeze window"), "{report}");
        assert!(!report.contains("failed"), "{report}");
    }

    #[tokio::test]
    async fn failures_fire_pre_compaction_but_never_post() {
        let failing = Fake::new(conversation(), Summarizer::Fails("no route".to_owned()));
        assert!(compact(&*failing, Trigger::Manual).await.is_err());
        assert_eq!(failing.hook_points(), [HookPoint::PreCompaction]);

        let silent = Fake::new(conversation(), answers("  \n"));
        assert!(compact(&*silent, Trigger::Manual).await.is_err());
        assert_eq!(silent.hook_points(), [HookPoint::PreCompaction]);

        let mut refused = Fake::new(conversation(), answers("summary"));
        Arc::get_mut(&mut refused).unwrap().refuses_edit = Some("`msg_9` is not here".to_owned());
        assert!(compact(&*refused, Trigger::Manual).await.is_err());
        assert_eq!(
            refused.hook_points(),
            [HookPoint::PreCompaction],
            "an edit that did not commit is never a post_compaction"
        );
        assert!(refused.post_edit_counts.lock().unwrap().is_empty());
    }

    use std::sync::Arc;
}
