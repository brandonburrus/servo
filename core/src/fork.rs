//! Where a fork is cut: the turn a person names, and every record of the source's
//! log the fork keeps.
//!
//! A fork is a copy of its source's log up to a finished turn, so the question
//! here is purely about the log: which records belong to "the session as it stood
//! after turn N". The store does the copying (`SessionStore::fork`).

use std::fmt;
use std::path::PathBuf;

use servo_agent_sdk::{BlobRef, CallId, ContentPart, Event, EventPayload, Sha256Hex, TurnReason};

/// Why a session cannot be forked where it was asked to be.
#[derive(Debug)]
pub enum ForkRefusal {
    /// The log has no turn that finished, so there is nothing to branch from.
    NoFinishedTurn,
    /// The turn asked for is not in the log.
    NoSuchTurn {
        /// The turn that was asked for, counted from 1.
        asked: u32,
        /// How many turns the log holds.
        turns: u32,
    },
    /// The turn is in the log but has no `turn.finished`: it is running, or the
    /// process that ran it died and no resume has repaired it yet.
    Unfinished {
        /// The turn, counted from 1.
        turn: u32,
    },
    /// The session was started by another session. A child runs with the
    /// commands its spawn granted, which a fork, being a session of its own,
    /// would not inherit.
    Child,
    /// A file a kept record cites is not in the source's directory, so the fork
    /// could not hold everything its log points at.
    Missing {
        /// The file that should be there.
        path: PathBuf,
    },
    /// A kept result tells the model where its saved output is by the whole path
    /// into the source's directory, as a log written before results named it
    /// through `$SESSION` does. The fork holds its own copy, but the model would
    /// still be sent to the source's, and the words cannot be changed without
    /// changing the request they were sent in, whose recorded hash covers them.
    AbsoluteSpill {
        /// The path the result names.
        path: PathBuf,
    },
}

impl fmt::Display for ForkRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFinishedTurn => write!(f, "it has no finished turn to fork"),
            Self::NoSuchTurn { asked, turns } => {
                let plural = if *turns == 1 { "" } else { "s" };
                write!(
                    f,
                    "it has no turn {asked}: its log holds {turns} turn{plural}"
                )
            }
            Self::Unfinished { turn } => write!(f, "turn {turn} has not finished"),
            Self::Child => write!(
                f,
                "it was started by another session, and only a session a person started can be forked"
            ),
            Self::Missing { path } => write!(f, "{} is missing", path.display()),
            Self::AbsoluteSpill { path } => write!(
                f,
                "a result it kept names its saved output by the full path {}, which a fork would still read from this session",
                path.display()
            ),
        }
    }
}

/// The records a fork keeps, and the turn they end on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cut {
    /// How many of the log's records the fork keeps, from the start.
    pub end: usize,
    /// The turn the fork ends on, counted from 1.
    pub turn: u32,
    /// How that turn finished.
    pub reason: TurnReason,
}

