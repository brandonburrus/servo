use std::os::unix::fs::{PermissionsExt as _, symlink};

use serde_json::json;
use servo_agent_plugin_sdk::{
    EVENTS_FILE, Extra, Manifest, OUTPUTS_DIR, STORAGE_FILE, StorageRoom,
};

use super::*;
use crate::store::NewSession;

mod deleting;
mod over;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const CHECKPOINTS: &str = "plugins/checkpoints/repo/objects/pack";

/// A store whose clock says `now`.
struct Home {
    _dir: tempfile::TempDir,
    store: SessionStore,
    kinds: Kinds,
    now: SystemTime,
}

fn plugin(id: &'static str, extras: &[Extra]) -> Manifest {
    Manifest::new(id, "0.0.0", "a plugin").with_extras(extras)
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let checkpoints = plugin(
            "checkpoints",
            &[Extra::new("checkpoints", &["repo", "index"])],
        );
        Self {
            store: SessionStore::new(dir.path()),
            _dir: dir,
            kinds: Kinds::of([&checkpoints]).expect("a valid manifest"),
            now: SystemTime::now(),
        }
    }

    /// A stored session last used `days` ago, with 64 KiB in each kind.
    fn session(&self, days: u32) -> SessionId {
        self.stored(days, None)
    }

    fn agent(&self, days: u32, parent: &SessionId) -> SessionId {
        self.stored(days, Some(parent))
    }

    fn stored(&self, days: u32, parent: Option<&SessionId>) -> SessionId {
        let id = crate::id::new_session_id();
        let dir = self.dir(&id);
        for folder in [OUTPUTS_DIR, JOBS_DIR, CHECKPOINTS, "blobs"] {
            fs::create_dir_all(dir.join(folder)).expect("a folder");
        }
        let prompt = crate::hash::sha256_hex(b"the prompt");
        fs::write(dir.join("blobs").join(prompt.as_str()), "the prompt").expect("the prompt");
        let at = rfc3339_millis(self.now - DAY * days);
        let output = dir.join("outputs/bash-1.txt").display().to_string();
        let mut created = json!({"type": "session.created", "schema_version": 6,
            "session_id": id, "depth": u8::from(parent.is_some()), "cwd": "/work", "model": "m",
            "provider": "p", "api": "chat_completions", "executor": "none",
            "servo_version": "0.0.0", "plugins": [], "system_prompt_sha256": prompt.as_str(),
            "system_prompt_blob": format!("sha256:{}", prompt.as_str())});
        if let Some(parent) = parent {
            created["parent_id"] = json!(parent);
        }
        let events = [
            created,
            json!({"type": "user.message", "msg_id": "msg_1",
                "content": [{"type": "text", "text": "fix it"}]}),
            json!({"type": "turn.started", "turn_id": "turn_1"}),
            json!({"type": "tool.finished", "call_id": "call_1", "exit_code": 0,
                "timed_out": false, "interrupted": false, "shell_reset": false,
                "output_inline": "cut, see $SESSION/outputs/bash-1.txt",
                "output_path": output, "output_bytes": 65536, "output_lines": 1,
                "binary": false, "duration_ms": 1}),
            json!({"type": "turn.finished", "turn_id": "turn_1", "reason": "completed"}),
        ];
        let mut log = String::new();
        for (index, mut event) in events.into_iter().enumerate() {
            event["seq"] = json!(index + 1);
            event["ts"] = json!(at);
            log.push_str(&event.to_string());
            log.push('\n');
        }
        fs::write(dir.join(EVENTS_FILE), log).expect("the log");
        let bulk = vec![b'x'; 32 * 1024];
        for file in [
            "outputs/bash-1.txt",
            "outputs/bash-2.txt",
            "jobs/1.log",
            "jobs/2.log",
        ] {
            fs::write(dir.join(file), &bulk).expect("an extra");
        }
        for file in ["a", "b"] {
            fs::write(dir.join(CHECKPOINTS).join(file), &bulk).expect("a checkpoint");
        }
        id
    }

    fn dir(&self, id: &SessionId) -> PathBuf {
        self.store.dir(id).expect("a session path")
    }

    fn has(&self, id: &SessionId, file: &str) -> bool {
        self.dir(id).join(file).exists()
    }

    fn total(&self) -> u64 {
        survey(&self.store, &self.kinds).expect("a survey").total()
    }

    fn daily(&self, config: &StorageConfig) -> Option<Daily> {
        self.daily_for(config, Duration::from_secs(60))
    }

    fn daily_for(&self, config: &StorageConfig, work: Duration) -> Option<Daily> {
        daily_at(
            &self.store,
            &self.kinds,
            config,
            &NeverDeletes,
            None,
            (self.now, work),
        )
        .expect("a pass")
    }

    /// Leave 32 KiB in the temporary folder of `id`, some of it where nothing can be
    /// removed before the folder is opened up.
    fn scratch(&self, id: &SessionId) {
        let folder = self.dir(id).join("tmp/cache");
        fs::create_dir_all(&folder).expect("a folder");
        fs::write(folder.join("compiled"), vec![b'x'; 32 * 1024]).expect("a file");
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).expect("closed");
    }

    /// Whether `id` still has what [`Home::scratch`] left.
    fn scratched(&self, id: &SessionId) -> bool {
        assert!(self.dir(id).join("tmp").is_dir(), "the folder stays");
        self.has(id, "tmp/cache/compiled")
    }

    /// Trim everything that may go, whatever its age.
    fn trim_all(&self) -> Trimmed {
        trim(&self.store, &self.kinds, &everything(), &NeverDeletes).expect("a trim")
    }
}

