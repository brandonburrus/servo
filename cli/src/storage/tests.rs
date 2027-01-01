use std::fs;
use std::sync::{Arc, Mutex};

use servo_agent_core::DiscardEvents;
use servo_agent_plugin_sdk::{CommittedPayload, Event, MsgId};

use super::*;
use crate::assemble::tests::new_session;

struct World {
    _dir: tempfile::TempDir,
    context: Context,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a home");
        let context = Context {
            store: SessionStore::new(dir.path()),
            home: dir.path().to_path_buf(),
            kinds: kinds().expect("the shipped plugins"),
            config: StorageConfig::default(),
            worktrees: Some(dir.path().join("worktrees")),
            given: Given::default(),
        };
        Self { _dir: dir, context }
    }

    /// A closed session last used in the `year`, with 64 KiB of saved output and half as
    /// much in a job log.
    fn session(&self, year: u32) -> SessionId {
        let open = Arc::new(
            self.context
                .store
                .create(new_session("/work"))
                .expect("made"),
        );
        let id = open.meta().id;
        let said = CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            queue_id: None,
            msg_id: MsgId::from("msg_1"),
            content: Vec::new(),
            steered: false,
        };
        open.sink(Arc::new(DiscardEvents))
            .write(Event::committed(
                1,
                format!("{year}-01-02T10:00:00.000Z"),
                said,
            ))
            .expect("logged");
        let dir = self.context.store.dir(&id).expect("a path");
        for (file, bytes) in [("outputs/bash-1.txt", 64), ("jobs/1.log", 32)] {
            let file = dir.join(file);
            fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
            fs::write(file, vec![b'x'; bytes * 1024]).expect("a file");
        }
        id
    }

    fn output_of(&self, id: &SessionId) -> u64 {
        let dir = self.context.store.dir(id).expect("a path");
        fs::metadata(dir.join("outputs/bash-1.txt")).map_or(0, |meta| meta.len())
    }

    fn shown(&self) -> String {
        let shown = Shown::read(&self.context).expect("a survey");
        text(&shown.report(&self.context))
    }

    /// Trim, with `answer` typed at the question when it is asked.
    fn trim(&self, args: StorageTrimArgs, answer: Option<&str>) -> (Result<u8, String>, String) {
        let mut asked = String::new();
        let mut ask = |question: &str| {
            asked = question.to_owned();
            Ok(answer.unwrap_or_default().to_owned())
        };
        let ask: Option<Ask<'_>> = match answer {
            Some(_) => Some(&mut ask),
            None => None,
        };
        let code = trim(&self.context, args, ask).map_err(|fail| fail.message());
        (code, asked)
    }
}

fn yes() -> StorageTrimArgs {
    StorageTrimArgs {
        yes: true,
        ..StorageTrimArgs::default()
    }
}

/// The shell completes what the default build can trim.
#[test]
fn completions_offer_every_kind_there_is() {
    let kinds = kinds().expect("the shipped plugins");
    let mut names: Vec<&str> = kinds.names().collect();
    names.sort_unstable();
    let mut offered = KINDS.to_vec();
    offered.sort_unstable();
    assert_eq!(offered, names);
    assert_eq!(unknown(&kinds, &StorageConfig::default().trim), None);
}

#[test]
fn the_report_names_every_kind_the_limit_and_what_goes_next() {
    let world = World::new();
    world.session(2020);
    let kept = world.session(2021);
    storage::keep(&world.context.store, &kept, true).expect("kept");
    fs::create_dir_all(world.context.home.join("worktrees/proj/quiet-otter/.git")).expect("one");

    let text = world.shown();

    for expected in [
        " of 16 GiB",
        "outputs",
        "checkpoints",
        "2 sessions, 1 kept",
        "Outside the limit",
        "1 checkout",
        "voice model",
        "Next trim: 1 session unused for 30 days, about ",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    assert!(!text.contains(" \n"), "no line ends in a space: {text:?}");
}

#[test]
fn the_report_says_why_nothing_goes() {
    let mut world = World::new();
    assert!(world.shown().contains("Next trim: nothing to remove"));
    let id = world.session(2020);
    world.context.config.over_limit = OverLimit::Warn;
    world.context.config.limit = Some(1024);
    let warned = world.shown();
    assert!(
        warned.contains("Over the limit. Nothing is removed by itself"),
        "{warned}"
    );
    world.context.config.over_limit = OverLimit::Trim;
    storage::keep(&world.context.store, &id, true).expect("kept");
    let stuck = world.shown();
    assert!(stuck.contains("nothing that may be removed"), "{stuck}");
    world.context.config.limit = None;
    assert!(world.shown().contains("no limit"));
}

#[test]
fn the_json_has_the_same_numbers() {
    let world = World::new();
    let id = world.session(2020);
    let shown = Shown::read(&world.context).expect("a survey");
    let json = shown.json(&world.context);
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["total_bytes"], shown.survey.total());
    assert_eq!(json["limit_bytes"], 16_u64 << 30);
    assert_eq!(json["largest"][0]["id"], id.as_str());
    assert_eq!(json["largest"][0]["kept"], false);
    assert_eq!(json["next_trim"]["sessions"], 1);
    let outputs = json["kinds"].as_array().expect("kinds");
    assert!(outputs.iter().any(|kind| kind["name"] == "outputs"
        && kind["sessions"] == 1
        && kind["bytes"].as_u64() > Some(0)));
}