/// Where to cut `events` for a fork at `asked`, or at the latest finished turn.
///
/// Turns are counted by `turn.started`, from 1, because a turn id is minted from
/// the counter message and request ids share and so is not a turn number. The cut
/// keeps the turn's `turn.finished` and everything committed after it until the
/// next turn is asked for (a `user.message`, a `developer.message`, or a
/// `turn.started`): a `/model`, an
/// `/effort`, or a compaction between turns is part of how the session stood
/// before the next question, and it is the next question the fork replaces.
///
/// Any finished turn is a branch point, whatever its reason: a resume treats an
/// interrupted or failed turn as settled, so its transcript is as consistent as a
/// completed one's.
pub(crate) fn cut(events: &[Event], asked: Option<u32>) -> Result<Cut, ForkRefusal> {
    // Each turn in log order, with where and how it finished.
    let mut turns: Vec<(&str, Option<(usize, TurnReason)>)> = Vec::new();
    for (index, event) in events.iter().enumerate() {
        match &event.payload {
            EventPayload::TurnStarted { turn_id } => turns.push((turn_id.as_str(), None)),
            EventPayload::TurnFinished {
                turn_id, reason, ..
            } => {
                if let Some(turn) = turns
                    .iter_mut()
                    .rev()
                    .find(|(id, finished)| *id == turn_id.as_str() && finished.is_none())
                {
                    turn.1 = Some((index, *reason));
                }
            }
            _ => {}
        }
    }

    let count = u32::try_from(turns.len()).unwrap_or(u32::MAX);
    let number = match asked {
        Some(asked) if asked == 0 || asked > count => {
            if turns.is_empty() {
                return Err(ForkRefusal::NoFinishedTurn);
            }
            return Err(ForkRefusal::NoSuchTurn {
                asked,
                turns: count,
            });
        }
        Some(asked) => asked,
        None => turns
            .iter()
            .rposition(|(_, finished)| finished.is_some())
            .map(|index| u32::try_from(index + 1).unwrap_or(u32::MAX))
            .ok_or(ForkRefusal::NoFinishedTurn)?,
    };
    let (finished, reason) = turns[(number - 1) as usize]
        .1
        .ok_or(ForkRefusal::Unfinished { turn: number })?;
    let end = events[finished + 1..]
        .iter()
        .position(|event| {
            matches!(
                event.payload,
                EventPayload::UserMessage { .. }
                    | EventPayload::DeveloperMessage { .. }
                    | EventPayload::TurnStarted { .. }
            )
        })
        .map_or(events.len(), |offset| finished + 1 + offset);
    Ok(Cut {
        end,
        turn: number,
        reason,
    })
}

/// How many of `events` a copy of the session can be made from right now: the
/// longest prefix in which every call a reply announced has its result.
///
/// A transcript that ends in a reply whose calls have no results is not a valid
/// request on the wire, so a call still running takes the reply that announced it
/// out of the copy with it. A turn that has not finished does not matter: the copy
/// is a session of its own, and its resume closes the turn in memory. A result
/// answers one occurrence of its call id, because a provider may reuse an id from
/// one reply to the next.
pub(crate) fn settled(events: &[Event]) -> usize {
    let mut unanswered: Vec<&CallId> = Vec::new();
    let mut settled = 0;
    for (index, event) in events.iter().enumerate() {
        match &event.payload {
            EventPayload::ModelResponse { tool_calls, .. } => {
                unanswered.extend(tool_calls.iter().map(|call| &call.call_id));
            }
            // A command a person ran is the model's to read once it has finished, so
            // one still running is a result the next request does not carry yet.
            EventPayload::ShellStarted { shell_id, .. } => unanswered.push(shell_id),
            EventPayload::ToolFinished { call_id, .. }
            | EventPayload::ToolVetoed { call_id, .. }
            | EventPayload::ShellFinished {
                shell_id: call_id, ..
            } => {
                if let Some(at) = unanswered.iter().position(|open| *open == call_id) {
                    unanswered.remove(at);
                }
            }
            _ => {}
        }
        if unanswered.is_empty() {
            settled = index + 1;
        }
    }
    settled
}

/// The system prompt a request was sent with, by the hash that names its blob.
///
/// A request does not cite it by [`BlobRef`], so [`cited_blobs`] does not find it;
/// a hook that replaces the prompt makes it a blob the session record does not
/// name.
pub(crate) fn cited_prompt(payload: &EventPayload) -> Option<&Sha256Hex> {
    match payload {
        EventPayload::ModelRequest {
            system_prompt_sha256,
            ..
        } => Some(system_prompt_sha256),
        _ => None,
    }
}

