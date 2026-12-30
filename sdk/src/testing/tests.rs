use futures::FutureExt as _;

use super::*;
use crate::EventPayload;

fn test_fold(events: Vec<Event>) -> SessionSnapshot {
    use crate::{SessionInfo, TurnRecord};
    let mut snapshot = SessionSnapshot::default();
    for event in events {
        match event.payload {
            EventPayload::SessionCreated {
                session_id,
                cwd,
                model,
                provider,
                api,
                executor,
                servo_version,
                system_prompt_sha256,
                reasoning_effort,
                ..
            } => {
                snapshot.session = Some(SessionInfo::new(
                    session_id,
                    cwd,
                    model,
                    provider,
                    api,
                    executor,
                    servo_version,
                    system_prompt_sha256,
                    reasoning_effort,
                ));
            }
            EventPayload::ModelChanged {
                provider,
                model,
                api,
                ..
            } => {
                if let Some(session) = snapshot.session.as_mut() {
                    session.provider = provider;
                    session.model = model;
                    session.api = api;
                }
            }
            EventPayload::UserMessage {
                msg_id, content, ..
            } => {
                snapshot.messages.push(crate::Message::User {
                    content,
                    name: None,
                });
                snapshot.ids.push(Some(msg_id));
            }
            EventPayload::DeveloperMessage { content, .. } => {
                snapshot
                    .messages
                    .push(crate::Message::Developer { content });
                snapshot.ids.push(None);
            }
            EventPayload::ModelResponse { blocks, .. } => {
                snapshot
                    .messages
                    .push(crate::Message::assistant_blocks(blocks));
                snapshot.ids.push(None);
            }
            EventPayload::TurnStarted { turn_id } => {
                snapshot.turns.push(TurnRecord::new(turn_id, None));
            }
            EventPayload::TurnFinished {
                turn_id, reason, ..
            } => {
                if let Some(turn) = snapshot.turns.iter_mut().find(|t| t.turn_id == turn_id) {
                    turn.reason = Some(reason);
                }
            }
            _ => {}
        }
    }
    snapshot
}

#[tokio::test]
async fn a_scripted_turn_answers_with_its_id() {
    let session = FakeSession::with_script(test_fold, [FakeTurn::new("hi", "hello")]);
    let sent = session.send(crate::Input::new("hi")).await.unwrap();
    let outcome = session.finish_turn();
    assert_eq!(outcome.turn_id, sent);
    assert_eq!(outcome.text, "hello");
    assert_eq!(session.sent(), ["hi"]);
    assert!(!session.is_busy());
}

/// A handle that cannot steer must not claim a delivery it did not make: the
/// default sends the input as a turn and says it was queued.
#[tokio::test]
async fn a_handle_that_cannot_steer_queues_the_input_and_says_so() {
    let session = FakeSession::with_script(test_fold, [FakeTurn::new("use v2", "ok")]);
    let delivery = session.steer(crate::Input::new("use v2")).await.unwrap();
    let outcome = session.finish_turn();
    assert_eq!(delivery, crate::Delivery::Queued(outcome.turn_id));
    assert_eq!(session.sent(), ["use v2"]);
}

#[tokio::test]
async fn a_turn_starts_when_it_is_sent_and_ends_when_it_is_finished() {
    let session = FakeSession::with_script(test_fold, [FakeTurn::new("hi", "hello")]);
    session.send(crate::Input::new("hi")).await.unwrap();
    session.finish_turn();
    let events: Vec<Event> = FakeSession::lock(&session.events).clone();
    assert_eq!(events.len(), 5);
    assert!(
        matches!(&events[0].payload, EventPayload::SessionCreated { .. }),
        "the log opens with the session it describes"
    );
    let EventPayload::UserMessage { content, .. } = &events[1].payload else {
        panic!("the input is committed before the turn that answers it");
    };
    assert!(matches!(&content[0], ContentPart::Text { text } if text == "hi"));
    assert!(matches!(
        &events[2].payload,
        EventPayload::TurnStarted { .. }
    ));
    let EventPayload::ModelResponse { blocks, .. } = &events[3].payload else {
        panic!("the reply is committed between the two turn events");
    };
    assert_eq!(
        crate::Message::assistant_blocks(blocks.clone()).text(),
        "hello"
    );
    assert!(matches!(
        &events[4].payload,
        EventPayload::TurnFinished { .. }
    ));
    let folded = test_fold(events);
    assert_eq!(folded.messages.len(), 2);
}

#[tokio::test]
async fn a_subscriber_sees_what_was_committed_before_it_subscribed() {
    let session = FakeSession::new(test_fold);
    session.commit(CommittedPayload::TurnStarted {
        turn_id: TurnId::from("turn-9"),
    });
    let mut stream = session.subscribe(Some(0)).await.unwrap();
    let StreamItem::Event { event, .. } = stream.next().await.expect("replayed") else {
        panic!("a replay is an event");
    };
    assert_eq!(event.seq(), Some(1));
}

#[tokio::test]
async fn subscribing_without_a_sequence_starts_at_the_live_stream() {
    let session = FakeSession::new(test_fold);
    session.commit(CommittedPayload::TurnStarted {
        turn_id: TurnId::from("turn-9"),
    });
    let mut stream = session.subscribe(None).await.unwrap();
    session.commit(CommittedPayload::TurnStarted {
        turn_id: TurnId::from("turn-10"),
    });
    let StreamItem::Event { event, .. } = stream.next().await.expect("one after subscribing")
    else {
        panic!("a live event is an event");
    };
    assert!(
        matches!(
            &event.payload,
            EventPayload::TurnStarted { turn_id } if turn_id.as_str() == "turn-10"
        ),
        "the earlier event is not replayed"
    );
}