/// For what must not come to deleting a session.
struct NeverDeletes;

impl Deletes for NeverDeletes {
    fn plan(&self, contents: Contents) -> Plan {
        panic!("{:?} was to be deleted", contents.sessions)
    }

    fn carry_out(&self, _: &Deleting<'_>, going: Going) -> Vec<String> {
        panic!("{:?} was deleted", going.sessions)
    }
}

/// By age alone.
fn aged() -> StorageConfig {
    StorageConfig {
        limit: None,
        ..StorageConfig::default()
    }
}

/// By size alone.
fn sized(limit: u64) -> StorageConfig {
    StorageConfig {
        limit: Some(limit),
        trim_after_days: None,
        ..StorageConfig::default()
    }
}

fn everything() -> Trim {
    Trim {
        after_days: Some(0),
        ..Trim::by(&aged())
    }
}

fn ids(trimmed: &Trimmed) -> Vec<&SessionId> {
    trimmed.freed.iter().map(|freed| &freed.id).collect()
}

#[test]
fn a_session_unused_for_long_loses_its_extras_and_nothing_else() {
    let home = Home::new();
    let (old, recent) = (home.session(31), home.session(29));
    let log = fs::read(home.dir(&old).join(EVENTS_FILE)).expect("the log");
    let before = home.total();

    let done = home.daily(&aged()).expect("a pass is due");

    assert_eq!(ids(&done.trimmed), [&old]);
    let kinds: Vec<_> = done.trimmed.freed[0].kinds.keys().collect();
    assert_eq!(kinds, ["checkpoints", "jobs", "outputs"]);
    assert!(done.trimmed.bytes() >= 6 * 32 * 1024);
    assert!(home.total() < before);
    for gone in [
        "outputs/bash-1.txt",
        "jobs/1.log",
        "plugins/checkpoints/repo",
    ] {
        assert!(!home.has(&old, gone), "{gone} went");
        assert!(home.has(&recent, gone), "{gone} stays where it is recent");
    }
    assert_eq!(
        fs::read(home.dir(&old).join(EVENTS_FILE)).expect("the log"),
        log
    );
    assert_eq!(home.store.open(&old).expect("it opens").events().len(), 5);
}

/// The next output is numbered after the highest file, and the conversation already
/// names the numbers up to it.
#[test]
fn the_highest_number_stays_taken_by_a_note() {
    let home = Home::new();
    let id = home.session(40);
    home.daily(&aged()).expect("a pass");
    for file in ["outputs/bash-2.txt", "jobs/2.log"] {
        let note = fs::read_to_string(home.dir(&id).join(file)).expect("the note");
        assert_eq!(note, "Servo removed this to free disk space.\n");
    }
    // The note is nothing to trim again.
    assert_eq!(home.trim_all().freed, []);
}

#[test]
fn over_the_limit_the_least_recently_used_go_first_and_only_as_far_as_needed() {
    let home = Home::new();
    let recent = home.session(1);
    let oldest = home.session(9);
    let middle = home.session(5);
    let total = home.total();
    // Two kinds of 64 KiB have to go to be below nine tenths.
    let limit = (total - 100 * 1024) * 10 / 9;

    assert_eq!(
        home.trim_with(&sized(total)).freed,
        [],
        "at the limit is fine"
    );
    let done = home.trim_with(&sized(limit));

    assert_eq!(ids(&done), [&oldest]);
    let kinds: Vec<_> = done.freed[0].kinds.keys().collect();
    assert_eq!(
        kinds,
        ["checkpoints", "outputs"],
        "in the order of the setting"
    );
    assert!(done.total <= limit / 10 * 9);
    // The record of what was trimmed is new, and is not counted.
    assert!(
        home.total().abs_diff(done.total) <= 8192,
        "what it says is what there is: {} and {}",
        done.total,
        home.total()
    );
    assert!(home.has(&oldest, "jobs/1.log"));
    for id in [&middle, &recent] {
        assert!(home.has(id, "plugins/checkpoints/repo"));
    }
}

impl Home {
    fn trim_with(&self, config: &StorageConfig) -> Trimmed {
        trim(&self.store, &self.kinds, &Trim::by(config), &NeverDeletes).expect("a trim")
    }
}

#[test]
fn a_kind_that_is_not_listed_stays_and_a_limit_that_cannot_be_met_is_said() {
    let home = Home::new();
    let id = home.session(40);
    let config = StorageConfig {
        limit: Some(1),
        trim: vec!["jobs".to_owned()],
        ..StorageConfig::default()
    };
    let done = home.daily(&config).expect("a pass");
    assert!(!home.has(&id, "jobs/1.log"));
    assert!(home.has(&id, "outputs/bash-1.txt"));
    assert!(home.has(&id, "plugins/checkpoints/repo"));
    assert_eq!(done.over.len(), 1);
    assert_eq!(done.over[0].top.id, id);
}

