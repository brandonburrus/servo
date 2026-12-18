//! Compacting a session: summarize the older messages with a summarizer child and
//! commit one `context.edit` that replaces them.

use servo_agent_sdk::{
    ChildSpec, CommandFilter, ContextEdit, ContextEntry, ModelRole, MsgId, ReplyEnd, SessionHandle,
    pinned_ids, removed_ids,
};

/// What the summarizer child is told it is.
const SYSTEM_PROMPT: &str = "You compress the earlier part of a coding agent's conversation so \
the agent can keep working with less context. Write a faithful summary of what the messages \
below establish: the task and the user's requirements, the decisions made and why, the files \
and commands that matter and what they showed, what is done, and what is still open. Keep \
names, paths, identifiers, and error text exactly as written. Add nothing the messages do not \
say. Answer with the summary only, as plain text. You have no tools.";

/// What a compaction did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Everything before the last turn is pinned, already out of the view, or
    /// absent: there was nothing to replace.
    Nothing,
    /// The older messages were replaced by one summary.
    Compacted {
        /// How many messages the summary stands in for.
        replaced: usize,
        /// Bytes those messages added to the transcript, with their results.
        removed_bytes: usize,
        /// Bytes of the summary that replaced them.
        summary_bytes: usize,
        /// The input tokens the last request used, when a reply has reported them.
        tokens_before: Option<u64>,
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
            Self::Compacted {
                replaced,
                removed_bytes,
                summary_bytes,
                tokens_before,
            } => {
                // Four bytes a token is the usual rough rule, and it is only a rough
                // one: the real number is the next reply's `input_tokens`.
                let saved = removed_bytes.saturating_sub(*summary_bytes) / 4;
                let before = tokens_before
                    .map(|tokens| format!(" The last request used {tokens} tokens.",))
                    .unwrap_or_default();
                format!(
                    "compacted {replaced} messages into one summary, freeing roughly {saved} \
                     tokens.{before} The last turn and pinned messages are kept as they were. \
                     The provider's prompt cache is invalidated from the first replaced message \
                     on, so the next request is a cache miss from there."
                )
            }
        }
    }
}

/// Summarize everything before the last turn that is not pinned, and replace it.
///
/// The last turn is the last user message and what followed it: it stays as it is,
/// and so do pinned messages. Nothing is committed unless the summarizer answered,
/// so a failure leaves the session exactly as it was.
///
/// # Errors
///
/// A one-line reason, whichever step failed: reading the context, starting the
/// summarizer, an empty answer, or the session refusing the edit.
pub(crate) async fn compact(session: &dyn SessionHandle) -> Result<Outcome, String> {
    let info = session
        .context()
        .await
        .map_err(|error| format!("the context could not be read: {error}"))?;
    let Some(last_turn) = info.entries.iter().rposition(|entry| entry.role == "user") else {
        return Ok(Outcome::Nothing);
    };
    let pinned = pinned_ids(&info.edits);
    let removed = removed_ids(&info.edits);
    let older: Vec<&ContextEntry> = info.entries[..last_turn]
        .iter()
        .filter(|entry| !pinned.contains(&entry.id) && !removed.contains(&entry.id))
        .collect();
    if older.is_empty() {
        return Ok(Outcome::Nothing);
    }
    let ids: Vec<MsgId> = older.iter().map(|entry| entry.id.clone()).collect();
    let removed_bytes = older.iter().map(|entry| entry.bytes).sum();

    let transcript = session
        .context_text(&ids)
        .await
        .map_err(|error| format!("the messages could not be read: {error}"))?;
    let spec = ChildSpec::new(format!("Summarize these earlier messages.\n\n{transcript}"))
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
    Ok(Outcome::Compacted {
        replaced: ids.len(),
        removed_bytes,
        summary_bytes: summary.len(),
        tokens_before: info.last_input_tokens,
    })
}

#[cfg(test)]
pub(crate) mod fake {
    //! A session that holds a context, to compact against.

    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use servo_agent_sdk::{
        ChildSpec, ContextEdit, ContextEntry, ContextInfo, Error, EventStream, ModelInfo, MsgId,
        Result, SessionHandle, SessionId, SessionSnapshot, Spawned, TurnId, TurnOutcome,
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
        pub specs: Mutex<Vec<ChildSpec>>,
        pub edits: Mutex<Vec<ContextEdit>>,
    }

    impl Fake {
        pub(crate) fn new(info: ContextInfo, summarizer: Summarizer) -> Arc<Self> {
            Arc::new(Self {
                info,
                summarizer,
                refuses_edit: None,
                specs: Mutex::new(Vec::new()),
                edits: Mutex::new(Vec::new()),
            })
        }
    }