#[tokio::test]
async fn an_event_committed_as_the_stream_is_opened_is_not_lost() {
    let session = Arc::new(FakeSession::new(test_fold));
    let opening = {
        let session = Arc::clone(&session);
        tokio::spawn(async move { session.subscribe(Some(0)).await })
    };
    session.commit(CommittedPayload::TurnStarted {
        turn_id: TurnId::from("turn-9"),
    });
    let mut stream = opening.await.unwrap().unwrap();
    session.commit(CommittedPayload::TurnStarted {
        turn_id: TurnId::from("turn-10"),
    });
    let mut seqs = Vec::new();
    while seqs.len() < 2 {
        match stream.next().await.expect("still subscribed") {
            StreamItem::Event { event, .. } => seqs.extend(event.seq()),
            StreamItem::Lagged { .. } => {}
        }
    }
    assert_eq!(seqs, [1, 2]);
}

/// A surface that joins is given the end of the log and then what follows, and asks for
/// the rest of it.
#[tokio::test]
async fn a_surface_that_joins_reads_the_log_in_pages() {
    let turn_starts = |turn: &str| CommittedPayload::TurnStarted {
        turn_id: TurnId::from(turn),
    };
    let session = FakeSession::new(test_fold);
    for turn in ["1", "2", "3", "4"] {
        session.commit(turn_starts(turn));
    }
    let numbers = |page: &HistoryPage| {
        let numbers = page.events.iter().filter_map(Event::seq);
        (numbers.collect::<Vec<_>>(), page.more)
    };
    // The first event is the one that says what the session is.
    let mut joined = session
        .watch(WatchFrom::Newest(2))
        .await
        .expect("it is joined");
    assert_eq!(numbers(&joined.moment.page), (vec![4, 5], true));
    assert_eq!(joined.moment.position, 5);
    let older = session.history(4, 2).await.expect("a page");
    assert_eq!(numbers(&older), (vec![2, 3], true));
    let oldest = session.history(2, 2).await.expect("a page");
    assert_eq!(numbers(&oldest), (vec![1], false));
    assert_eq!(
        numbers(&session.history(1, 2).await.expect("a page")),
        (vec![], false)
    );

    session.commit(turn_starts("5"));
    let Some(StreamItem::Event { event, .. }) = joined.events.next().await else {
        panic!("it goes on");
    };
    assert_eq!(event.seq(), Some(6), "nothing is given twice");

    let back = session
        .watch(WatchFrom::After(4))
        .await
        .expect("it is joined");
    assert_eq!(numbers(&back.moment.page), (vec![5, 6], true));
    assert!(session.watch(WatchFrom::After(7)).await.is_err());
}

#[tokio::test]
async fn a_subscriber_that_falls_behind_loses_no_committed_event() {
    let session = FakeSession::new(test_fold);
    let mut stream = session.subscribe(Some(0)).await.unwrap();
    for turn in 0..100 {
        session.commit(CommittedPayload::TurnStarted {
            turn_id: TurnId::from(format!("turn-{turn}")),
        });
    }
    let mut seqs = Vec::new();
    while seqs.len() < 100 {
        match stream.next().await.expect("still subscribed") {
            StreamItem::Event { event, .. } => seqs.extend(event.seq()),
            StreamItem::Lagged { dropped } => assert!(dropped > 0, "a lag reports a gap"),
        }
    }
    assert_eq!(seqs, (1..=100).collect::<Vec<u64>>(), "every seq, in order");
}

#[tokio::test]
async fn a_subscriber_can_resume_after_the_last_sequence_number_it_saw() {
    let session = FakeSession::new(test_fold);
    for turn in ["turn-1", "turn-2"] {
        session.commit(CommittedPayload::TurnStarted {
            turn_id: TurnId::from(turn),
        });
    }
    let mut stream = session.subscribe(Some(1)).await.unwrap();
    let StreamItem::Event { event, .. } = stream.next().await.expect("one after 1") else {
        panic!("a replay is an event");
    };
    assert_eq!(event.seq(), Some(2));
}

#[tokio::test]
async fn a_turn_the_script_does_not_answer_fails_the_send() {
    let empty = FakeSession::new(test_fold);
    let error = empty.ask("hi").await.unwrap_err();
    assert!(
        error.to_string().contains("nothing left in its script"),
        "{error}"
    );

    let planned = FakeSession::with_script(test_fold, [FakeTurn::new("hi", "hello")]);
    let error = planned.ask("bye").await.unwrap_err();
    assert!(error.to_string().contains("its script answers"), "{error}");
    assert!(planned.sent().is_empty(), "a refused send is not a turn");
    assert!(!planned.is_busy());
}

#[tokio::test]
async fn two_sends_are_answered_in_the_order_they_were_made() {
    let session = FakeSession::with_script(
        test_fold,
        [
            FakeTurn::new("one", "first"),
            FakeTurn::new("two", "second"),
        ],
    );
    let first = session.send(crate::Input::new("one")).await.unwrap();
    let second = session.send(crate::Input::new("two")).await.unwrap();
    let ended = session.finish_turn();
    assert_eq!(ended.turn_id, first);
    assert_eq!(ended.text, "first");
    assert!(session.is_busy(), "the second turn is still in flight");
    let ended = session.finish_turn();
    assert_eq!(ended.turn_id, second);
    assert_eq!(ended.text, "second");
    assert!(!session.is_busy());
}

#[tokio::test]
async fn a_snapshot_folds_the_events_the_session_committed() {
    let session = FakeSession::with_script(test_fold, [FakeTurn::new("hi", "hello")]);
    session.send(crate::Input::new("hi")).await.unwrap();
    session.finish_turn();
    let snapshot = session.snapshot().await.unwrap();
    assert_eq!(snapshot.turns.len(), 1);
    assert_eq!(snapshot.turns[0].turn_id.as_str(), "turn-0");
}

#[tokio::test]
async fn interrupting_a_busy_session_ends_its_turn() {
    let session = FakeSession::with_script(test_fold, [FakeTurn::new("hi", "hello")]);
    session.send(crate::Input::new("hi")).await.unwrap();
    session.interrupt().await.unwrap();
    assert_eq!(session.interrupts(), 1);
    assert!(!session.is_busy());
    assert_eq!(
        session.wait_idle().await.unwrap().reason,
        TurnReason::Interrupted
    );
}