#[test]
fn told_to_warn_it_removes_nothing_however_old() {
    let home = Home::new();
    let id = home.session(400);
    let config = StorageConfig {
        limit: Some(1),
        over_limit: OverLimit::Warn,
        ..StorageConfig::default()
    };
    let done = home.daily(&config).expect("a pass");
    assert_eq!(done.trimmed.freed, []);
    assert_eq!(done.over.len(), 1);
    assert!(home.has(&id, "outputs/bash-1.txt"));
}

#[test]
fn what_is_open_kept_or_cut_off_is_not_touched() {
    let home = Home::new();
    let ids: Vec<_> = (0..5).map(|_| home.session(40)).collect();
    let [open, kept, running, job, damaged] = &ids[..] else {
        unreachable!()
    };
    let _open = home.store.lock_only(open).expect("the lock");
    assert!(keep(&home.store, kept, true).expect("kept"));
    for (id, guard) in [(running, "run/1-1.guard"), (job, "jobs/run/1.guard")] {
        let guard = home.dir(id).join(guard);
        fs::create_dir_all(guard.parent().expect("a folder")).expect("the folder");
        fs::write(guard, "{}").expect("a guard");
    }
    // It could say that the session is kept.
    fs::write(home.dir(damaged).join(STORAGE_FILE), "{").expect("a record");

    assert_eq!(home.trim_all().freed, []);
    for id in &ids {
        assert!(home.has(id, "outputs/bash-1.txt"));
    }

    assert!(!keep(&home.store, kept, true).expect("kept already"));
    assert!(keep(&home.store, kept, false).expect("let go"));
    assert_eq!(super::tests::ids(&home.trim_all()), [kept]);
}

#[test]
fn a_session_and_its_agents_are_used_kept_and_trimmed_together() {
    let home = Home::new();
    let top = home.session(40);
    let agent = home.agent(40, &top);
    let helper = home.agent(40, &agent);
    let busy = home.session(40);
    let recent = home.agent(2, &busy);
    let held = home.session(40);
    let open = home.agent(40, &held);
    let _open = home.store.lock_only(&open).expect("the lock");

    let done = home.daily(&aged()).expect("a pass").trimmed;

    assert_eq!(ids(&done), [&top]);
    assert_eq!(done.failed.len(), 0);
    for id in [&top, &agent, &helper] {
        assert!(!home.has(id, "outputs/bash-1.txt"));
    }
    for id in [&busy, &recent, &held, &open] {
        assert!(home.has(id, "outputs/bash-1.txt"));
    }
}

#[test]
fn a_pass_runs_once_a_day_and_goes_on_at_once_when_it_was_not_through() {
    let mut home = Home::new();
    home.session(40);
    let cut_short = home.daily_for(&aged(), Duration::ZERO).expect("a pass");
    assert!(cut_short.trimmed.unfinished);
    assert_eq!(cut_short.trimmed.freed, []);
    let next = home.daily(&aged()).expect("it goes on");
    assert_eq!(next.trimmed.freed.len(), 1);

    home.session(40);
    home.now += DAY - Duration::from_secs(1);
    assert!(home.daily(&aged()).is_none(), "not a day later");
    home.now += Duration::from_secs(1);
    assert!(home.daily(&aged()).is_some());
    home.now -= DAY * 7;
    assert!(home.daily(&aged()).is_some(), "the clock was set back");
}

#[test]
fn a_dry_run_says_what_would_go_and_changes_nothing() {
    let home = Home::new();
    let id = home.session(40);
    let dry = Trim {
        dry_run: true,
        ..everything()
    };
    let would = trim(&home.store, &home.kinds, &dry, &NeverDeletes).expect("a trim");
    assert!(home.has(&id, "outputs/bash-1.txt"));
    assert!(!home.has(&id, STORAGE_FILE));
    let did = home.trim_all();
    assert_eq!(would.freed, did.freed);
    assert_eq!(would.total, did.total);
}

#[test]
fn one_session_can_be_named_unless_it_is_not_to_be_touched() {
    let home = Home::new();
    let (named, other) = (home.session(0), home.session(40));
    let agent = home.agent(0, &named);
    let only = |id: &SessionId| {
        let only = Trim {
            only: Some(id.clone()),
            ..Trim::by(&StorageConfig::default())
        };
        trim(&home.store, &home.kinds, &only, &NeverDeletes)
    };
    let refused = |id: &SessionId| only(id).expect_err("a refusal").to_string();

    assert!(refused(&agent).contains("is an agent of session"));
    assert!(refused(&SessionId::from("nothing")).contains("no session"));
    let lock = home.store.lock_only(&agent).expect("the lock");
    assert!(refused(&named).contains("is open"));
    drop(lock);
    keep(&home.store, &named, true).expect("kept");
    assert!(refused(&named).contains("is kept"));
    keep(&home.store, &named, false).expect("let go");
    fs::write(home.dir(&named).join("reaped"), "").expect("a record");
    assert!(refused(&named).contains("may have left commands running"));
    fs::remove_file(home.dir(&named).join("reaped")).expect("settled");

    assert_eq!(ids(&only(&named).expect("it is free")), [&named]);
    assert!(home.has(&other, "outputs/bash-1.txt"));
}

