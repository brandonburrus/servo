use super::*;
use servo_agent_plugin_sdk::SessionId;

pub(super) fn meta(id: &str, title: Option<&str>, updated_at: &str) -> SessionMeta {
    SessionMeta::new(
        SessionId::from(id.to_owned()),
        "/work".to_owned(),
        title.map(str::to_owned),
        "2026-01-01T00:00:00.000Z".to_owned(),
        updated_at.to_owned(),
        "m".to_owned(),
        "p".to_owned(),
        "chat_completions".to_owned(),
        None,
        0,
        None,
        SessionStatus::Idle,
        "0.1.0".to_owned(),
    )
}

/// A session a resume cannot read is named on stderr before the older one is
/// opened, so the person is not left believing the newest conversation simply
/// continued.
#[test]
fn a_skipped_session_is_named_with_its_reason() {
    let skipped = Skipped {
        id: SessionId::from("20260101-120000-dead".to_owned()),
        error: StoreError::Corrupt {
            path: PathBuf::from("/state/sessions/20260101-120000-dead/events.jsonl"),
            reason: "expected value at line 1".to_owned(),
        },
    };

    let line = skipped_message(&skipped);
    assert!(line.starts_with("skipped "), "{line}");
    assert!(
        !line.contains("warning:"),
        "the frontend adds the label: {line}"
    );
    assert!(line.contains(skipped.id.as_str()), "{line}");
    assert!(line.contains("expected value at line 1"), "{line}");
}

fn newer(id: &str, written_by: Option<&str>) -> Skipped {
    Skipped {
        id: SessionId::from(id.to_owned()),
        error: StoreError::NewerLog {
            schema_version: 99,
            written_by: written_by.map(str::to_owned),
        },
    }
}

/// Going back to an older build passes over every session of the newer one, all for the
/// same reason, so that is said once. A broken session has a reason of its own.
#[test]
fn sessions_of_a_newer_servo_are_one_warning_and_a_broken_one_keeps_its_own() {
    let broken = Skipped {
        id: SessionId::from("01DEAD".to_owned()),
        error: StoreError::NotInitialized(SessionId::from("01DEAD".to_owned())),
    };
    let said = skipped_warnings(&[
        newer("01A", Some("0.9.1")),
        broken,
        newer("01B", Some("0.10.0")),
        newer("01C", None),
    ]);

    let said: Vec<_> = said.iter().map(|warning| &*warning.message).collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(
        said[0],
        "skipped 3 sessions written by a newer Servo (up to 0.10.0); \
         servo session ls --unreadable lists them"
    );
    assert!(said[1].starts_with("skipped 01DEAD: "), "{said:?}");
}

#[test]
fn the_one_warning_names_a_version_only_when_a_log_does() {
    let same = skipped_warnings(&[newer("01A", Some("0.9.1")), newer("01B", Some("0.9.1"))]);
    assert!(same[0].message.contains("a newer Servo (0.9.1); "));
    let none = skipped_warnings(&[newer("01A", None), newer("01B", Some("odd"))]);
    assert!(none[0].message.contains("a newer Servo; "));
    assert!(skipped_warnings(&[]).is_empty());
}

#[test]
fn one_session_of_a_newer_servo_is_named() {
    let said = skipped_warnings(&[newer("01A", Some("0.9.1"))]);
    assert_eq!(said.len(), 1);
    assert!(said[0].message.starts_with("skipped 01A: "));
}

/// A directory holding only children is not an empty one, and the person is
/// told where they went; an empty one keeps the advice to start a session.
/// A child resumes by id only while the session that started it is stored, so
/// the hint does not promise the id works once that session is deleted.
#[test]
fn a_resume_with_only_children_is_pointed_at_their_ids() {
    let only_children = StoreError::NothingToResume {
        cwd: "/work".to_owned(),
        only_children: true,
    };
    let hint = hint(&only_children);
    assert_eq!(
        hint,
        "a child session is never the latest; resume one by its id, which \
             servo session ls lists, while the session that started it is still stored"
    );

    let empty = StoreError::NothingToResume {
        cwd: "/work".to_owned(),
        only_children: false,
    };
    assert_eq!(
        super::hint(&empty),
        "start one without --resume; servo session ls --all shows every session, and \
         --archived those that are archived"
    );
}