#[tokio::test]
async fn a_manager_remembers_what_it_opened() {
    let manager = FakeManager::new(test_fold).warning("no history file", "start a fresh session");
    let opened = manager
        .create(CreateOpts::none().with_model("fake/fast"))
        .await
        .unwrap();
    assert_eq!(
        opened.warnings,
        [crate::Warning::new(
            "no history file",
            "start a fresh session"
        )]
    );
    let resumed = manager
        .resume(ResumeOpts::new(ResumeTarget::Latest, "/fake"))
        .await
        .unwrap();
    assert_eq!(resumed.session.id(), opened.session.id());
    assert_eq!(
        manager.list(ListFilter::all()).await.unwrap().entries.len(),
        1
    );
}

#[tokio::test]
async fn an_ask_answers_its_own_turn_and_leaves_the_one_before_it_open() {
    let session = FakeSession::with_script(
        test_fold,
        [
            FakeTurn::new("one", "first"),
            FakeTurn::new("two", "second"),
        ],
    );
    session.send(crate::Input::new("one")).await.unwrap();
    // The answer belongs to the turn this send started, not to the head of a
    // queue that another frontend's turn is still sitting at.
    assert_eq!(session.ask("two").await.unwrap(), "second");
    assert!(session.is_busy(), "the first turn is still in flight");
    assert_eq!(session.finish_turn().text, "first");
    assert!(!session.is_busy());
}

#[tokio::test]
async fn a_waiter_woken_by_one_turn_reads_the_outcome_that_turn_recorded() {
    let session = Arc::new(FakeSession::with_script(
        test_fold,
        [
            FakeTurn::new("one", "first"),
            FakeTurn::new("two", "second"),
        ],
    ));
    session.send(crate::Input::new("one")).await.unwrap();
    session.send(crate::Input::new("two")).await.unwrap();
    let waiting = {
        let session = Arc::clone(&session);
        tokio::spawn(async move { session.wait_idle().await })
    };
    // The first turn ending must not hand the waiter the outcome left over
    // from before it, and must wake it even though a turn follows.
    while !waiting.is_finished() {
        session.finish_turn();
        tokio::task::yield_now().await;
        if !session.is_busy() {
            break;
        }
    }
    assert_eq!(waiting.await.unwrap().unwrap().text, "second");
}

#[tokio::test]
async fn a_switch_is_committed_for_a_frontend_that_reads_the_stream() {
    let session = FakeSession::new(test_fold);
    let info = session.set_model("fake/fast").await.unwrap();
    assert_eq!(info.model, "fast");
    let events: Vec<Event> = FakeSession::lock(&session.events).clone();
    let Some(EventPayload::ModelChanged {
        provider, model, ..
    }) = events.iter().find_map(|event| match &event.payload {
        EventPayload::ModelChanged { .. } => Some(&event.payload),
        _ => None,
    })
    else {
        panic!("a switch is an event");
    };
    assert_eq!((provider.as_str(), model.as_str()), ("fake", "fast"));
}

/// Two switches from different threads are two commits, and the log has to
/// end on the model the session is on: a fold that disagreed with the live
/// session would have a surface drawing one model and sending to another.
#[test]
fn a_switch_beside_another_leaves_the_log_on_the_live_model() {
    let session = FakeSession::new(test_fold);
    let specs = ["fake/fast", "fake/slow", "fake/wide", "fake/narrow"];
    for _ in 0..256 {
        let start = std::sync::Barrier::new(specs.len());
        std::thread::scope(|scope| {
            for spec in specs {
                let (session, start) = (&session, &start);
                scope.spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .build()
                        .unwrap();
                    start.wait();
                    runtime.block_on(session.set_model(spec)).unwrap();
                });
            }
        });
        let committed = FakeSession::lock(&session.events)
            .iter()
            .rev()
            .find_map(|event| match &event.payload {
                EventPayload::ModelChanged { model, .. } => Some(model.clone()),
                _ => None,
            });
        assert_eq!(
            committed.as_deref(),
            Some(session.model_info().model.as_str()),
            "the last switch in the log is the model the session is on"
        );
    }
}

#[test]
fn an_ask_whose_turn_another_caller_ended_is_still_answered() {
    let session = FakeSession::new(test_fold);
    for _ in 0..128 {
        // One turn each, so a turn an interrupt takes first is one no asker
        // is left waiting on.
        session.extend((0..3).map(|_| FakeTurn::new("hi", "hello")));
        let start = std::sync::Barrier::new(6);
        std::thread::scope(|scope| {
            for asking in [true, true, true, false, false, false] {
                let (session, start) = (&session, &start);
                scope.spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .build()
                        .unwrap();
                    start.wait();
                    if asking {
                        // Interrupted before it ended means an empty answer,
                        // which is the reply a cancelled turn has.
                        let answer = runtime.block_on(session.ask("hi")).unwrap();
                        assert!(answer == "hello" || answer.is_empty());
                    } else {
                        runtime.block_on(session.interrupt()).unwrap();
                    }
                });
            }
        });
        assert!(!session.is_busy(), "every turn this round sent has ended");
    }
}

#[tokio::test]
async fn a_live_only_subscriber_that_lags_is_not_given_the_history() {
    let session = FakeSession::new(test_fold);
    for turn in 0..3 {
        session.commit(CommittedPayload::TurnStarted {
            turn_id: TurnId::from(format!("turn-{turn}")),
        });
    }
    let mut stream = session.subscribe(None).await.unwrap();
    for turn in 3..100 {
        session.commit(CommittedPayload::TurnStarted {
            turn_id: TurnId::from(format!("turn-{turn}")),
        });
    }
    while let Some(item) = stream.next().await {
        if let StreamItem::Event { event, .. } = &item {
            assert!(event.seq().is_some_and(|seq| seq > 3), "{event:?}");
            if event.seq() == Some(99) {
                break;
            }
        }
    }
}