#[test]
fn only_one_pass_runs_at_a_time() {
    let home = Home::new();
    home.session(40);
    let pass = index::Pass::begin(&home.store)
        .expect("the lock")
        .expect("free");
    assert!(home.daily(&aged()).is_none());
    let busy = trim(&home.store, &home.kinds, &everything(), &NeverDeletes).expect_err("busy");
    assert!(matches!(busy, TrimRefusal::Busy), "{busy}");
    drop(pass);
    assert_eq!(home.trim_all().freed.len(), 1);
}

/// Without the wait, a resume in the moment of a trim would say that the session is open
/// in another process.
#[test]
fn a_resume_waits_for_the_session_that_is_being_trimmed() {
    let home = Home::new();
    let (id, other) = (home.session(40), home.session(40));
    let pass = index::Pass::begin(&home.store)
        .expect("the lock")
        .expect("free");
    let elsewhere = home.store.lock_only(&other).expect("the lock");
    let survey = survey(&home.store, &home.kinds).expect("a survey");
    let unit = survey
        .units
        .iter()
        .find(|unit| unit.top.id == id)
        .expect("it");
    let Ok(held) = hold(&home.store, &home.kinds, &pass, unit, false) else {
        panic!("nobody has it");
    };
    assert!(home.store.lock_only(&other).is_err(), "this one is open");
    std::thread::scope(|scope| {
        let resume = scope.spawn(|| home.store.open(&id).map(|open| open.events().len()));
        std::thread::sleep(Duration::from_millis(100));
        assert!(!resume.is_finished());
        drop(held);
        assert_eq!(resume.join().expect("no panic").expect("it opens"), 5);
    });
    drop(elsewhere);
}

/// The pass can let go between a resume finding the session taken and asking who has it.
#[test]
fn a_resume_gets_a_session_that_is_let_go_while_it_asks() {
    let home = Home::new();
    let id = home.session(40);
    let pass = index::Pass::begin(&home.store)
        .expect("the lock")
        .expect("free");
    let survey = survey(&home.store, &home.kinds).expect("a survey");
    for _ in 0..500 {
        let Ok(held) = hold(&home.store, &home.kinds, &pass, &survey.units[0], false) else {
            panic!("nobody has it");
        };
        std::thread::scope(|scope| {
            let resume = scope.spawn(|| home.store.lock_only(&id).map(drop));
            drop(held);
            resume.join().expect("no panic").expect("it is free");
        });
    }
}

#[test]
fn what_a_crash_left_goes_with_the_next_pass() {
    let home = Home::new();
    let id = home.session(40);
    // The record is written before anything is removed.
    Record::update(&home.dir(&id), |record| {
        record.trimmed.insert(
            "outputs".to_owned(),
            record::Trimmed {
                at: "2026-12-25T00:00:00.000Z".to_owned(),
                through: 2,
            },
        );
    })
    .expect("a record");
    home.daily(&aged()).expect("a pass");
    assert!(!home.has(&id, "outputs/bash-1.txt"));
}

#[test]
fn a_record_keeps_what_another_version_wrote() {
    let home = Home::new();
    let id = home.session(0);
    let path = home.dir(&id).join(STORAGE_FILE);
    fs::write(&path, r#"{"archived":"2026-12-25"}"#).expect("a record");
    keep(&home.store, &id, true).expect("kept");
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).expect("the record")).expect("json");
    assert_eq!(record, json!({"archived": "2026-12-25", "kept": true}));
}

#[test]
fn a_link_in_place_of_a_folder_is_not_followed() {
    let home = Home::new();
    let id = home.session(40);
    let elsewhere = tempfile::tempdir().expect("temp dir");
    fs::create_dir(elsewhere.path().join("objects")).expect("a folder");
    fs::write(elsewhere.path().join("bash-1.txt"), "mine").expect("a file");
    fs::write(elsewhere.path().join("bash-2.txt"), "mine").expect("a file");
    for folder in ["outputs", "plugins/checkpoints/repo"] {
        let folder = home.dir(&id).join(folder);
        fs::remove_dir_all(&folder).expect("removed");
        symlink(elsewhere.path(), &folder).expect("a link");
    }
    home.trim_all();
    for kept in ["bash-1.txt", "bash-2.txt", "objects"] {
        assert!(elsewhere.path().join(kept).exists(), "{kept}");
    }
}

#[test]
fn a_fork_accepts_what_was_trimmed_and_carries_it() {
    let home = Home::new();
    let id = home.session(40);
    keep(&home.store, &id, true).expect("kept");
    fs::remove_file(home.dir(&id).join("outputs/bash-1.txt")).expect("lost");
    assert!(home.store.fork(&id, None).is_err(), "nothing explains it");
    fs::write(home.dir(&id).join("outputs/bash-1.txt"), "again").expect("back");
    keep(&home.store, &id, false).expect("let go");
    home.trim_all();

    let fork = home.store.fork(&id, None).expect("a fork").id;

    let record = Record::read(&home.dir(&fork)).expect("its record");
    assert!(record.covers(OUTPUTS, 2) && !record.kept);
    // Its log names the first output, so its own next one must be the second.
    let note = fs::read_to_string(home.dir(&fork).join("outputs/bash-1.txt")).expect("a note");
    assert!(note.contains("removed"));
    home.store.fork(&fork, None).expect("a fork of the fork");
}