/// A word that many titles hold would push the hint off the screen.
#[test]
fn a_refusal_lists_ten_candidates_and_counts_the_rest() {
    let titled: Vec<SessionMeta> = (0..12)
        .map(|n| {
            let id = format!("01A{n:02}");
            meta(&id, Some("fix it"), "2026-01-01T00:00:00.000Z")
        })
        .collect();

    let all = several("fix", &titled.iter().collect::<Vec<_>>()).to_string();
    assert!(all.starts_with("\"fix\" matches the titles of 12 sessions\n"));
    assert!(all.contains("01A09") && !all.contains("01A10"), "{all}");
    assert!(all.ends_with("\n  and 2 more"), "{all}");

    let ten = several("fix", &titled.iter().take(10).collect::<Vec<_>>()).to_string();
    assert!(ten.ends_with("01A09"), "{ten}");
}

#[test]
fn a_relative_home_resolves_against_the_current_directory() {
    let cwd = std::env::current_dir().expect("cwd");
    assert_eq!(
        absolute_home(Path::new("state")).expect("resolve"),
        cwd.join("state")
    );
    assert_eq!(
        absolute_home(Path::new("./state")).expect("resolve"),
        cwd.join("state")
    );
    assert_eq!(absolute_home(Path::new(".")).expect("resolve"), cwd);

    // Nothing here expands `~`, so it stays a literal directory name
    // instead of quietly becoming the home the person meant.
    assert_eq!(
        absolute_home(Path::new("~/state")).expect("resolve"),
        cwd.join("~/state")
    );

    let elsewhere = cwd.join("elsewhere");
    assert_eq!(absolute_home(&elsewhere).expect("resolve"), elsewhere);
}

/// The branch is a column of its own between what the session is doing and
/// what it was about, and a directory on no branch reads `-`.
#[test]
fn a_listing_names_the_branch_each_session_is_on() {
    let on_branch = meta("b", Some("fix it"), "2026-01-02T03:04:05.000Z");
    let off_branch = meta("a", None, "2026-01-01T00:00:00.000Z");
    let listed = [
        Row {
            meta: &on_branch,
            branch: Some("servo/fix".to_owned()),
            running: None,
            archived: false,
            status: "idle",
        },
        Row {
            meta: &off_branch,
            branch: None,
            running: None,
            archived: false,
            status: "idle",
        },
    ];
    assert_eq!(
        table(&listed, false),
        "LAST-ACTIVITY     STATUS  BRANCH     TITLE   ID\n\
             2026-01-02 03:04  idle    servo/fix  fix it  b\n\
             2026-01-01 00:00  idle    -                  a\n"
    );
    let all = table(&listed, true);
    assert!(
        all.starts_with("LAST-ACTIVITY     STATUS  DIR    BRANCH     TITLE"),
        "{all}"
    );
}

/// A script reads the same keys as before, and `branch` only when the
/// directory is on one.
#[test]
fn a_json_row_adds_the_branch_only_when_there_is_one() {
    let session = meta("a", Some("fix it"), "2026-01-01T00:00:00.000Z");
    let bare = serde_json::to_string(&session).expect("json");
    let without = serde_json::to_string(&Row {
        meta: &session,
        branch: None,
        running: None,
        archived: false,
        status: "idle",
    })
    .expect("json");
    assert_eq!(without, bare, "no branch, no key");
    let with = serde_json::to_string(&Row {
        meta: &session,
        branch: Some("servo/fix".to_owned()),
        running: None,
        archived: false,
        status: "idle",
    })
    .expect("json");
    assert_eq!(
        with,
        format!("{},\"branch\":\"servo/fix\"}}", &bare[..bare.len() - 1]),
        "the stored keys first, in their order, then the branch"
    );
}

/// The branch is read from the directory now, not from the log, so a
/// session whose checkout switched branches shows where it is.
#[test]
fn the_branch_is_read_live_from_the_sessions_directory() {
    let temp = tempfile::tempdir().expect("temp");
    let repo = temp.path().join("proj");
    crate::worktree::testing::repository(&repo, false);
    crate::worktree::testing::git_in(&repo, &["switch", "--quiet", "-c", "feature"]);
    let mut in_repo = meta("a", None, "2026-01-01T00:00:00.000Z");
    in_repo.cwd = repo.to_string_lossy().into_owned();
    let mut gone = meta("b", None, "2026-01-01T00:00:00.000Z");
    gone.cwd = temp.path().join("gone").to_string_lossy().into_owned();

    let metas = [in_repo, gone];
    let running = Running::default();
    let listed = rows(&metas, &running);
    assert_eq!(listed[0].branch.as_deref(), Some("feature"));
    assert_eq!(listed[1].branch, None);
}