#[tokio::test]
async fn a_session_nothing_has_happened_to_still_has_a_log() {
    let session = FakeSession::new(test_fold)
        .at_depth(1)
        .in_dir("/work")
        .on_model("fake/fast");
    let snapshot = session.snapshot().await.unwrap();
    let opened = snapshot.session.expect("the log says what the session is");
    assert_eq!(opened.session_id, session.id());
    assert_eq!(opened.cwd, "/work");
    assert_eq!(opened.model, "fast");
}

#[tokio::test]
async fn a_model_set_before_the_directory_does_not_open_the_log_early() {
    // The builder's order must not decide what the log says: a session asked
    // for a model first still opens on the directory it was given after.
    let session = FakeSession::new(test_fold)
        .on_model("fake/fast")
        .in_dir("/work");
    let snapshot = session.snapshot().await.unwrap();
    let opened = snapshot.session.expect("the log says what the session is");
    assert_eq!(opened.cwd, "/work");
    assert_eq!(opened.model, "fast");
    assert_eq!(snapshot.messages.len(), 0, "no switch was committed");
}

#[tokio::test]
async fn a_switch_reaches_a_snapshot_through_the_opened_session() {
    let session = FakeSession::new(test_fold);
    session.set_model("fake/fast").await.unwrap();
    let snapshot = session.snapshot().await.unwrap();
    assert_eq!(
        snapshot.session.expect("a session is open").model,
        "fast",
        "a switch a frontend made is the model the snapshot reads"
    );
    assert_eq!(snapshot.messages.len(), 0);
}

#[test]
fn a_finish_cannot_publish_a_reply_before_the_prompt_it_answers() {
    use std::sync::Barrier;
    use std::sync::atomic::AtomicBool;

    let session = Arc::new(FakeSession::with_script(
        test_fold,
        (0..200).map(|n| FakeTurn::new(format!("in-{n}"), format!("out-{n}"))),
    ));
    let barrier = Arc::new(Barrier::new(2));
    let sent_all = Arc::new(AtomicBool::new(false));
    let sender = {
        let session = Arc::clone(&session);
        let barrier = Arc::clone(&barrier);
        let sent_all = Arc::clone(&sent_all);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a runtime");
            barrier.wait();
            for n in 0..200 {
                runtime
                    .block_on(session.send(crate::Input::new(format!("in-{n}"))))
                    .expect("the script answers");
            }
            sent_all.store(true, Ordering::Release);
        })
    };
    let finisher = {
        let session = Arc::clone(&session);
        let barrier = Arc::clone(&barrier);
        let sent_all = Arc::clone(&sent_all);
        std::thread::spawn(move || {
            barrier.wait();
            loop {
                // Reading the flag first is what makes it final. A queue seen
                // empty before it is read can be a turn not sent yet; read
                // after a drain, it settles whether that drain can be the last.
                let done = sent_all.load(Ordering::Acquire);
                if session.end(false, None).is_none() && done {
                    break;
                }
                std::hint::spin_loop();
            }
        })
    };
    sender.join().expect("the sender ran");
    finisher.join().expect("the finisher ran");
    assert!(
        !session.is_busy(),
        "it stops only once nothing is left to finish, not on a gap between sends"
    );

    let events = FakeSession::lock(&session.events).clone();
    let text = |event: &Event| match &event.payload {
        EventPayload::UserMessage { content, .. } => match &content[0] {
            ContentPart::Text { text } => Some(text.clone()),
            _ => None,
        },
        EventPayload::ModelResponse { blocks, .. } => {
            Some(crate::Message::assistant_blocks(blocks.clone()).text())
        }
        _ => None,
    };
    for n in 0..200 {
        let prompt = events
            .iter()
            .position(|event| text(event).as_deref() == Some(&format!("in-{n}")))
            .unwrap_or_else(|| panic!("in-{n} is in the log"));
        let reply = events
            .iter()
            .position(|event| text(event).as_deref() == Some(&format!("out-{n}")))
            .unwrap_or_else(|| panic!("out-{n} is in the log"));
        assert!(prompt < reply, "out-{n} follows in-{n}");
    }
}

#[tokio::test]
async fn interrupting_an_idle_session_is_not_an_error() {
    let session = FakeSession::new(test_fold);
    session.interrupt().await.unwrap();
    assert_eq!(session.interrupts(), 1);
    assert!(!session.is_busy());
}

#[test]
#[should_panic(expected = "finished a turn it was never sent")]
fn finishing_a_turn_nobody_sent_panics() {
    FakeSession::new(test_fold).finish_turn();
}

#[tokio::test]
async fn a_lag_over_committed_events_alone_is_not_reported_as_a_loss() {
    let session = FakeSession::new(test_fold);
    let mut stream = session.subscribe(None).await.unwrap();
    for turn in 0..100 {
        session.commit(CommittedPayload::TurnStarted {
            turn_id: TurnId::from(format!("turn-{turn}")),
        });
    }
    while let Some(item) = stream.next().await {
        match item {
            StreamItem::Lagged { dropped } => {
                panic!("the log gives every lost event back, so {dropped} were not lost");
            }
            StreamItem::Event { event, .. } => {
                if matches!(
                    &event.payload,
                    EventPayload::TurnStarted { turn_id } if turn_id.as_str() == "turn-99"
                ) {
                    break;
                }
            }
        }
    }
}