    pub(crate) fn entry(id: &str, role: &'static str, bytes: usize) -> ContextEntry {
        ContextEntry {
            id: id.into(),
            role,
            bytes,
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
                    session: Arc::new(Self {
                        info: ContextInfo::default(),
                        summarizer: Summarizer::Fails("a child".to_owned()),
                        refuses_edit: None,
                        specs: Mutex::new(Vec::new()),
                        edits: Mutex::new(Vec::new()),
                    }),
                    reply: reply.clone(),
                }),
                Summarizer::EndsEarly(reply, end) => Ok(Spawned {
                    end: *end,
                    session: Arc::new(Self {
                        info: ContextInfo::default(),
                        summarizer: Summarizer::Fails("a child".to_owned()),
                        refuses_edit: None,
                        specs: Mutex::new(Vec::new()),
                        edits: Mutex::new(Vec::new()),
                    }),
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
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_sdk::ContextEdit;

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

        let outcome = compact(&*session).await.expect("compacts");

        assert_eq!(
            outcome,
            Outcome::Compacted {
                replaced: 4,
                removed_bytes: 1900,
                summary_bytes: "the build was fixed".len(),
                tokens_before: Some(7000),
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

    #[tokio::test]
    async fn the_summarizer_is_a_toolless_child_on_the_summarizer_role_told_what_to_read() {
        let session = Fake::new(conversation(), answers("summary"));

        compact(&*session).await.expect("compacts");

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
    async fn pinned_and_already_removed_messages_are_left_alone() {
        let mut info = conversation();
        info.edits = vec![
            ContextEdit::pin(ids(&["msg_2"])),
            ContextEdit::drop_messages(ids(&["msg_1"])),
        ];
        let session = Fake::new(info, answers("summary"));

        let outcome = compact(&*session).await.expect("compacts");

        let edits = session.edits.lock().unwrap().clone();
        assert_eq!(
            edits,
            [ContextEdit::summarize(ids(&["msg_3", "msg_4"]), "summary")],
            "msg_1 is gone and msg_2 is pinned"
        );
        assert!(matches!(outcome, Outcome::Compacted { replaced: 2, .. }));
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

            assert_eq!(compact(&*session).await.unwrap(), Outcome::Nothing);
            assert!(session.specs.lock().unwrap().is_empty());
            assert!(session.edits.lock().unwrap().is_empty());
        }

        let mut only_pins = conversation();
        only_pins.edits = vec![ContextEdit::pin(ids(&["msg_1", "msg_2", "msg_3", "msg_4"]))];
        let session = Fake::new(only_pins, answers("summary"));
        assert_eq!(compact(&*session).await.unwrap(), Outcome::Nothing);
        assert!(
            session.specs.lock().unwrap().is_empty(),
            "only pins before the last turn"
        );
    }

    #[tokio::test]
    async fn a_summarizer_that_fails_or_says_nothing_commits_nothing() {
        let failing = Fake::new(conversation(), Summarizer::Fails("no route".to_owned()));
        let error = compact(&*failing).await.unwrap_err();
        assert!(
            error.contains("summarizer failed") && error.contains("no route"),
            "{error}"
        );
        assert!(failing.edits.lock().unwrap().is_empty());

        let silent = Fake::new(conversation(), answers("  \n"));
        let error = compact(&*silent).await.unwrap_err();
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

            let error = compact(&*session).await.unwrap_err();

            assert!(error.contains(said), "{end:?}: {error}");
            assert!(session.edits.lock().unwrap().is_empty(), "{end:?}");
        }
    }

    #[tokio::test]
    async fn the_summarizer_is_offered_no_tools_at_all() {
        let session = Fake::new(conversation(), answers("summary"));

        compact(&*session).await.expect("compacts");

        assert!(session.specs.lock().unwrap()[0].no_tools);
    }

    #[tokio::test]
    async fn a_refused_edit_is_a_failure_not_a_success() {
        let mut session = Fake::new(conversation(), answers("summary"));
        Arc::get_mut(&mut session).unwrap().refuses_edit = Some("`msg_9` is not here".to_owned());

        let error = compact(&*session).await.unwrap_err();

        assert!(
            error.contains("could not be applied") && error.contains("msg_9"),
            "{error}"
        );
    }

    #[test]
    fn the_report_says_what_was_replaced_roughly_what_it_saved_and_the_cache_cost() {
        let report = Outcome::Compacted {
            replaced: 4,
            removed_bytes: 4_000,
            summary_bytes: 400,
            tokens_before: Some(7000),
        }
        .describe();
        assert!(report.contains("compacted 4 messages"), "{report}");
        assert!(report.contains("roughly 900 tokens"), "{report}");
        assert!(report.contains("7000 tokens"), "{report}");
        assert!(report.contains("cache"), "{report}");

        let no_usage = Outcome::Compacted {
            replaced: 1,
            removed_bytes: 10,
            summary_bytes: 50,
            tokens_before: None,
        }
        .describe();
        assert!(
            no_usage.contains("roughly 0 tokens"),
            "a summary longer than its source saves none: {no_usage}"
        );
        assert!(!no_usage.contains("last request used"), "{no_usage}");

        assert!(Outcome::Nothing.describe().contains("nothing to compact"));
    }

    use std::sync::Arc;
}