#[test]
fn a_fork_is_listed_as_forked() {
    let source = meta(
        "01ARZ3NDEKTSV4RRFFQ69G5FAV",
        Some("write the store"),
        "2026-01-02T03:04:05.000Z",
    );
    let mut fork = meta(
        "01ARZ3NDEKTSV4RRFFQ69G5FAW",
        Some("write the store"),
        "2026-01-01T00:00:00.000Z",
    );
    fork.forked_from = Some(servo_agent_plugin_sdk::ForkedFrom::new(
        source.id.clone(),
        2,
        40,
    ));
    let mut untitled = fork.clone();
    untitled.id = SessionId::from("c");
    untitled.title = None;
    let metas = [source, fork, untitled];
    assert_eq!(
        table(&rows(&metas, &Running::default()), false),
        "LAST-ACTIVITY     STATUS  BRANCH  TITLE                     ID\n\
             2026-01-02 03:04  idle    -       write the store           01ARZ3NDEKTSV4RRFFQ69G5FAV\n\
             2026-01-01 00:00  idle    -       write the store (forked)  01ARZ3NDEKTSV4RRFFQ69G5FAW\n\
             2026-01-01 00:00  idle    -       (forked)                  c\n"
    );
}

#[test]
fn the_folder_is_shown_once_a_session_is_in_another_worktree() {
    let temp = tempfile::tempdir().expect("temp");
    let (repo, tree) = (temp.path().join("proj"), temp.path().join("fix"));
    crate::worktree::testing::repository(&repo, false);
    std::fs::create_dir(repo.join("src")).expect("a folder");
    let (repo, tree) = (repo.to_str().expect("text"), tree.to_str().expect("text"));
    crate::worktree::testing::git_in(Path::new(repo), &["worktree", "add", "--quiet", tree]);
    let session = |cwd: &str| {
        let mut meta = meta("a", None, "2026-01-01T00:00:00.000Z");
        meta.cwd = cwd.to_owned();
        meta
    };
    let here = [session(repo), session(&format!("{repo}/src"))];
    assert!(!elsewhere(repo, &here));
    assert!(!elsewhere(repo, &[]));
    assert!(elsewhere(repo, &[session(repo), session(tree)]));
    assert!(elsewhere(tree, &here));
    // Outside a repository every session listed is of that very folder.
    let outside = temp.path().to_str().expect("text");
    assert!(!elsewhere(outside, &[session(outside)]));
}

#[test]
fn an_agent_is_listed_as_an_agent() {
    let parent = meta(
        "01ARZ3NDEKTSV4RRFFQ69G5FAV",
        Some("write the store"),
        "2026-01-02T03:04:05.000Z",
    );
    let mut agent = meta(
        "01ARZ3NDEKTSV4RRFFQ69G5FAW",
        Some("review the plan"),
        "2026-01-01T00:00:00.000Z",
    );
    agent.parent_id = Some(parent.id.clone());
    let mut untitled = agent.clone();
    untitled.id = SessionId::from("c");
    untitled.title = None;
    let metas = [parent, agent, untitled];
    assert_eq!(
        table(&rows(&metas, &Running::default()), false),
        "LAST-ACTIVITY     STATUS  BRANCH  TITLE                    ID\n\
             2026-01-02 03:04  idle    -       write the store          01ARZ3NDEKTSV4RRFFQ69G5FAV\n\
             2026-01-01 00:00  idle    -       review the plan (agent)  01ARZ3NDEKTSV4RRFFQ69G5FAW\n\
             2026-01-01 00:00  idle    -       (agent)                  c\n"
    );
}

#[test]
fn a_turn_that_did_not_complete_is_named_in_the_fork_line() {
    assert_eq!(ended(TurnReason::Completed), "");
    assert_eq!(ended(TurnReason::Interrupted), " (interrupted)");
    assert_eq!(ended(TurnReason::Error), " (ended in an error)");
    assert_eq!(ended(TurnReason::Stopped), " (stopped by a plugin)");
}