#[tokio::test]
async fn a_lag_says_how_much_live_output_is_gone() {
    let session = FakeSession::new(test_fold);
    let mut stream = session.subscribe(None).await.unwrap();
    for turn in 0..60 {
        session.transient(TransientPayload::ModelDelta {
            req_id: ReqId::from(format!("req-{turn}")),
            block: None,
            reasoning: None,
            text: Some(format!("live-{turn}")),
            tool_call_delta: None,
            opaque: None,
        });
    }
    for turn in 0..60 {
        session.commit(CommittedPayload::TurnStarted {
            turn_id: TurnId::from(format!("turn-{turn}")),
        });
    }
    // The output is counted as it falls out of the channel, not in one go: a
    // transient still buffered is one this reader can still read, so a notice
    // that named it would be reporting a loss that has not happened.
    let mut dropped = 0;
    let mut read = 0;
    // Every transient ends up on one side or the other: the channel dropped it,
    // or it is still in the channel for this reader to be handed.
    while dropped + read < 60 {
        match stream.next().await.expect("still subscribed") {
            StreamItem::Lagged { dropped: lost } => dropped += lost,
            StreamItem::Event { event, .. } => {
                if matches!(
                    &event.payload,
                    EventPayload::Transient(TransientPayload::ModelDelta { text: Some(text), .. })
                        if text.starts_with("live-")
                ) {
                    read += 1;
                }
            }
        }
    }
    assert!(
        dropped > 0,
        "the channel dropped output the log cannot give"
    );
    assert!(read > 0, "the output it did not drop is read, not reported");
}

#[tokio::test]
async fn a_lag_does_not_count_the_output_the_reader_can_still_read() {
    let session = FakeSession::new(test_fold);
    let mut stream = session.subscribe(None).await.unwrap();
    for turn in 0..100 {
        session.transient(TransientPayload::ModelDelta {
            req_id: ReqId::from(format!("req-{turn}")),
            block: None,
            reasoning: None,
            text: Some(format!("live-{turn}")),
            tool_call_delta: None,
            opaque: None,
        });
    }
    let StreamItem::Lagged { dropped } = stream.next().await.expect("still subscribed") else {
        panic!("the first read is the notice of what the channel dropped");
    };
    assert_eq!(dropped, 36, "the 64 the channel still holds are not lost");
    let mut read = Vec::new();
    while let Some(item) = stream.next().await {
        let StreamItem::Event { event, .. } = item else {
            panic!("nothing else was sent, so nothing else can be dropped");
        };
        let EventPayload::Transient(TransientPayload::ModelDelta {
            text: Some(text), ..
        }) = &event.payload
        else {
            panic!("a transient carries the payload it was sent with");
        };
        read.push(text.clone());
        if read.len() == 64 {
            break;
        }
    }
    assert_eq!(
        read.first().map(String::as_str),
        Some("live-36"),
        "what survived starts where the dropped ones end"
    );
    assert_eq!(read.last().map(String::as_str), Some("live-99"));
}

#[tokio::test]
async fn two_readers_that_lag_are_each_told_what_their_own_gap_dropped() {
    let session = FakeSession::new(test_fold);
    let mut first = session.subscribe(None).await.unwrap();
    let mut second = session.subscribe(None).await.unwrap();
    for turn in 0..100 {
        session.transient(TransientPayload::ModelDelta {
            req_id: ReqId::from(format!("req-{turn}")),
            block: None,
            reasoning: None,
            text: Some(format!("live-{turn}")),
            tool_call_delta: None,
            opaque: None,
        });
    }
    // Reading one reader's gap is not the other's: each is behind by the 36
    // the channel could not hold, and neither loses the count to the other.
    let StreamItem::Lagged { dropped: one } = first.next().await.expect("still subscribed") else {
        panic!("the first reader fell behind the channel");
    };
    let StreamItem::Lagged { dropped: two } = second.next().await.expect("still subscribed") else {
        panic!("the second reader fell behind the channel");
    };
    assert_eq!((one, two), (36, 36), "each reader lost the same 36");
    for (reader, name) in [(&mut first, "first"), (&mut second, "second")] {
        let Some(StreamItem::Event { event, .. }) = reader.next().await else {
            panic!("{name} is handed what survived the channel");
        };
        let EventPayload::Transient(TransientPayload::ModelDelta {
            text: Some(text), ..
        }) = &event.payload
        else {
            panic!("a transient carries the payload it was sent with");
        };
        assert_eq!(text.as_str(), "live-36", "{name} starts where the gap ends");
    }
}

#[tokio::test]
async fn a_gap_is_given_back_only_up_to_where_the_reader_was() {
    let session = FakeSession::new(test_fold);
    let mut stream = session.subscribe(None).await.unwrap();
    for turn in 0..100 {
        session.transient(TransientPayload::ModelDelta {
            req_id: ReqId::from(format!("req-{turn}")),
            block: None,
            reasoning: None,
            text: Some(format!("delta-{turn}")),
            tool_call_delta: None,
            opaque: None,
        });
    }
    // Committed after the output that the channel still holds: a reader whose
    // gap is filled must not be handed this before the suriving output it was
    // sent after.
    session.commit(CommittedPayload::Warning {
        code: "done".to_owned(),
        message: "done".to_owned(),
        hint: Some("nothing to do".to_owned()),
    });
    let mut deltas = Vec::new();
    while let Some(item) = stream.next().await {
        match item {
            StreamItem::Event { event, .. } => match &event.payload {
                EventPayload::Transient(TransientPayload::ModelDelta {
                    text: Some(text), ..
                }) => deltas.push(text.clone()),
                EventPayload::Warning { .. } => break,
                _ => {}
            },
            StreamItem::Lagged { .. } => {}
        }
    }
    assert!(
        !deltas.is_empty(),
        "the output the channel still held is read before what was committed after it"
    );
    assert_eq!(
        deltas.last().map(String::as_str),
        Some("delta-99"),
        "the output that survived the channel ends where it was sent"
    );
}

#[tokio::test]
async fn asking_for_the_model_in_use_commits_nothing() {
    let session = FakeSession::new(test_fold);
    session.set_model("fake/fast").await.unwrap();
    let before = FakeSession::lock(&session.events).len();
    let info = session.set_model("fake/fast").await.unwrap();
    assert_eq!(info.model, "fast");
    assert_eq!(
        FakeSession::lock(&session.events).len(),
        before,
        "a switch to the model in use is not a change to record"
    );
}