#[test]
fn what_the_model_kept_goes_last_and_its_folders_stay() {
    let home = Home::new();
    let id = home.session(40);
    let dir = home.dir(&id);
    fs::create_dir_all(dir.join("plan/1")).expect("a plan");
    fs::write(dir.join("plan/1/plan.md"), "a plan").expect("a plan");
    fs::create_dir_all(dir.join("scratch")).expect("a folder");
    fs::write(dir.join("scratch/notes.md"), "notes").expect("notes");
    let listed = StorageConfig::default().trim;
    assert!(listed.ends_with(&["plan".to_owned(), "scratch".to_owned()]));

    let trimmed = home.trim_all();

    let kinds = &trimmed.freed.first().expect("one session").kinds;
    assert!(kinds.contains_key("plan") && kinds.contains_key("scratch"));
    for kept in ["plan", "scratch"] {
        assert_eq!(fs::read_dir(dir.join(kept)).expect("the folder").count(), 0);
        assert!(
            Record::read(&dir)
                .expect("its record")
                .trimmed
                .contains_key(kept)
        );
    }
}

#[test]
fn sizes_are_measured_again_only_when_the_log_has_changed() {
    let home = Home::new();
    let id = home.session(40);
    let config = StorageConfig {
        over_limit: OverLimit::Warn,
        ..StorageConfig::default()
    };
    home.daily(&config).expect("a pass");
    let before = home.total();
    let more = home.dir(&id).join("outputs/bash-3.txt");
    fs::write(more, vec![b'x'; 64 * 1024]).expect("an output");
    assert_eq!(home.total(), before);
    let log = home.dir(&id).join(EVENTS_FILE);
    let mut text = fs::read_to_string(&log).expect("the log");
    text.push('\n');
    fs::write(&log, text).expect("the log");
    assert!(home.total() > before);
}

#[test]
fn an_empty_home_is_left_empty() {
    let home = Home::new();
    assert!(home.daily(&StorageConfig::default()).is_none());
    assert!(!home.store.root().exists());
    assert_eq!(home.total(), 0);
}

#[test]
fn a_plugin_can_declare_only_its_own_files_under_a_free_name() {
    let refused = |extra: Extra| Kinds::of([&plugin("notes", &[extra])]).expect_err("refused");
    for path in ["../checkpoints", "/etc", "", "a/../../b"] {
        let said = refused(Extra::new("notes", &[path]));
        assert!(said.contains("not inside its own folder"), "{path}: {said}");
    }
    for name in ["outputs", "jobs", "My notes", ""] {
        let said = refused(Extra::new(name, &["a"]));
        assert!(said.contains("taken or not a name"), "{name}: {said}");
    }
    let kinds = Kinds::of([&plugin("notes", &[Extra::new("notes", &["a/b"])])]).expect("fine");
    assert!(kinds.has("notes") && kinds.has("jobs") && !kinds.has("checkpoints"));
}

#[test]
fn a_run_that_is_not_saved_is_neither_counted_nor_trimmed() {
    let home = Home::new();
    let open = home
        .store
        .create_unsaved(NewSession {
            cwd: "/work".to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat_completions".to_owned(),
            servo_version: "0.0.0".to_owned(),
        })
        .expect("a session");
    fs::write(open.dir().join("outputs/bash-1.txt"), vec![b'x'; 65536]).expect("an output");
    assert_eq!(home.total(), 0);
    assert_eq!(home.trim_all().freed, []);
}

#[test]
fn what_is_due_is_what_a_pass_removes() {
    let home = Home::new();
    for days in [1, 9, 40, 50] {
        home.session(days);
    }
    let kept = home.session(60);
    keep(&home.store, &kept, true).expect("kept");
    let total = home.total();
    for config in [
        aged(),
        sized(total - 100 * 1024),
        StorageConfig {
            limit: Some(total / 2),
            ..StorageConfig::default()
        },
        StorageConfig {
            trim: Vec::new(),
            ..aged()
        },
    ] {
        let trim_by = Trim {
            dry_run: true,
            ..Trim::by(&config)
        };
        let survey = survey(&home.store, &home.kinds).expect("a survey");
        let due = survey.due_at(&trim_by, home.now);
        let done = trim(&home.store, &home.kinds, &trim_by, &NeverDeletes).expect("a dry run");
        assert_eq!(
            (due.sessions, due.bytes),
            (done.freed.len(), done.bytes()),
            "{config:?}"
        );
    }
}