#[test]
fn trimming_asks_first_and_takes_only_yes() {
    let world = World::new();
    let id = world.session(2020);
    let full = world.output_of(&id);

    let (refused, _) = world.trim(StorageTrimArgs::default(), None);
    assert!(refused.expect_err("nobody to ask").contains("--yes"));
    let (code, asked) = world.trim(StorageTrimArgs::default(), Some("\n"));
    assert_eq!(code, Ok(1));
    assert!(asked.contains("from 1 session?"), "{asked}");
    let dry = StorageTrimArgs {
        dry_run: true,
        ..yes()
    };
    assert_eq!(world.trim(dry, None).0, Ok(0));
    assert_eq!(world.output_of(&id), full, "nothing went");

    assert_eq!(world.trim(StorageTrimArgs::default(), Some("y\n")).0, Ok(0));
    assert!(world.output_of(&id) < full);
    assert_eq!(world.trim(yes(), None).0, Ok(0), "with nothing left to do");
}

#[test]
fn a_kind_an_age_and_a_session_can_be_named() {
    let mut world = World::new();
    let (first, second) = (world.session(2020), world.session(2021));
    let full = world.output_of(&first);
    // A person's word goes over the setting.
    world.context.config.trim = Vec::new();
    world.context.config.trim_after_days = None;
    assert_eq!(world.trim(yes(), None).0, Ok(0));
    assert_eq!(world.output_of(&first), full);

    let one = StorageTrimArgs {
        session: Some(first.to_string()),
        kinds: vec!["outputs".to_owned()],
        ..yes()
    };
    assert_eq!(world.trim(one, None).0, Ok(0));
    assert!(world.output_of(&first) < full);
    assert_eq!(world.output_of(&second), full);

    for (days, gone) in [(1_000_000, false), (0, true)] {
        let old = StorageTrimArgs {
            older_than: Some(days),
            kinds: vec!["outputs".to_owned()],
            ..yes()
        };
        assert_eq!(world.trim(old, None).0, Ok(0));
        assert_eq!(world.output_of(&second) < full, gone, "{days}");
    }

    let wrong = StorageTrimArgs {
        kinds: vec!["logs".to_owned()],
        ..yes()
    };
    let refused = world.trim(wrong, None).0.expect_err("no such kind");
    assert!(
        refused.contains("\"logs\"") && refused.contains("outputs"),
        "{refused}"
    );
}

/// They go with everything else, and never when something else was named.
#[test]
fn temporary_files_are_shown_and_go_unless_a_kind_is_named() {
    let world = World::new();
    let id = world.session(2020);
    let dir = world.context.store.dir(&id).expect("a path").join("tmp");
    fs::create_dir_all(&dir).expect("a folder");
    let file = dir.join("compiled");
    fs::write(&file, vec![b'x'; 64 * 1024]).expect("a file");

    let text = world.shown();
    assert!(text.contains("  temporary "), "{text}");
    assert!(
        text.contains(", and about 64 KiB of temporary files"),
        "{text}"
    );
    let shown = Shown::read(&world.context).expect("a survey");
    let json = shown.json(&world.context);
    assert_eq!(json["temporary_bytes"], 64 * 1024);
    assert_eq!(json["next_trim"]["temporary_bytes"], 64 * 1024);

    let trims = |kinds: &[&str], older_than| {
        let args = StorageTrimArgs {
            kinds: kinds.iter().map(|kind| (*kind).to_owned()).collect(),
            older_than,
            ..yes()
        };
        assert_eq!(world.trim(args, None).0, Ok(0));
        !file.exists()
    };
    assert!(!trims(&["outputs"], None));
    assert!(!trims(&[], Some(1_000_000)));
    assert!(trims(&[], Some(1)));
}