#[tokio::test]
async fn a_listing_reports_the_model_and_the_state_the_session_is_in() {
    let manager = FakeManager::new(test_fold).scripting([[FakeTurn::new("hi", "hello")]]);
    manager
        .create(CreateOpts::none().with_cwd("/one"))
        .await
        .unwrap();
    let session = manager.opened().remove(0);
    session.set_model("fake/fast").await.unwrap();
    session.send(crate::Input::new("hi")).await.unwrap();
    let listed = manager.list(ListFilter::default()).await.unwrap().entries;
    assert_eq!(listed[0].model, "fast");
    assert_eq!(listed[0].status, SessionStatus::Active);
    session.finish_turn();
    let listed = manager.list(ListFilter::default()).await.unwrap().entries;
    assert_eq!(listed[0].status, SessionStatus::Idle);
}

#[tokio::test]
async fn a_subscriber_that_joined_before_the_log_opened_is_still_told_what_session_it_is() {
    let session = FakeSession::with_script(test_fold, [FakeTurn::new("hi", "hello")]);
    // Nothing has happened to it, so the log the session event opens with does
    // not exist yet and no replay can carry it.
    let mut stream = session.subscribe(Some(0)).await.unwrap();
    session.send(crate::Input::new("hi")).await.unwrap();
    let StreamItem::Event { event, .. } = stream.next().await.expect("still subscribed") else {
        panic!("nothing was dropped, so the first item is the event");
    };
    assert!(
        matches!(&event.payload, EventPayload::SessionCreated { .. }),
        "the stream says what session it is before it says what the turn did"
    );
}

#[test]
fn a_send_holds_the_close_until_the_turn_it_admits_is_published() {
    use std::sync::atomic::AtomicBool;

    let session = Arc::new(FakeSession::with_script(
        test_fold,
        [FakeTurn::new("hi", "hello")],
    ));
    // Holding the queue parks the send where a close can be lost: it has read
    // the reason and has not published the turn yet.
    let open = FakeSession::lock(&session.open);
    let sending = {
        let session = Arc::clone(&session);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime");
            runtime
                .block_on(session.send(crate::Input::new("hi")))
                .map(|_| ())
        })
    };
    // The input in the log is the send past its admission, parked on the queue
    // with the reason it read still in hand.
    while session.sent().is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let published = Arc::new(AtomicBool::new(false));
    let closing = {
        let session = Arc::clone(&session);
        let published = Arc::clone(&published);
        std::thread::spawn(move || {
            *FakeSession::lock(&session.closed) = Some(EndReason::Completed);
            published.store(true, Ordering::Release);
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(
        !published.load(Ordering::Acquire),
        "a close that overtook the send would settle a queue the turn was not in"
    );
    drop(open);
    sending
        .join()
        .expect("the sender ran")
        .expect("the script answers");
    closing.join().expect("the closer ran");
    assert!(
        published.load(Ordering::Acquire),
        "the close goes ahead once the send has published its turn"
    );
}

#[tokio::test]
async fn leaving_a_session_that_cannot_go_on_alone_closes_it() {
    let manager = FakeManager::new(test_fold);
    let opened = manager.create(CreateOpts::none()).await.unwrap();
    let left = manager.leave(opened.session, EndReason::Interrupted);
    left.await.unwrap();
    let session = manager.opened().remove(0);
    assert_eq!(session.closed(), Some(EndReason::Interrupted));

    let manager = FakeManager::new(test_fold).refusing_close("the log is full");
    let opened = manager.create(CreateOpts::none()).await.unwrap();
    let left = manager.leave(opened.session, EndReason::Completed).await;
    assert_eq!(left.unwrap_err().to_string(), "the log is full");
}

#[tokio::test]
async fn a_closed_session_takes_no_more_turns_and_is_not_resumed() {
    let manager = FakeManager::new(test_fold).scripting([[FakeTurn::new("hi", "hello")]]);
    let opened = manager
        .create(CreateOpts::none().with_cwd("/one"))
        .await
        .unwrap();
    let session = manager.opened().remove(0);
    session.send(crate::Input::new("hi")).await.unwrap();
    manager
        .close(Arc::clone(&opened.session), EndReason::Completed)
        .await
        .unwrap();
    let settled = session
        .wait_idle()
        .await
        .expect("closing settles the turn the session had in flight");
    assert_eq!(settled.reason, TurnReason::Interrupted);
    assert!(session.send(crate::Input::new("again")).await.is_err());
    assert!(session.set_model("fake/fast").await.is_err());
    assert!(
        manager
            .resume(ResumeOpts::new(ResumeTarget::Latest, "/one"))
            .await
            .is_err(),
        "a closed session is not one to hand back"
    );
}

#[tokio::test]
async fn a_manager_opens_the_sessions_it_was_scripted_with() {
    let manager = FakeManager::new(test_fold).scripting([[FakeTurn::new("hi", "hello")]]);
    let opened = manager.create(CreateOpts::none()).await.unwrap();
    let answer = opened.session.ask("hi").await.unwrap();
    assert_eq!(answer, "hello");
}

#[tokio::test]
async fn a_manager_lists_and_resumes_the_sessions_of_one_directory() {
    let manager = FakeManager::new(test_fold);
    let first = manager
        .create(CreateOpts::none().with_cwd("/one"))
        .await
        .unwrap();
    let second = manager
        .create(CreateOpts::none().with_cwd("/two"))
        .await
        .unwrap();
    let listed = manager
        .list(ListFilter::in_dir("/one").with_limit(1))
        .await
        .unwrap()
        .entries;
    assert_eq!(listed.len(), 1, "the limit is per directory");
    assert_eq!(listed[0].id, first.session.id());
    assert_eq!(listed[0].cwd, "/one");
    let resumed = manager
        .resume(ResumeOpts::new(ResumeTarget::Latest, "/one"))
        .await
        .unwrap();
    assert_eq!(resumed.session.id(), first.session.id());
    let resumed = manager
        .resume(ResumeOpts::new(ResumeTarget::Latest, "/two"))
        .await
        .unwrap();
    assert_eq!(resumed.session.id(), second.session.id());
}

#[tokio::test]
async fn a_prefix_that_names_two_sessions_resumes_neither() {
    let manager = FakeManager::new(test_fold);
    let first = manager.create(CreateOpts::none()).await.unwrap();
    manager.create(CreateOpts::none()).await.unwrap();
    let resumed = manager
        .resume(ResumeOpts::new(ResumeTarget::Id("01J".to_owned()), "/fake"))
        .await;
    assert!(resumed.is_err(), "an ambiguous prefix is refused");
    let resumed = manager
        .resume(ResumeOpts::new(
            ResumeTarget::Id(first.session.id().as_str().to_owned()),
            "/fake",
        ))
        .await
        .unwrap();
    assert_eq!(resumed.session.id(), first.session.id());
}

#[tokio::test]
async fn a_session_that_was_already_opened_takes_a_script_later() {
    let session = FakeSession::new(test_fold);
    session.extend([FakeTurn::new("hi", "hello")]);
    assert_eq!(session.ask("hi").await.unwrap(), "hello");
}

#[tokio::test]
async fn a_fake_session_refuses_questions_until_it_is_given_outcomes() {
    let session = FakeSession::new(test_fold);
    let question = QuestionId::from("q_1");
    let error = session
        .resolve_question(&question, QuestionReply::Declined)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("cannot resolve question q_1"));
    assert_eq!(
        session.resolved_questions(),
        [(question, QuestionReply::Declined)]
    );
}

#[tokio::test]
async fn a_question_capable_fake_session_hands_out_scripted_outcomes_in_order() {
    let first = QuestionId::from("q_1");
    let second = QuestionId::from("q_2");
    let third = QuestionId::from("q_3");
    let session = FakeSession::new(test_fold).answering_questions([
        Ok(()),
        Ok(()),
        Err(Error::Other("the surface closed".to_owned())),
    ]);
    session
        .resolve_question(&first, QuestionReply::Answered("a red one".to_owned()))
        .await
        .unwrap();
    session
        .resolve_question(&second, QuestionReply::Declined)
        .await
        .unwrap();
    let error = session
        .resolve_question(&third, QuestionReply::Declined)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("the surface closed"));
    let exhausted = session
        .resolve_question(&QuestionId::from("q_4"), QuestionReply::Declined)
        .await
        .unwrap_err();
    assert!(exhausted.to_string().contains("no question outcome left"));
    assert_eq!(
        session.resolved_questions(),
        [
            (first, QuestionReply::Answered("a red one".to_owned())),
            (second, QuestionReply::Declined),
            (third, QuestionReply::Declined),
            (QuestionId::from("q_4"), QuestionReply::Declined),
        ]
    );
}