#[test]
fn a_pass_empties_the_temporary_folders_of_closed_sessions_whatever_their_age() {
    for over_limit in [OverLimit::Trim, OverLimit::Warn] {
        let home = Home::new();
        let [new, old, open, kept] = [1, 40, 1, 1].map(|days| home.session(days));
        let agent = home.agent(1, &new);
        for id in [&new, &old, &open, &kept, &agent] {
            home.scratch(id);
        }
        let _open = home.store.lock_only(&open).expect("the lock");
        keep(&home.store, &kept, true).expect("kept");
        let config = StorageConfig {
            over_limit,
            ..aged()
        };
        let trim = Trim::by_itself(&config);
        let due = survey(&home.store, &home.kinds)
            .expect("a survey")
            .due_at(&trim, home.now);
        let before = home.total();

        let done = home.daily(&config).expect("a pass").trimmed;

        assert_eq!(done.failed, []);
        for (id, left) in [(&new, false), (&old, false), (&agent, false)] {
            assert_eq!(home.scratched(id), left);
        }
        assert!(home.scratched(&open) && home.scratched(&kept));
        assert!(home.has(&new, "outputs/bash-1.txt"));
        assert_eq!(done.bytes(), due.bytes + due.temporary);
        assert!(due.temporary >= 3 * 32 * 1024);
        assert_eq!(done.total, before - done.bytes());
        // What was trimmed is written down, which takes a block of its own.
        assert!(home.total() - done.total <= 4096);
        let trims = over_limit == OverLimit::Trim;
        assert_eq!(due.sessions, usize::from(trims));
        let of_old = done.freed.iter().find(|freed| freed.id == old);
        let kinds = &of_old.expect("the old one").kinds;
        assert_eq!(kinds.len(), if trims { 4 } else { 1 }, "{kinds:?}");
        assert!(kinds.contains_key(TEMPORARY));
    }
}

/// Over the limit, a session can be visited for its temporary files and again for the
/// rest, and is still one session.
#[test]
fn temporary_files_go_before_anything_else_does() {
    let home = Home::new();
    let (older, newer) = (home.session(2), home.session(1));
    home.scratch(&newer);
    let total = home.total();

    let done = home.daily(&sized(total - 1)).expect("a pass").trimmed;

    assert_eq!(ids(&done), [&newer]);
    assert!(home.has(&older, "plugins/checkpoints/repo"));

    let home = Home::new();
    let only = home.session(1);
    home.scratch(&only);
    let done = home.daily(&sized(1)).expect("a pass").trimmed;
    assert_eq!(ids(&done), [&only]);
    assert_eq!(done.freed[0].kinds.len(), 4);
}

#[test]
fn a_session_that_ends_leaves_no_temporary_files_and_neither_do_its_agents() {
    let home = Home::new();
    let top = home.session(0);
    let (agent, other) = (home.agent(0, &top), home.session(0));
    let all = [&top, &agent, &other];
    all.iter().for_each(|id| home.scratch(id));
    // Sizes that are remembered would name files that are gone.
    home.daily(&StorageConfig::default());
    all.iter().for_each(|id| home.scratch(id));

    ended(&home.store, &agent).expect("not a session of its own");
    let open = home.store.lock_only(&agent).expect("the lock");
    ended(&home.store, &top).expect("one of them is open");
    drop(open);
    assert!(all.iter().all(|id| home.scratched(id)));

    ended(&home.store, &top).expect("emptied");
    assert!(!home.scratched(&top) && !home.scratched(&agent));
    assert!(home.scratched(&other));
    let survey = survey(&home.store, &home.kinds).expect("a survey");
    let of_top = survey.units.iter().find(|unit| unit.top.id == top);
    assert_eq!(of_top.expect("the session").sizes.temporary, 0);

    keep(&home.store, &other, true).expect("kept");
    ended(&home.store, &other).expect("left alone");
    assert!(home.scratched(&other));
}

/// An agent goes with the session that started it.
#[test]
fn an_agent_is_not_kept_by_itself() {
    let home = Home::new();
    let top = home.session(1);
    let agent = home.agent(1, &top);
    let deeper = home.agent(1, &agent);
    for id in [&agent, &deeper] {
        let refused = keep(&home.store, id, true).expect_err("an agent");
        assert!(matches!(&refused, TrimRefusal::Agent { top: of, .. } if *of == top));
    }
    let nobody = crate::id::new_session_id();
    assert!(matches!(
        keep(&home.store, &nobody, true),
        Err(TrimRefusal::Store(StoreError::NotFound(_)))
    ));
}

#[test]
fn the_disk_says_what_is_free() {
    let home = Home::new();
    assert!(free_space(home._dir.path()).expect("a file system") > 0);
    assert!(free_space(Path::new("/nowhere")).is_err());
}

/// The sessions of `home` that are archived now.
fn archived(home: &Home) -> Vec<SessionId> {
    let listed = home.store.list(None).expect("a listing").entries;
    marks(&home.store, &listed).archived.into_iter().collect()
}

/// Add an event to the log of `id`, as going on in it does.
fn goes_on(home: &Home, id: &SessionId, at: SystemTime) {
    let path = home.dir(id).join(EVENTS_FILE);
    let mut log = fs::read_to_string(&path).expect("the log");
    let event = json!({"type": "user.message", "msg_id": "msg_2", "seq": 6,
        "ts": rfc3339_millis(at), "content": [{"type": "text", "text": "go on"}]});
    log.push_str(&format!("{event}\n"));
    fs::write(path, log).expect("the log");
}