#[test]
fn every_fork_refusal_has_a_hint() {
    use servo_agent_core::ForkRefusal;
    for refusal in [
        ForkRefusal::NoFinishedTurn,
        ForkRefusal::NoSuchTurn { asked: 3, turns: 2 },
        ForkRefusal::Unfinished { turn: 2 },
        ForkRefusal::Child,
        ForkRefusal::Missing {
            path: PathBuf::from("/s/blobs/x"),
        },
        ForkRefusal::AbsoluteSpill {
            path: PathBuf::from("/s/outputs/call_1.txt"),
        },
    ] {
        let error = StoreError::Fork {
            source: SessionId::from("01S"),
            refusal,
        };
        let fail = fail(error);
        let problem = fail.to_string();
        assert!(problem.starts_with("cannot fork 01S: "), "{problem}");
        assert!(
            fail.message().len() > problem.len() + 3,
            "{}",
            fail.message()
        );
    }
}

#[test]
fn every_name_refusal_has_a_hint() {
    for refusal in [
        servo_agent_core::NameRefusal::Empty,
        servo_agent_core::NameRefusal::Control,
    ] {
        let fail = fail(StoreError::Name(refusal));
        assert_eq!(fail.to_string(), refusal.to_string());
        assert!(
            fail.message().len() > fail.to_string().len() + 3,
            "{}",
            fail.message()
        );
    }
}

#[test]
fn a_listing_names_its_columns_when_it_is_empty() {
    let text = table(&[], false);
    assert_eq!(text, "LAST-ACTIVITY  STATUS  BRANCH  TITLE  ID\n");
}

#[test]
fn a_listing_pads_to_the_widest_cell() {
    let text = table(
        &rows(
            &[
                meta("b", Some("do the thing"), "2026-01-02T03:04:05.000Z"),
                meta("a", None, "2026-01-01T00:00:00.000Z"),
            ],
            &Running::default(),
        ),
        false,
    );
    assert_eq!(
        text,
        "LAST-ACTIVITY     STATUS  BRANCH  TITLE         ID\n\
             2026-01-02 03:04  idle    -       do the thing  b\n\
             2026-01-01 00:00  idle    -                     a\n"
    );
}

#[test]
fn a_listing_with_directories_keeps_its_columns_aligned() {
    let mut first = meta(
        "01ARZ3NDEKTSV4RRFFQ69G5FAV",
        Some("write the store"),
        "2026-01-02T03:04:05.000Z",
    );
    first.cwd = "/work/servo".to_owned();
    let mut second = meta(
        "01ARZ3NDEKTSV4RRFFQ69G5FAW",
        None,
        "2026-01-01T00:00:00.000Z",
    );
    second.cwd = "/work/servo-with-a-longer-name".to_owned();
    insta::assert_snapshot!(table(&rows(&[first, second], &Running::default()), true));
}

/// A title comes from task text, which can come from stdin, and a directory
/// name can hold anything the filesystem allows: a control character in a cell
/// has to reach the terminal as text, or a later `session ls` replays whatever
/// the session was given.
#[test]
fn a_cell_carries_no_control_character_to_the_terminal() {
    let text = table(
        &rows(
            &[meta(
                "a",
                Some("\u{1b}[2J\n\t\u{9b}"),
                "2026-01-01T00:00:00.000Z",
            )],
            &Running::default(),
        ),
        false,
    );
    assert_eq!(
        text,
        "LAST-ACTIVITY     STATUS  BRANCH  TITLE                      ID\n\
             2026-01-01 00:00  idle    -       \\u{1b}[2J\\u{a}\\u{9}\\u{9b}  a\n"
    );
    assert!(
        !text.lines().any(|line| line.chars().any(char::is_control)),
        "a cell kept a control character: {text:?}"
    );
}

/// Escaping happens before the widths are taken, so a cell that grows when it
/// is escaped is padded by what it prints and the columns still line up with a
/// plain cell of the same rendered width.
#[test]
fn an_escaped_cell_is_padded_by_what_it_prints() {
    let mut escaped = meta("a", Some("first"), "2026-01-01T00:00:00.000Z");
    escaped.cwd = "\u{9b}".to_owned();
    let mut plain = meta("b", Some("second"), "2026-01-01T00:00:00.000Z");
    plain.cwd = "xxxxxx".to_owned();

    let text = table(&rows(&[escaped, plain], &Running::default()), true);
    assert_eq!(
        text,
        "LAST-ACTIVITY     STATUS  DIR     BRANCH  TITLE   ID\n\
             2026-01-01 00:00  idle    \\u{9b}  -       first   a\n\
             2026-01-01 00:00  idle    xxxxxx  -       second  b\n"
    );
    assert!(
        !text.lines().any(|line| line.chars().any(char::is_control)),
        "a cell kept a control character: {text:?}"
    );
}