fn asked(id: &str, items: Vec<crate::PermissionItem>) -> CommittedPayload {
    CommittedPayload::PermissionRequested {
        permission_id: id.into(),
        call_id: None,
        line: "git push origin main".to_owned(),
        items,
        unreadable: None,
        rerun: false,
        agent: None,
        shell: None,
    }
}

fn push(cause: crate::PermissionCause) -> crate::PermissionItem {
    crate::PermissionItem::command(
        ["git", "push", "origin", "main"]
            .map(|word| Some(word.to_owned()))
            .to_vec(),
        crate::PermissionVerdict::Ask,
        cause,
    )
    .suggesting("git push")
}

fn by_mode() -> crate::PermissionCause {
    crate::PermissionCause::mode(PermissionMode::Manual, None)
}

fn payloads(session: &FakeSession) -> Vec<EventPayload> {
    FakeSession::lock(&session.events)
        .iter()
        .map(|event| event.payload.clone())
        .collect()
}

#[tokio::test]
async fn a_fake_session_starts_with_no_permissions_and_a_mode_it_can_change() {
    let session = FakeSession::new(test_fold);
    assert_eq!(
        session.permissions().await.unwrap(),
        PermissionReport::default()
    );

    session
        .set_permission_mode(PermissionMode::Manual)
        .await
        .unwrap();

    let report = session.permissions().await.unwrap();
    assert_eq!(report.mode, PermissionMode::Manual);
    assert_eq!(report.mode_source, PermissionModeSource::Session);
    assert!(payloads(&session).iter().any(|payload| matches!(
        payload,
        EventPayload::PermissionModeChanged {
            mode: PermissionMode::Manual
        }
    )));
}

#[tokio::test]
async fn choosing_the_mode_already_chosen_records_nothing() {
    let session = FakeSession::new(test_fold);
    for _ in 0..2 {
        session
            .set_permission_mode(PermissionMode::Manual)
            .await
            .unwrap();
    }
    let changes = payloads(&session)
        .iter()
        .filter(|payload| matches!(payload, EventPayload::PermissionModeChanged { .. }))
        .count();
    assert_eq!(changes, 1);
}

/// A report names the project's mode only while the owner is on another.
#[tokio::test]
async fn a_fake_session_names_the_projects_mode_only_while_it_differs() {
    let report = PermissionReport {
        project_mode: Some(ProjectMode::new(PermissionMode::Manual, ".servo.json")),
        ..PermissionReport::default()
    };
    let session = FakeSession::new(test_fold).with_permissions(report);
    assert_eq!(
        session.permissions().await.unwrap().project_mode,
        Some(ProjectMode::new(PermissionMode::Manual, ".servo.json"))
    );

    session
        .set_permission_mode(PermissionMode::Manual)
        .await
        .unwrap();
    assert_eq!(session.permissions().await.unwrap().project_mode, None);
    session
        .set_permission_mode(PermissionMode::All)
        .await
        .unwrap();
    assert!(session.permissions().await.unwrap().project_mode.is_some());
}