#[test]
fn an_archived_session_is_out_of_sight_with_its_agents_until_it_is_used() {
    let home = Home::new();
    let top = home.session(3);
    let agent = home.agent(2, &top);
    let other = home.session(1);
    let latest = || home.store.latest_in("/work").map(|(id, _)| id);

    assert_eq!(latest().expect("a session"), other);
    assert!(archive(&home.store, &other, true).expect("archived"));
    assert_eq!(latest().expect("the one before it"), top);
    assert!(archive(&home.store, &top, true).expect("archived"));
    assert!(!archive(&home.store, &top, true).expect("archived already"));
    let mut both = [top.clone(), agent.clone(), other.clone()];
    both.sort();
    assert_eq!(archived(&home), both);
    assert!(matches!(
        latest(),
        Err(StoreError::NothingToResume { only_children, .. }) if !only_children
    ));

    // A name is not use, and going on is, whoever writes that.
    home.store.rename(&top, "another name").expect("a name");
    assert_eq!(archived(&home), both);
    goes_on(&home, &top, SystemTime::now() + DAY);
    assert_eq!(archived(&home), std::slice::from_ref(&other));
    assert_eq!(latest().expect("it is back"), top);
    assert!(!archive(&home.store, &top, false).expect("it is back already"));

    assert!(archive(&home.store, &other, false).expect("brought back"));
    assert_eq!(archived(&home), []);
    // Its last event is later than the clock says it is now.
    assert!(archive(&home.store, &top, true).expect("archived again"));
    assert_eq!(archived(&home).len(), 2);
}

#[test]
fn an_agent_that_is_gone_on_with_by_itself_is_in_sight_again() {
    let home = Home::new();
    let top = home.session(3);
    let agent = home.agent(2, &top);
    archive(&home.store, &top, true).expect("archived");
    goes_on(&home, &agent, SystemTime::now() + DAY);
    assert_eq!(archived(&home), std::slice::from_ref(&top));
    // An agent can be listed without its session, when that is of another folder.
    let listed = home.store.list(None).expect("a listing").entries;
    let agents: Vec<_> = listed.into_iter().filter(|meta| meta.id == agent).collect();
    assert_eq!(marks(&home.store, &agents).archived.len(), 0);
}

#[test]
fn a_session_that_is_open_and_an_agent_by_itself_are_not_archived() {
    let home = Home::new();
    let top = home.session(1);
    let agent = home.agent(1, &top);
    let refused = archive(&home.store, &agent, true).expect_err("an agent");
    assert!(matches!(&refused, TrimRefusal::Agent { top: of, .. } if *of == top));
    for id in [&top, &agent] {
        let open = home.store.lock_only(id).expect("open");
        let refused = archive(&home.store, &top, true).expect_err("it is open");
        assert!(matches!(&refused, TrimRefusal::Open(of) if *of == top));
        drop(open);
    }
    assert_eq!(archived(&home), []);
    keep(&home.store, &top, true).expect("kept");
    archive(&home.store, &top, true).expect("archived");
    let listed = home.store.list(None).expect("a listing").entries;
    assert_eq!(
        marks(&home.store, &listed).kept.len(),
        2,
        "both are said of it"
    );
}

const KIB: u64 = 1024;

impl Home {
    /// The room of `top` when a session may store `limit`, and the disk is not full.
    fn room(&self, top: &SessionId, limit: u64) -> Room {
        self.room_by(
            top,
            StorageConfig {
                session_limit: Some(limit),
                ..StorageConfig::default()
            },
        )
    }

    fn room_by(&self, top: &SessionId, config: StorageConfig) -> Room {
        let room = Room::new(self.store.clone(), self.kinds.clone(), config, top.clone());
        room.with_free(|| Some(u64::MAX))
    }
}

fn is_stopped(answer: &StorageRoom) -> bool {
    matches!(answer, StorageRoom::Stop(why) if why.contains("session.storage.session_limit"))
}

#[test]
fn an_open_session_under_its_limit_has_room() {
    let home = Home::new();
    let top = home.session(0);
    let _open = home.store.lock_now(&top).expect("open");
    assert_eq!(
        home.room(&top, 1 << 30).answer("checkpoints"),
        StorageRoom::Free
    );

    let none = StorageConfig {
        session_limit: None,
        ..StorageConfig::default()
    };
    let none = home.room_by(&top, none);
    assert_eq!(none.answer("checkpoints"), StorageRoom::Free);
}

