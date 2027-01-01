use super::*;

#[test]
fn a_line_sent_while_a_turn_runs_steers_unless_told_otherwise() {
    assert_eq!(SubmitWhileRunning::default(), SubmitWhileRunning::Steer);
}

#[test]
fn the_alternate_submit_does_the_other_thing_and_twice_is_the_same() {
    assert_eq!(
        SubmitWhileRunning::Steer.inverse(),
        SubmitWhileRunning::Queue
    );
    assert_eq!(
        SubmitWhileRunning::Queue.inverse(),
        SubmitWhileRunning::Steer
    );
    for mode in SubmitWhileRunning::ALL {
        assert_eq!(mode.inverse().inverse(), mode);
    }
}

/// A doc is built from its name and summary, and each `with_*` sets its own field
/// and leaves the rest.
#[test]
fn a_command_doc_is_built_up_from_a_name_and_a_summary() {
    let bare = CommandDoc::new("review", "Reviews");
    assert_eq!(bare.spelled(), "/review");
    assert_eq!(
        (bare.kind.as_deref(), bare.aliases.is_empty()),
        (None, true)
    );
    let sub = CommandDoc::new("list", "Lists the reviews");
    let doc = CommandDoc::new("review", "Reviews")
        .with_usage("[pr]")
        .with_kind(Some("Skill".to_owned()))
        .with_details("In full.")
        .with_aliases(vec!["rv".to_owned()])
        .with_subcommands(vec![sub.clone()]);
    assert_eq!(doc.spelled(), "/review [pr]");
    assert_eq!(doc.kind.as_deref(), Some("Skill"));
    assert_eq!(
        (doc.details.as_str(), doc.aliases.as_slice()),
        ("In full.", ["rv".to_owned()].as_slice())
    );
    assert_eq!(doc.summary, "Reviews");
    assert_eq!(doc.subcommands, [sub]);
    assert!(bare.subcommands.is_empty());
}

/// A row has nothing to open until it is given something.
#[test]
fn a_page_row_opens_only_when_it_has_a_detail() {
    let bare = PageRow::new(["a"]);
    assert_eq!(bare.detail, None);
    let rich = PageRow::new(["a"]).with_detail("the whole record");
    assert_eq!(
        rich.detail.as_ref().map(|detail| detail.text()),
        Some(Cow::Borrowed("the whole record"))
    );
    assert_eq!(rich.cells, bare.cells, "a detail leaves the cells alone");
}

/// A lazy detail runs when it is read, and cloning a row shares its provider
/// rather than building the detail again.
#[test]
fn a_lazy_detail_is_built_only_when_read() {
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = Arc::clone(&reads);
    let row = PageRow::new(["a"]).with_detail_lazy(move || {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        "built on open".to_owned()
    });
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
    let cloned = row.clone();
    assert_eq!(cloned, row, "a clone shares the same provider");
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
    let detail = row.detail.as_ref().expect("a detail");
    assert_eq!(detail.text(), "built on open");
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn a_switch_request_and_its_answer_cross_a_wire() {
    for (to, written) in [
        (
            SwitchTo::Stored(StoredSession::new("01J")),
            serde_json::json!({"type": "stored", "id": "01J"}),
        ),
        (
            SwitchTo::New(NewSession::default()),
            serde_json::json!({"type": "new", "worktree": "auto"}),
        ),
        (
            SwitchTo::New(
                NewSession::default()
                    .with_cwd("/work")
                    .with_worktree(Some("feature".to_owned())),
            ),
            serde_json::json!({"type": "new", "cwd": "/work", "worktree": {"new": "feature"}}),
        ),
        (
            SwitchTo::New(NewSession::default().without_worktree()),
            serde_json::json!({"type": "new", "worktree": "off"}),
        ),
    ] {
        assert_eq!(serde_json::to_value(&to).unwrap(), written);
        assert_eq!(serde_json::from_value::<SwitchTo>(written).unwrap(), to);
    }

    let switched = Switched::new("01J".into()).with_cwd(Some("/work".into()));
    let written = serde_json::to_value(&switched).unwrap();
    assert_eq!(written, serde_json::json!({"id": "01J", "cwd": "/work"}));
    assert_eq!(
        serde_json::from_value::<Switched>(written).unwrap(),
        switched
    );
}

/// A row shows its value until it is given something else to show.
#[test]
fn a_completion_shows_its_value_unless_it_is_given_a_label() {
    let plain = Completion::new("jobs logs", "Read a log");
    assert_eq!(
        (&*plain.value, plain.label.as_deref(), &*plain.detail),
        ("jobs logs", None, "Read a log")
    );
    assert_eq!(plain.with_label("Logs").label.as_deref(), Some("Logs"));
}

#[test]
fn an_activity_names_what_the_line_is_about() {
    let activity = CommandActivity::new("Opening jobs")
        .with_argument("Opening {}")
        .with_form("kill", "Stopping {}");
    for (args, said) in [
        ("", "Opening jobs"),
        ("  --all ", "Opening jobs"),
        ("kill", "Stopping"),
        ("kill dev server --now", "Stopping dev server"),
        ("rate limiter\nand more", "Opening rate limiter"),
    ] {
        assert_eq!(activity.of(args), said, "{args}");
    }
    assert_eq!(CommandActivity::new("Copying").of("2"), "Copying");
}

#[test]
fn an_activity_is_words_for_a_person() {
    assert!(CommandActivity::new("Opening jobs").is_proper());
    for text in [
        "",
        "opening jobs",
        "Opening jobs.",
        "Running /jobs",
        "Opening\njobs",
    ] {
        assert!(!CommandActivity::new(text).is_proper(), "{text}");
        assert!(
            !CommandActivity::new("Opening")
                .with_form("ls", text)
                .is_proper()
        );
        assert!(
            !CommandActivity::new("Opening")
                .with_argument(text)
                .is_proper()
        );
    }
}