#[tokio::test]
async fn an_answer_for_the_session_is_recorded_and_remembered_until_it_is_forgotten() {
    let session = FakeSession::new(test_fold);
    session.commit(asked("perm_1", vec![push(by_mode())]));
    let answer = PermissionAnswer::Session(vec![PermissionPattern::command("git push")]);
    session
        .resolve_permission(&"perm_1".into(), answer.clone())
        .await
        .unwrap();

    assert_eq!(session.resolved_permissions(), [("perm_1".into(), answer)]);
    assert_eq!(
        session.permissions().await.unwrap().answers,
        [PermissionPattern::command("git push")]
    );
    let recorded = payloads(&session);
    assert!(
        matches!(
            &recorded[recorded.len() - 2..],
            [
                EventPayload::PermissionResolved {
                    answer: PermissionDecision::Session,
                    ..
                },
                EventPayload::PermissionRemembered { pattern, .. },
            ] if pattern == "git push"
        ),
        "{recorded:?}"
    );

    assert_eq!(session.forget_permission(Some("npm")).await.unwrap(), 0);
    assert_eq!(
        session.forget_permission(Some("git  push")).await.unwrap(),
        1
    );
    assert!(session.permissions().await.unwrap().answers.is_empty());
    assert!(matches!(
        payloads(&session).last(),
        Some(EventPayload::PermissionForgotten { pattern: Some(pattern), .. })
            if pattern == "git push"
    ));
}

#[tokio::test]
async fn forgetting_everything_says_how_much_there_was() {
    let report = PermissionReport {
        answers: vec![
            PermissionPattern::command("git push"),
            PermissionPattern::command("npm"),
        ],
        ..PermissionReport::default()
    };
    let session = FakeSession::new(test_fold).with_permissions(report);
    assert_eq!(session.forget_permission(None).await.unwrap(), 2);
    assert_eq!(session.forget_permission(None).await.unwrap(), 0);
    let forgotten = payloads(&session)
        .iter()
        .filter(|payload| matches!(payload, EventPayload::PermissionForgotten { .. }))
        .count();
    assert_eq!(forgotten, 1, "forgetting nothing records nothing");
}

#[tokio::test]
async fn an_answer_for_always_becomes_an_allow_entry() {
    let session = FakeSession::new(test_fold);
    session.commit(asked("perm_1", vec![push(by_mode())]));
    session
        .resolve_permission(
            &"perm_1".into(),
            PermissionAnswer::Always(vec![PermissionPattern::command("git push")]),
        )
        .await
        .unwrap();
    assert_eq!(
        session.permissions().await.unwrap().entries,
        [PermissionEntry::new(
            PermissionPattern::command("git push"),
            PermissionVerdict::Allow,
            None
        )]
    );
}

#[tokio::test]
async fn an_answer_for_always_is_written_once_the_question_is_its_own() {
    let globs = || vec![PermissionPattern::command("git push")];
    for (fails, given) in [
        (false, PermissionAnswer::Always(globs())),
        (true, PermissionAnswer::Session(globs())),
    ] {
        let session = Arc::new(FakeSession::new(test_fold));
        session.commit(asked("perm_1", vec![push(by_mode())]));
        let waiting = Arc::clone(&session);
        let write = async move {
            assert!(waiting.resolved_permissions().is_empty());
            if fails {
                return Err(Error::Other("the disk is full".into()));
            }
            Ok(())
        };
        session
            .resolve_permission_always(&"perm_1".into(), globs(), write.boxed())
            .await
            .unwrap();
        assert_eq!(session.resolved_permissions(), [("perm_1".into(), given)]);

        let nothing = async { panic!("there is no question to write for") };
        session
            .resolve_permission_always(&"perm_1".into(), globs(), nothing.boxed())
            .await
            .unwrap_err();
    }
}

/// The same refusals a real session gives, so a surface that answers wrongly
/// fails against the fake as well.
#[tokio::test]
async fn an_answer_that_does_not_fit_the_question_is_refused_and_leaves_it_waiting() {
    let session = FakeSession::new(test_fold);
    let remember = || vec![PermissionPattern::command("git push")];
    let entry = crate::PermissionCause::entry("git push", None);
    session.commit(asked("perm_1", vec![push(entry)]));
    for answer in [
        PermissionAnswer::Always(remember()),
        PermissionAnswer::Session(Vec::new()),
        PermissionAnswer::Session(vec![PermissionPattern::command("")]),
    ] {
        session
            .resolve_permission(&"perm_1".into(), answer)
            .await
            .unwrap_err();
    }
    let mut unnamed = push(by_mode());
    unnamed.suggested = None;
    session.commit(asked("perm_2", vec![unnamed]));
    session
        .resolve_permission(&"perm_2".into(), PermissionAnswer::Session(remember()))
        .await
        .unwrap_err();
    assert!(session.resolved_permissions().is_empty());

    session
        .resolve_permission(&"perm_1".into(), PermissionAnswer::Once)
        .await
        .unwrap();
    let error = session
        .resolve_permission(&"perm_1".into(), PermissionAnswer::Once)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("no permission perm_1 is pending")
    );
}

#[tokio::test]
async fn a_question_resolved_elsewhere_is_no_longer_the_surfaces_to_answer() {
    let session = FakeSession::new(test_fold);
    session.commit(asked("perm_1", vec![push(by_mode())]));
    session.commit(CommittedPayload::PermissionResolved {
        keyed: Vec::new(),
        permission_id: "perm_1".into(),
        answer: PermissionDecision::Deny,
        by: crate::ApprovalBy::Hook,
        reason: None,
    });
    session
        .resolve_permission(&"perm_1".into(), PermissionAnswer::Once)
        .await
        .unwrap_err();
}

#[tokio::test]
async fn a_fake_session_can_refuse_every_change_to_its_permissions() {
    let session = FakeSession::new(test_fold);
    session.refusing_permissions("the session log could not be written");
    session.commit(asked("perm_1", vec![push(by_mode())]));
    for error in [
        session
            .set_permission_mode(PermissionMode::Manual)
            .await
            .unwrap_err(),
        session.forget_permission(None).await.unwrap_err(),
        session
            .resolve_permission(&"perm_1".into(), PermissionAnswer::Once)
            .await
            .unwrap_err(),
    ] {
        assert!(
            error.to_string().contains("could not be written"),
            "{error}"
        );
    }
    assert_eq!(
        session.permissions().await.unwrap().mode,
        PermissionMode::All
    );
}