#[test]
fn a_plugin_is_asked_to_drop_its_files_until_that_helps_no_more() {
    let home = Home::new();
    let top = home.session(0);
    let agent = home.agent(0, &top);
    let _open = home.store.lock_now(&top).expect("open");
    // Each of the two has about 190 KiB of extras.
    let room = home.room(&top, 280 * KIB);
    let StorageRoom::Trim(bytes) = room.answer("checkpoints") else {
        panic!("it is over the limit");
    };
    assert!(bytes > 60 * KIB && bytes < 200 * KIB, "{bytes}");

    // It dropped one of two, and is asked for more.
    fs::remove_file(home.dir(&top).join(CHECKPOINTS).join("a")).expect("a checkpoint");
    assert!(matches!(room.answer("checkpoints"), StorageRoom::Trim(_)));
    assert!(home.has(&agent, "outputs/bash-1.txt"), "its files go first");

    // It has nothing else to drop, so what the agent saved goes.
    assert_eq!(room.answer("checkpoints"), StorageRoom::Free);
    assert!(!home.has(&agent, "outputs/bash-1.txt"));
    assert!(home.has(&agent, "outputs/bash-2.txt"), "the note stays");
    assert!(home.has(&top, "outputs/bash-1.txt"), "its own output stays");
    assert!(home.has(&top, &format!("{CHECKPOINTS}/b")));
}

#[test]
fn a_session_that_has_nothing_left_to_drop_is_told_to_stop() {
    let home = Home::new();
    let top = home.session(0);
    let _open = home.store.lock_now(&top).expect("open");
    let room = home.room(&top, 100 * KIB);
    assert!(matches!(room.answer("checkpoints"), StorageRoom::Trim(_)));
    assert!(is_stopped(&room.answer("checkpoints")));
    // There can be something to drop by the next time.
    assert!(matches!(room.answer("checkpoints"), StorageRoom::Trim(_)));

    // One with nothing of its own is not asked to drop anything.
    assert!(is_stopped(&room.answer("another")));
}

#[test]
fn a_kind_that_may_not_be_trimmed_is_not_dropped_for_the_limit() {
    let home = Home::new();
    let top = home.session(0);
    let agent = home.agent(0, &top);
    let _open = home.store.lock_now(&top).expect("open");
    let config = StorageConfig {
        session_limit: Some(100 * KIB),
        trim: vec!["jobs".to_owned()],
        ..StorageConfig::default()
    };
    let room = home.room_by(&top, config);
    assert!(is_stopped(&room.answer("checkpoints")));
    assert!(!home.has(&agent, "jobs/1.log"));
    assert!(home.has(&agent, "outputs/bash-1.txt"));
}

#[test]
fn a_kept_session_drops_nothing_for_the_limit() {
    let home = Home::new();
    let top = home.session(0);
    let agent = home.agent(0, &top);
    keep(&home.store, &top, true).expect("kept");
    let _open = home.store.lock_now(&top).expect("open");
    let room = home.room(&top, 100 * KIB);
    assert!(is_stopped(&room.answer("checkpoints")));
    room.tidy();
    assert!(home.has(&agent, "outputs/bash-1.txt"));
}

#[test]
fn only_agents_that_have_ended_lose_what_they_saved() {
    let home = Home::new();
    let top = home.session(0);
    let working = home.agent(0, &top);
    let ended = home.agent(0, &top);
    let _open = home.store.lock_now(&top).expect("open");
    let _working = home.store.lock_now(&working).expect("open");
    let stranger = home.session(0);
    // The checkpoints alone would not make up for it.
    home.room(&top, 100 * KIB).tidy();
    assert!(home.has(&working, "outputs/bash-1.txt"));
    assert!(!home.has(&ended, "outputs/bash-1.txt"));
    assert!(home.has(&stranger, "outputs/bash-1.txt"));
}

#[test]
fn a_call_leaves_what_a_plugin_can_make_room_for() {
    let home = Home::new();
    let top = home.session(0);
    let agent = home.agent(0, &top);
    let _open = home.store.lock_now(&top).expect("open");
    home.room(&top, 360 * KIB).tidy();
    assert!(home.has(&agent, "outputs/bash-1.txt"));
}

#[test]
fn an_agent_that_starts_later_counts() {
    let home = Home::new();
    let top = home.session(0);
    let _open = home.store.lock_now(&top).expect("open");
    let room = home.room(&top, 250 * KIB);
    assert_eq!(room.answer("checkpoints"), StorageRoom::Free);
    room.joined(&home.agent(0, &top));
    assert!(matches!(room.answer("checkpoints"), StorageRoom::Trim(_)));
}

#[test]
fn nothing_more_is_written_while_the_disk_is_nearly_full() {
    let home = Home::new();
    let top = home.session(0);
    let free = std::sync::Arc::new(std::sync::atomic::AtomicU64::new((1 << 30) - 1));
    let left = std::sync::Arc::clone(&free);
    let room = home
        .room(&top, 1 << 40)
        .with_free(move || Some(left.load(std::sync::atomic::Ordering::Relaxed)));
    let why = "the disk has less than 1.0 GiB free";
    assert_eq!(room.full().as_deref(), Some(why));
    assert_eq!(
        room.answer("checkpoints"),
        StorageRoom::Stop(why.to_owned())
    );

    free.store(1 << 30, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(room.full(), None);
    assert_eq!(room.answer("checkpoints"), StorageRoom::Free);
}

#[test]
fn a_disk_that_cannot_be_measured_does_not_count_as_full() {
    let dir = tempfile::tempdir().expect("temp dir");
    assert_eq!(room::full(&dir.path().join("gone")), None);
}