/// Every blob a record cites, so a fork can hold each one it keeps.
///
/// The match is exhaustive on purpose: a new event that cites a blob has to be
/// added here, or a fork would copy a record whose blob it does not hold.
pub(crate) fn cited_blobs(payload: &EventPayload) -> Vec<&BlobRef> {
    match payload {
        EventPayload::SessionCreated {
            system_prompt_blob, ..
        }
        | EventPayload::SessionResumed {
            system_prompt_blob, ..
        }
        | EventPayload::SessionReloaded {
            system_prompt_blob, ..
        } => vec![system_prompt_blob],
        EventPayload::ModelRequest {
            messages_blob,
            tools_blob,
            ..
        } => messages_blob.iter().chain(tools_blob).collect(),
        EventPayload::ModelResponse { raw_blob, .. } => vec![raw_blob],
        // The files a person attached, which the message cites and nothing else
        // holds. Only these: a file a hook adds to a request lives in that
        // request's `messages_blob`, which is copied but not opened.
        EventPayload::UserMessage { content, .. } => content
            .iter()
            .filter_map(|part| match part {
                ContentPart::Image { blob, .. }
                | ContentPart::Document { blob, .. }
                | ContentPart::Audio { blob, .. } => Some(blob),
                _ => None,
            })
            .collect(),
        EventPayload::DeveloperMessage { .. }
        | EventPayload::ModelChanged { .. }
        | EventPayload::ReasoningChanged { .. }
        | EventPayload::SessionRenamed { .. }
        | EventPayload::TurnStarted { .. }
        | EventPayload::ModelDelta { .. }
        | EventPayload::ModelRetry { .. }
        | EventPayload::ModelError { .. }
        | EventPayload::ToolStarted { .. }
        | EventPayload::ToolOutput { .. }
        | EventPayload::ToolFinished { .. }
        | EventPayload::ToolVetoed { .. }
        | EventPayload::ShellStarted { .. }
        | EventPayload::ShellOutput { .. }
        | EventPayload::ShellFinished { .. }
        | EventPayload::PluginError { .. }
        | EventPayload::HookCompleted { .. }
        | EventPayload::SteerRefused { .. }
        | EventPayload::McpElicitationRequested { .. }
        | EventPayload::McpElicitationResolved { .. }
        | EventPayload::ChildSpawned { .. }
        | EventPayload::ContextEdit { .. }
        | EventPayload::TurnFinished { .. }
        | EventPayload::CommandReaped { .. }
        | EventPayload::CommandInvoked { .. }
        | EventPayload::CommandFinished { .. }
        | EventPayload::ApprovalRequested { .. }
        | EventPayload::ApprovalResolved { .. }
        | EventPayload::QuestionRequested { .. }
        | EventPayload::QuestionResolved { .. }
        | EventPayload::Warning { .. }
        | EventPayload::PluginEvent { .. } => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_sdk::{CallId, FinishReason, MsgId, ReqId, ToolCall, TurnId, Usage};

    use super::*;

    /// A log built from shorthand: `u` a user message, `d` a developer message,
    /// `s` a turn started, `f`
    /// a turn finished (`completed`), `i` one interrupted, `m` a model change.
    /// Turns are named in order, so `s` and `f` pair up the way a session
    /// writes them.
    fn log(shape: &str) -> Vec<Event> {
        let mut turn = 0;
        shape
            .chars()
            .enumerate()
            .map(|(index, kind)| {
                let payload = match kind {
                    'u' => EventPayload::UserMessage {
                        msg_id: MsgId::from(format!("msg_{index}")),
                        content: vec![ContentPart::Text {
                            text: "hello".to_owned(),
                        }],
                        steered: false,
                    },
                    'd' => EventPayload::DeveloperMessage {
                        msg_id: MsgId::from(format!("msg_{index}")),
                        content: "wake".to_owned(),
                        trigger: None,
                    },
                    's' => {
                        turn += 1;
                        EventPayload::TurnStarted {
                            turn_id: TurnId::from(format!("turn_{turn}")),
                        }
                    }
                    'f' | 'i' => EventPayload::TurnFinished {
                        turn_id: TurnId::from(format!("turn_{turn}")),
                        reason: if kind == 'f' {
                            TurnReason::Completed
                        } else {
                            TurnReason::Interrupted
                        },
                        stopped_by: None,
                    },
                    'm' => EventPayload::ModelChanged {
                        provider: "p".to_owned(),
                        model: "other".to_owned(),
                        api: "chat_completions".to_owned(),
                    },
                    'r' => EventPayload::SessionRenamed {
                        title: "a chosen name".to_owned(),
                        generated: false,
                    },
                    other => panic!("no record is spelled {other:?}"),
                };
                Event::committed(index as u64 + 1, "2026-12-18T10:00:00.000Z", payload)
            })
            .collect()
    }

    #[test]
    fn the_latest_finished_turn_is_the_default_and_keeps_the_whole_log() {
        let events = log("usfusfm");
        let cut = cut(&events, None).expect("a cut");
        assert_eq!(
            cut,
            Cut {
                end: events.len(),
                turn: 2,
                reason: TurnReason::Completed,
            },
            "the model change after the last turn is how the session stands now"
        );
    }

    #[test]
    fn an_earlier_turn_keeps_what_came_after_it_until_the_next_question() {
        let events = log("usfmusf");
        let cut = cut(&events, Some(1)).expect("a cut");
        assert_eq!(cut.turn, 1);
        assert_eq!(
            cut.end, 4,
            "the model change is kept and the next message is not"
        );
    }

    #[test]
    fn a_developer_wake_is_the_next_turn_and_is_not_kept() {
        let events = log("usfdsf");
        let cut = cut(&events, Some(1)).expect("a cut");
        assert_eq!(cut.end, 3, "the wake is left to the fork's own turns");
    }

    #[test]
    fn a_rename_after_a_turn_is_kept_with_the_turn_it_followed() {
        let events = log("usfrusf");
        let cut = cut(&events, Some(1)).expect("a cut");
        assert_eq!(cut.end, 4, "the rename is kept and the next message is not");
    }

    #[test]
    fn only_a_request_names_a_prompt_by_its_hash() {
        let events = log("r");
        assert!(
            cited_prompt(&events[0].payload).is_none(),
            "a rename names none"
        );
    }

    #[test]
    fn a_rename_cites_nothing() {
        assert!(cited_blobs(&log("r")[0].payload).is_empty());
    }

    #[test]
    fn a_turn_that_is_running_is_passed_over_by_default_and_refused_by_number() {
        let events = log("usfus");
        let cut = cut(&events, None).expect("the turn before the running one");
        assert_eq!((cut.turn, cut.end), (1, 3));
        assert!(matches!(
            super::cut(&events, Some(2)),
            Err(ForkRefusal::Unfinished { turn: 2 })
        ));
    }

    #[test]
    fn an_interrupted_turn_is_a_branch_point() {
        let events = log("usiusf");
        let cut = cut(&events, Some(1)).expect("a cut");
        assert_eq!(cut.reason, TurnReason::Interrupted);
        assert_eq!(cut.end, 3);
    }

    #[test]
    fn a_turn_the_log_does_not_have_is_refused_with_the_count() {
        let events = log("usfusf");
        for asked in [0, 3] {
            match cut(&events, Some(asked)) {
                Err(ForkRefusal::NoSuchTurn { asked: got, turns }) => {
                    assert_eq!((got, turns), (asked, 2));
                }
                other => panic!("turn {asked}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_log_with_no_finished_turn_has_nothing_to_fork() {
        for shape in ["", "u", "us"] {
            assert!(
                matches!(cut(&log(shape), None), Err(ForkRefusal::NoFinishedTurn)),
                "{shape:?}"
            );
        }
        assert!(matches!(
            cut(&log("u"), Some(1)),
            Err(ForkRefusal::NoFinishedTurn)
        ));
    }

    #[test]
    fn a_finish_for_a_turn_that_never_started_is_ignored() {
        let mut events = log("usf");
        events.insert(
            0,
            Event::committed(
                0,
                "2026-12-18T10:00:00.000Z",
                EventPayload::TurnFinished {
                    turn_id: TurnId::from("turn_9"),
                    reason: TurnReason::Error,
                    stopped_by: None,
                },
            ),
        );
        let cut = cut(&events, None).expect("a cut");
        assert_eq!((cut.turn, cut.reason), (1, TurnReason::Completed));
    }

    #[test]
    fn refusals_say_what_is_wrong() {
        let said = |refusal: ForkRefusal| refusal.to_string();
        assert_eq!(
            said(ForkRefusal::NoFinishedTurn),
            "it has no finished turn to fork"
        );
        assert_eq!(
            said(ForkRefusal::NoSuchTurn { asked: 3, turns: 1 }),
            "it has no turn 3: its log holds 1 turn"
        );
        assert_eq!(
            said(ForkRefusal::NoSuchTurn { asked: 3, turns: 2 }),
            "it has no turn 3: its log holds 2 turns"
        );
        assert_eq!(
            said(ForkRefusal::Unfinished { turn: 2 }),
            "turn 2 has not finished"
        );
        assert!(said(ForkRefusal::Child).contains("only a session a person started"));
        let spill = said(ForkRefusal::AbsoluteSpill {
            path: PathBuf::from("/s/outputs/call_1.txt"),
        });
        assert!(spill.contains("/s/outputs/call_1.txt"), "{spill}");
        assert!(spill.contains("full path"), "{spill}");
        assert_eq!(
            said(ForkRefusal::Missing {
                path: PathBuf::from("/s/blobs/x")
            }),
            "/s/blobs/x is missing"
        );
    }

    #[test]
    fn every_blob_a_record_cites_is_named() {
        let blob = |name: &str| BlobRef::new(format!("sha256:{name}"));
        let request: EventPayload = serde_json::from_value(serde_json::json!({
            "type": "model.request", "turn_id": "turn_1", "req_id": "req_1", "attempt": 1,
            "provider": "p", "api": "chat_completions", "encoder_version": 4, "model": "m",
            "message_ids": [], "messages_blob": "sha256:messages", "tools_blob": "sha256:tools",
            "params": {}, "system_prompt_sha256": "abc", "body_sha256": "def", "body_len": 1
        }))
        .expect("a request");
        assert_eq!(
            cited_blobs(&request),
            vec![&blob("messages"), &blob("tools")]
        );
        let bare: EventPayload = serde_json::from_value(serde_json::json!({
            "type": "model.request", "turn_id": "turn_1", "req_id": "req_1", "attempt": 1,
            "provider": "p", "api": "chat_completions", "encoder_version": 4, "model": "m",
            "message_ids": [], "params": {}, "system_prompt_sha256": "abc",
            "body_sha256": "def", "body_len": 1
        }))
        .expect("a request");
        assert!(cited_blobs(&bare).is_empty());
        let resumed: EventPayload = serde_json::from_value(serde_json::json!({
            "type": "session.resumed", "recovered_events": 1, "dropped_bytes": 0,
            "servo_version": "0", "system_prompt_sha256": "abc",
            "system_prompt_blob": "sha256:prompt"
        }))
        .expect("a resume");
        assert_eq!(cited_blobs(&resumed), vec![&blob("prompt")]);
        assert!(cited_blobs(&log("u")[0].payload).is_empty());
    }

    fn blob(name: &str) -> BlobRef {
        BlobRef::new(format!("sha256:{name}"))
    }

    fn user(content: Vec<ContentPart>) -> EventPayload {
        EventPayload::UserMessage {
            msg_id: MsgId::from("msg_1"),
            content,
            steered: false,
        }
    }

    /// The files a person attached are cited by the message and nowhere else, so
    /// a fork that did not copy them would hold a record it cannot read.
    #[test]
    fn a_user_message_cites_every_file_attached_to_it_in_order() {
        let message = user(vec![
            ContentPart::Image {
                media_type: "image/png".to_owned(),
                blob: blob("img"),
                name: Some("shot.png".to_owned()),
            },
            ContentPart::Document {
                media_type: "application/pdf".to_owned(),
                blob: blob("pdf"),
                name: "spec.pdf".to_owned(),
            },
            ContentPart::Text {
                text: "look".to_owned(),
            },
        ]);
        assert_eq!(cited_blobs(&message), vec![&blob("img"), &blob("pdf")]);
    }

    #[test]
    fn an_audio_attachment_is_cited_like_the_other_files() {
        let message = user(vec![
            ContentPart::Audio {
                media_type: "audio/wav".to_owned(),
                blob: blob("aud"),
                name: "memo.wav".to_owned(),
            },
            ContentPart::Text {
                text: "listen".to_owned(),
            },
        ]);
        assert_eq!(cited_blobs(&message), vec![&blob("aud")]);
    }

    #[test]
    fn a_user_message_of_text_alone_cites_nothing() {
        let message = user(vec![ContentPart::Text {
            text: "hi".to_owned(),
        }]);
        assert!(cited_blobs(&message).is_empty());
        assert!(cited_blobs(&user(Vec::new())).is_empty());
    }
    /// A log written call by call, for the cases a shorthand cannot name: each
    /// payload is numbered in the order it is given, the way a session commits.
    fn numbered(payloads: Vec<EventPayload>) -> Vec<Event> {
        payloads
            .into_iter()
            .enumerate()
            .map(|(index, payload)| {
                Event::committed(index as u64 + 1, "2026-12-18T10:00:00.000Z", payload)
            })
            .collect()
    }

    fn asked() -> EventPayload {
        user(vec![ContentPart::Text {
            text: "hello".to_owned(),
        }])
    }

    fn steered() -> EventPayload {
        EventPayload::UserMessage {
            msg_id: MsgId::from("msg_steered"),
            content: vec![ContentPart::Text {
                text: "use the v2 api".to_owned(),
            }],
            steered: true,
        }
    }

    fn opened() -> EventPayload {
        EventPayload::TurnStarted {
            turn_id: TurnId::from("turn_1"),
        }
    }

    fn closed(reason: TurnReason) -> EventPayload {
        EventPayload::TurnFinished {
            turn_id: TurnId::from("turn_1"),
            reason,
            stopped_by: None,
        }
    }

    /// A reply that announces `calls`, which is none for a reply that only talks.
    fn said(calls: &[&str]) -> EventPayload {
        EventPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from("msg_reply"),
            text: String::new(),
            tool_calls: calls
                .iter()
                .map(|call| ToolCall {
                    call_id: CallId::from(*call),
                    name: "bash".to_owned(),
                    arguments_raw: "{}".to_owned(),
                })
                .collect(),
            reasoning: None,
            thought_ms: None,
            finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
            usage: Usage::default(),
            latency_ms: 0,
            raw_blob: blob("reply"),
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        }
    }

    fn running(call: &str) -> EventPayload {
        EventPayload::ToolStarted {
            call_id: CallId::from(call),
            description: "check".to_owned(),
            command: "true".to_owned(),
            timeout_s: 120,
            shell: None,
        }
    }

    fn answered(call: &str) -> EventPayload {
        EventPayload::ToolFinished {
            call_id: CallId::from(call),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 1,
            output_inline: String::new(),
            output_path: None,
            output_bytes: 0,
            output_lines: 0,
            binary: false,
        }
    }

    fn refused(call: &str) -> EventPayload {
        EventPayload::ToolVetoed {
            call_id: CallId::from(call),
            plugin: "guard".to_owned(),
            reason: "not here".to_owned(),
        }
    }

    #[test]
    fn a_log_with_nothing_in_it_has_nothing_settled() {
        assert_eq!(settled(&[]), 0);
    }

    #[test]
    fn a_log_whose_every_call_has_its_result_is_settled_to_its_end() {
        let events = numbered(vec![
            asked(),
            opened(),
            said(&["call_1"]),
            running("call_1"),
            answered("call_1"),
            said(&[]),
            closed(TurnReason::Completed),
        ]);
        assert_eq!(settled(&events), events.len());
    }

    #[test]
    fn a_reply_whose_call_is_still_running_is_left_out_with_its_call() {
        let events = numbered(vec![
            asked(),
            opened(),
            said(&["call_1"]),
            running("call_1"),
        ]);
        assert_eq!(
            settled(&events),
            2,
            "the question stays and the reply that announced the call does not"
        );
    }

    #[test]
    fn a_reply_with_one_call_unanswered_is_left_out_whole() {
        let events = numbered(vec![
            asked(),
            opened(),
            said(&["call_1", "call_2"]),
            running("call_1"),
            answered("call_1"),
        ]);
        assert_eq!(
            settled(&events),
            2,
            "a transcript ending in a reply with a call unanswered is not valid"
        );
    }

    #[test]
    fn a_call_a_plugin_refused_counts_as_answered() {
        let events = numbered(vec![
            asked(),
            opened(),
            said(&["call_1"]),
            refused("call_1"),
        ]);
        assert_eq!(settled(&events), events.len());
    }

    #[test]
    fn a_call_id_a_provider_reused_is_answered_once_per_occurrence() {
        let reused = numbered(vec![
            asked(),
            opened(),
            said(&["call_1"]),
            answered("call_1"),
            said(&["call_1"]),
        ]);
        assert_eq!(
            settled(&reused),
            4,
            "the earlier result does not answer the later call"
        );

        let both = numbered(vec![
            asked(),
            opened(),
            said(&["call_1"]),
            answered("call_1"),
            said(&["call_1"]),
            answered("call_1"),
        ]);
        assert_eq!(settled(&both), both.len());
    }

    #[test]
    fn input_steered_in_after_the_results_is_kept() {
        let events = numbered(vec![
            asked(),
            opened(),
            said(&["call_1"]),
            answered("call_1"),
            steered(),
            said(&["call_2"]),
        ]);
        assert_eq!(
            settled(&events),
            5,
            "the next request carries the steered words, so the copy does too"
        );
    }

    #[test]
    fn an_interrupted_turn_that_answered_every_call_is_settled_whole() {
        let mut skipped = answered("call_2");
        if let EventPayload::ToolFinished { interrupted, .. } = &mut skipped {
            *interrupted = true;
        }
        let events = numbered(vec![
            asked(),
            opened(),
            said(&["call_1", "call_2"]),
            answered("call_1"),
            skipped,
            closed(TurnReason::Interrupted),
        ]);
        assert_eq!(settled(&events), events.len());
    }

    #[test]
    fn a_turn_still_open_is_settled_once_every_call_is_answered() {
        let events = numbered(vec![
            asked(),
            opened(),
            said(&["call_1"]),
            answered("call_1"),
        ]);
        assert_eq!(
            settled(&events),
            events.len(),
            "the copy's own resume closes the turn the parent has not"
        );
    }

    fn shell_started(command: &str) -> EventPayload {
        EventPayload::ShellStarted {
            shell_id: CallId::from("shell_1"),
            command: command.to_owned(),
            timeout_s: 120,
        }
    }

    fn shell_finished(command: &str) -> EventPayload {
        EventPayload::ShellFinished {
            shell_id: CallId::from("shell_1"),
            msg_id: MsgId::from("msg_9"),
            command: command.to_owned(),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 1,
            output_inline: "ok".to_owned(),
            output_path: None,
            output_bytes: 2,
            output_lines: 1,
            binary: false,
        }
    }

    #[test]
    fn a_command_a_person_is_still_running_is_left_out_of_the_copy() {
        let events = numbered(vec![
            asked(),
            opened(),
            said(&[]),
            closed(TurnReason::Completed),
            shell_started("make"),
        ]);
        assert_eq!(
            settled(&events),
            4,
            "the next request does not carry the command until it has finished"
        );
    }

    #[test]
    fn a_command_a_person_ran_to_its_end_is_settled_whole() {
        let events = numbered(vec![
            asked(),
            opened(),
            said(&[]),
            closed(TurnReason::Completed),
            shell_started("make"),
            shell_finished("make"),
        ]);
        assert_eq!(settled(&events), events.len());
    }

    #[test]
    fn a_result_for_a_call_nobody_announced_moves_nothing() {
        let events = numbered(vec![asked(), answered("call_9")]);
        assert_eq!(settled(&events), events.len());
    }
}