#[test]
fn a_kept_or_open_session_is_refused_by_name() {
    let world = World::new();
    let id = world.session(2020);
    let named = || StorageTrimArgs {
        session: Some(id.to_string()),
        ..yes()
    };
    let store = &world.context.store;
    storage::keep(store, &id, true).expect("kept");
    assert_eq!(world.trim(named(), None).0, Ok(1));
    storage::keep(store, &id, false).expect("let go");
    let open = store.lock_only(&id).expect("open");
    assert_eq!(world.trim(named(), None).0, Ok(1));
    drop(open);
    assert_eq!(world.trim(named(), None).0, Ok(0));
}

#[test]
fn the_daily_cleanup_says_what_it_freed_once_and_what_is_over() {
    let mut world = World::new();
    world.session(2020);
    world.context.config.limit = Some(1024);
    world.context.config.trim.push("nonsense".to_owned());

    let said = cleaned_up(&world.context, None);

    let [
        Said::Note(freed),
        Said::Warning(over),
        Said::Warning(unknown),
    ] = said.as_slice()
    else {
        panic!("{said:?}");
    };
    assert!(freed.contains("from 1 stored session"), "{freed}");
    assert!(over.contains("over the limit of 1.0 KiB"), "{over}");
    assert!(unknown.contains("nonsense"), "{unknown}");
    assert_eq!(cleaned_up(&world.context, None), [], "not again today");
}

/// Told to delete, a cleanup and a trim name each session that goes with its conversation.
#[test]
fn whole_sessions_are_named_when_they_go() {
    let mut world = World::new();
    let ids = [2020, 2021, 2022].map(|year| world.session(year));
    world.context.config.over_limit = OverLimit::Delete;
    world.context.config.limit = Some(1);
    assert!(world.shown().contains("3 whole sessions deleted"));
    let next = &Shown::read(&world.context)
        .expect("a survey")
        .json(&world.context)["next_trim"];
    assert_eq!(next["deleted_sessions"], 3);

    let dry = StorageTrimArgs {
        dry_run: true,
        ..StorageTrimArgs::default()
    };
    assert_eq!(world.trim(dry, None).0, Ok(0));
    let (code, asked) = world.trim(StorageTrimArgs::default(), Some("n"));
    assert_eq!(code, Ok(1));
    assert!(
        asked.contains("delete 3 sessions with their conversations"),
        "{asked}"
    );
    // Whoever names what to trim is not asked about the rest.
    let old = StorageTrimArgs {
        older_than: Some(1),
        yes: true,
        ..StorageTrimArgs::default()
    };
    assert_eq!(world.trim(old, None).0, Ok(0));
    let there = |id: &SessionId| world.context.store.dir(id).expect("a path").exists();
    assert!(ids.iter().all(there));

    let opens = Some(Resume::Id(ids[0].to_string()));
    let said = cleaned_up(&world.context, opens);
    let [Said::Note(deleted), Said::Warning(over)] = said.as_slice() else {
        panic!("{said:?}");
    };
    assert!(
        deleted.contains("2 sessions with their conversations"),
        "{deleted}"
    );
    assert!(deleted.contains(ids[1].as_str()) && deleted.contains(ids[2].as_str()));
    assert!(over.contains("over the limit"), "{over}");
    assert!(there(&ids[0]), "it is about to be opened");
    assert!(!there(&ids[1]) && !there(&ids[2]));

    let (code, asked) = world.trim(StorageTrimArgs::default(), Some("y"));
    assert_eq!(code, Ok(0));
    assert!(
        asked.starts_with("Delete 1 session with its conversation"),
        "{asked}"
    );
    assert!(!there(&ids[0]));
}

#[test]
fn sessions_that_fail_alike_share_a_line() {
    let id = |id: &str| SessionId::from(id.to_owned());
    let failed = [
        (id("01A"), "full"),
        (id("01B"), "gone"),
        (id("01C"), "full"),
    ];
    assert_eq!(
        each_failed(&failed, "trimmed"),
        [
            "sessions 01A and 01C could not be trimmed: full",
            "session 01B could not be trimmed: gone",
        ]
    );
}

/// A terminal that a run draws on, or one that is gone, must not lose the exit code.
#[test]
fn a_refusal_is_said_where_everything_else_is() {
    let said = Arc::new(Mutex::new(Vec::new()));
    let hears = Arc::clone(&said);
    style::say_through(Some(Box::new(move |line| {
        hears.lock().expect("said").push(line.to_owned());
        true
    })));
    let code = refuse(&TrimRefusal::Busy);
    style::say_through(None);

    assert_eq!(code.ok(), Some(1));
    assert_eq!(
        said.lock().expect("said").len(),
        2,
        "the error and its hint"
    );
}