/// A working directory is a session key, so two directories cannot be allowed
/// to arrive at one key through a lossy conversion.
#[cfg(unix)]
#[test]
fn a_working_directory_that_is_not_utf8_is_refused() {
    use std::os::unix::ffi::OsStringExt as _;

    let dir = tempfile::tempdir().expect("a temporary directory");
    // Nothing has to exist: the key is decided from the bytes alone.
    let path = dir
        .path()
        .join(std::ffi::OsString::from_vec(b"not-\xff-utf8".to_vec()));

    let error = working_directory(&path).expect_err("a non-UTF-8 directory is not a key");
    let text = error.to_string();
    assert!(text.contains("not valid UTF-8"), "{text}");
    assert!(text.contains("not-\u{fffd}-utf8"), "{text}");
}

/// A directory that is UTF-8 is keyed by its own bytes, which is what the
/// listing filters on and a resume looks up.
#[test]
fn a_utf8_working_directory_is_its_own_key() {
    assert_eq!(
        working_directory(Path::new("/work")).expect("a key"),
        "/work"
    );
    let dir = tempfile::tempdir().expect("a temporary directory");
    assert_eq!(
        working_directory(dir.path()).expect("a key"),
        dir.path().to_str().expect("a UTF-8 temporary directory")
    );
}

/// The status a listing shows is the one field a person scans for, so every
/// status a session can be stored in has a word of its own and the column is
/// as wide as the longest of them.
#[test]
fn a_listing_names_every_status_a_session_can_be_in() {
    let listed: Vec<SessionMeta> = [
        ("active", SessionStatus::Active),
        ("interrupted", SessionStatus::Interrupted),
        ("error", SessionStatus::Error),
    ]
    .into_iter()
    .map(|(id, status)| {
        let mut session = meta(id, None, "2026-01-01T00:00:00.000Z");
        session.status = status;
        session
    })
    .collect();

    assert_eq!(
        table(&rows(&listed, &Running::default()), false),
        "LAST-ACTIVITY     STATUS       BRANCH  TITLE  ID\n\
             2026-01-01 00:00  active       -              active\n\
             2026-01-01 00:00  interrupted  -              interrupted\n\
             2026-01-01 00:00  error        -              error\n"
    );
}

/// A store failure offers the move that fixes it. A mistyped id is the one
/// person-caused failure of the set, and the hint has to name where ids come
/// from — the listing, not the session directory.
#[test]
fn a_mistyped_id_points_at_the_listing_that_shows_the_real_ones() {
    let error = fail(StoreError::InvalidId(SessionId::from(
        "../escape".to_owned(),
    )));
    assert!(
        error.to_string().contains("../escape"),
        "the id it refused was dropped: {error}"
    );
    assert_eq!(
        error.message(),
        format!("{error} (session ids come from servo session ls)")
    );
}

/// A prefix that names several sessions is refused rather than guessed at, and
/// the hint is the only thing that turns the refusal into a fix.
#[test]
fn an_ambiguous_prefix_asks_for_more_of_the_id() {
    let error = fail(StoreError::Ambiguous {
        prefix: "20260101".to_owned(),
        matches: vec![
            SessionId::from("20260101-120000-dead".to_owned()),
            SessionId::from("20260101-120000-beef".to_owned()),
        ],
    });
    assert!(
        error.to_string().contains("20260101"),
        "the prefix it refused was dropped: {error}"
    );
    assert!(
        error
            .message()
            .ends_with("(type more of the id to name one session)"),
        "{}",
        error.message()
    );
}

/// What a newer Servo runs has one cause, and a file that is broken has its own.
#[test]
fn sessions_a_newer_servo_runs_are_one_line() {
    let id = |id: &str| SessionId::from(id.to_owned());
    let newer = || HostError::Newer {
        path: PathBuf::from("/h/host/x.json"),
        schema: 7,
    };
    let broken = HostError::Unreadable {
        path: PathBuf::from("/h/host/b.json"),
        reason: "it is empty".to_owned(),
    };
    let said = unknown(&[
        (id("01A"), newer()),
        (id("01B"), broken),
        (id("01C"), newer()),
    ]);
    assert_eq!(
        said,
        [
            "whether 01A and 01C are running is not known: a newer Servo started them",
            "whether 01B is running is not known: /h/host/b.json: it is empty",
        ]
    );
    let one = unknown(&[(id("01A"), newer())]);
    assert!(one[0].starts_with("whether 01A is running is not known: /h/host/x.json"));
}
