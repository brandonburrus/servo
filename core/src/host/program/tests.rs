use std::io::Write as _;
use std::os::unix::fs::symlink;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Barrier, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nix::fcntl::FlockArg;

use super::*;
use crate::host::closes_on_exec;

const VERSION: &str = "0.13.0";

/// How long a race is run: a bound that does not depend on how busy the machine is.
const RACE: Duration = Duration::from_millis(1500);

struct Home {
    dir: tempfile::TempDir,
    copies: ProgramCopies,
    /// The program as it was installed.
    program: PathBuf,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let installed = dir.path().join("bin");
        fs::create_dir(&installed).expect("create");
        let program = installed.join("servo");
        install(&program, "first build");
        let copies = ProgramCopies::new(&dir.path().join("home"));
        Self {
            dir,
            copies,
            program,
        }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("home/programs")
    }

    /// A copy of the program as it is, which counts as installed long ago.
    fn prepare(&self) -> ProgramCopy {
        self.try_prepare().expect("a copy")
    }

    fn try_prepare(&self) -> Result<ProgramCopy, ProgramError> {
        self.copies
            .prepare_by(&self.program, VERSION, copy_file, later)
    }

    fn locks(&self) -> PathBuf {
        self.dir.path().join("home/run/programs")
    }

    /// The file of the lock on the copy named `name`.
    fn lock(&self, name: &str) -> PathBuf {
        self.locks().join(format!("{name}.lock"))
    }

    /// The names of everything in the folder of the copies, sorted.
    fn names(&self) -> Vec<String> {
        listed(&self.folder())
    }

    /// Remove what nobody uses, after which neither a copy nor a lock is left.
    fn remove_everything(&self) {
        self.copies.remove_unused().expect("removed");
        assert_eq!(listed(&self.folder()), Vec::<String>::new());
        assert_eq!(listed(&self.locks()), Vec::<String>::new());
    }

    /// A folder named `name` among the copies, with a program in it.
    fn planted(&self, name: &str) -> PathBuf {
        let folder = self.folder().join(name);
        fs::create_dir_all(&folder).expect("create");
        install(&folder.join("servo"), "planted");
        folder
    }
}

/// The names of everything in the folder at `path`, sorted.
fn listed(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(path)
        .expect("list")
        .map(|entry| {
            let name = entry.expect("entry").file_name();
            name.into_string().expect("text")
        })
        .collect();
    names.sort();
    names
}

fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::copy(from, to).map(drop)
}

/// A time by which everything that a test does was done long ago.
fn later() -> SystemTime {
    SystemTime::now() + Duration::from_secs(3600)
}

/// When the file at `path` last changed.
fn changed(path: &Path) -> SystemTime {
    let there = fs::metadata(path).expect("it is there");
    let seconds = there.ctime().try_into().expect("after 1970");
    let nanos = there.ctime_nsec().try_into().expect("less than a second");
    UNIX_EPOCH + Duration::new(seconds, nanos)
}

/// Write a program over whatever is at `path`, in place.
fn install(path: &Path, content: &str) {
    fs::write(path, content).expect("write");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("set the mode");
}

/// Put a program in the place of the one at `path`, which may not be written to.
fn replace(path: &Path, content: &str) {
    fs::remove_file(path).expect("remove");
    install(path, content);
}

fn mode(path: &Path) -> u32 {
    let there = fs::symlink_metadata(path).expect("it is there");
    there.permissions().mode() & 0o777
}

fn content(copy: &ProgramCopy) -> String {
    fs::read_to_string(copy.path()).expect("the copy is there")
}

/// The name of the folder that `copy` is in.
fn name(copy: &ProgramCopy) -> String {
    let folder = copy.path().parent().expect("a folder");
    let name = folder.file_name().expect("a name");
    name.to_str().expect("text").to_owned()
}

#[test]
fn a_copy_is_the_program_under_its_own_name_in_a_folder_for_its_version() {
    let home = Home::new();

    let copy = home.prepare();

    assert_eq!(content(&copy), "first build");
    assert_eq!(mode(copy.path()), 0o500);
    let name = name(&copy);
    assert_eq!(copy.path(), home.folder().join(&name).join("servo"));
    let key = name.strip_prefix("0.13.0-").expect("the version first");
    assert!(key.len() == 16 && key.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(home.names(), [name.as_str()]);
    assert_eq!(mode(&home.folder()), 0o700);
    assert_eq!(listed(&home.locks()), [format!("{name}.lock")]);
    assert_eq!(mode(&home.locks()), 0o700);
    assert_eq!(mode(&home.lock(&name)), 0o600);
}

#[test]
fn a_program_is_copied_once_however_often_it_is_started() {
    let home = Home::new();
    let first = home.prepare();
    let mut copied = 0;
    let mut waits = 0;
    let count = |_: &Path, _: &Path| {
        copied += 1;
        Ok(())
    };
    let just_now = || {
        waits += 1;
        SystemTime::now()
    };

    let second = home
        .copies
        .prepare_by(&home.program, VERSION, count, just_now)
        .expect("the same copy");

    assert_eq!(second.path(), first.path());
    assert_eq!(copied, 0);
    assert_eq!(waits, 0, "how old the program is does not matter anymore");
}

#[test]
fn a_program_that_is_not_new_is_copied_at_once() {
    let home = Home::new();
    // An hour after the install, and with a clock that was set back since then.
    for now in [later(), UNIX_EPOCH + Duration::from_secs(1)] {
        let mut looks = 0;
        let clock = || {
            looks += 1;
            now
        };

        let copy = home
            .copies
            .prepare_by(&home.program, VERSION, copy_file, clock)
            .expect("a copy");

        assert_eq!(content(&copy), "first build");
        assert_eq!(looks, 1);
        drop(copy);
        home.copies.remove_unused().expect("removed");
    }
}

/// The program is the same at the look before a copy and at the one after it, and only how
/// short a time ago it changed says that there is more to come.
#[test]
fn an_update_that_is_halfway_and_quiet_is_waited_for() {
    let home = Home::new();
    let mut update = File::create(&home.program).expect("open");
    update.write_all(b"the first half, ").expect("write");
    let stopped = changed(&home.program);
    let mut looks = 0;
    let clock = || {
        looks += 1;
        match looks {
            1 => stopped,
            // It goes on just after the second look.
            2 => {
                update.write_all(b"the second half").expect("write");
                stopped
            }
            _ => SystemTime::now(),
        }
    };
    let mut copied = Vec::new();
    let copy = |from: &Path, to: &Path| {
        copied.push(fs::read_to_string(from)?);
        copy_file(from, to)
    };

    let whole = home
        .copies
        .prepare_by(&home.program, VERSION, copy, clock)
        .expect("a copy");

    assert_eq!(content(&whole), "the first half, the second half");
    assert_eq!(copied, ["the first half, the second half"]);
    assert_eq!(home.names(), [name(&whole)]);
}

#[test]
fn a_program_that_was_installed_just_now_can_be_started() {
    let home = Home::new();

    let copy = home
        .copies
        .prepare(&home.program, VERSION)
        .expect("a copy after a short wait");

    assert_eq!(content(&copy), "first build");
    let quiet = SystemTime::now().duration_since(changed(&home.program));
    assert!(quiet.expect("in the past") >= QUIET);
}

#[test]
fn a_program_counts_as_whole_when_its_last_change_is_no_longer_new() {
    let now = UNIX_EPOCH + Duration::new(1_000, 0);
    let ago = |millis: i64| {
        let at = 1_000_000 - millis;
        (at.div_euclid(1_000), at.rem_euclid(1_000) * 1_000_000)
    };
    let wait = |modified, changed| {
        let program = Identity {
            device: 1,
            inode: 2,
            size: 3,
            modified,
            changed,
        };
        program.wait(now).as_millis()
    };
    let old = ago(60_000);

    assert_eq!(wait(old, old), 0);
    assert_eq!(wait(old, ago(0)), 200);
    assert_eq!(wait(old, ago(150)), 50);
    assert_eq!(wait(old, ago(200)), 0);
    // Some file systems keep no time but the one of the content.
    assert_eq!(wait(ago(150), old), 50);
    assert_eq!(wait(ago(150), ago(30)), 170);
    // A time that is still to come does not keep anything from starting.
    assert_eq!(wait(ago(-1), ago(-60_000)), 0);
    assert_eq!(wait(ago(-1), ago(150)), 50);
    // Before every clock, and one that no clock gets to.
    assert_eq!(wait((-1, 0), (i64::MIN, 0)), 0);
    assert_eq!(wait((i64::MAX, 999_999_999), (0, i64::MAX)), 0);
}

#[test]
fn a_program_replaced_by_a_rename_leaves_the_copy_in_use_and_gets_its_own() {
    let home = Home::new();
    let old = home.prepare();
    let update = home.program.with_extension("new");
    install(&update, "other build");
    fs::rename(&update, &home.program).expect("replace");

    let new = home.prepare();

    assert_eq!(content(&old), "first build");
    assert_eq!(content(&new), "other build");
    assert_ne!(old.path(), new.path());
}

#[test]
fn a_program_overwritten_in_place_leaves_the_copy_in_use_and_gets_its_own() {
    let home = Home::new();
    let old = home.prepare();
    let installed = fs::metadata(&home.program).expect("metadata");
    // As long, and as old, as the one before: an installer can keep the time of a file.
    install(&home.program, "other build");
    let program = File::options()
        .write(true)
        .open(&home.program)
        .expect("open");
    program
        .set_modified(installed.modified().expect("a time"))
        .expect("set the time");

    let new = home.prepare();

    assert_eq!(content(&old), "first build");
    assert_eq!(content(&new), "other build");
    assert_ne!(old.path(), new.path());
}

#[test]
fn a_program_that_changes_while_it_is_copied_is_copied_again() {
    let home = Home::new();
    let mut copied = 0;

    let update = |from: &Path, to: &Path| {
        copy_file(from, to)?;
        copied += 1;
        if copied == 1 {
            install(from, "the build that came in the middle");
        }
        Ok(())
    };

    let copy = home
        .copies
        .prepare_by(&home.program, VERSION, update, later)
        .expect("a copy");

    assert_eq!(content(&copy), "the build that came in the middle");
    assert_eq!(copied, 2);
    assert_eq!(home.names(), [name(&copy)], "the half copy is gone");
}

#[test]
fn a_program_that_never_stops_changing_is_given_up_on() {
    let home = Home::new();
    let started = Instant::now();
    let mut builds = 0;
    let update = |from: &Path, to: &Path| {
        copy_file(from, to)?;
        builds += 1;
        install(from, &format!("build {builds}"));
        Ok(())
    };

    let refused = home
        .copies
        .prepare_by(&home.program, VERSION, update, SystemTime::now)
        .expect_err("it is never whole");

    // An update that takes a while is worth the wait.
    assert!(started.elapsed() >= PATIENCE, "{:?}", started.elapsed());
    // And not without end: each build has its 200 ms, so a slow machine sees fewer.
    assert!(builds <= 20, "{builds} builds");
    assert!(
        matches!(&refused, ProgramError::Changing(path) if *path == home.program),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "{} is being replaced; try again when that is done",
            home.program.display()
        )
    );
    assert!(home.names().is_empty(), "{:?}", home.names());
}

#[test]
fn a_copy_that_fails_leaves_nothing_behind() {
    let home = Home::new();

    let fail = |_: &Path, to: &Path| {
        fs::write(to, "half of")?;
        Err(io::ErrorKind::StorageFull.into())
    };

    let refused = home
        .copies
        .prepare_by(&home.program, VERSION, fail, later)
        .expect_err("the disk is full");

    assert!(
        matches!(&refused, ProgramError::Io { source, .. } if source.kind() == io::ErrorKind::StorageFull),
        "{refused:?}"
    );
    assert!(home.names().is_empty(), "{:?}", home.names());
    assert_eq!(content(&home.prepare()), "first build");
}

#[test]
fn a_program_that_is_not_there_is_an_error_that_names_it() {
    let home = Home::new();
    let missing = home.dir.path().join("bin/other");

    let refused = home
        .copies
        .prepare(&missing, VERSION)
        .expect_err("nothing to copy");

    let ProgramError::Io { path, source } = &refused else {
        panic!("{refused:?}");
    };
    assert_eq!(*path, missing);
    assert_eq!(source.kind(), io::ErrorKind::NotFound);
    assert_eq!(
        refused.to_string(),
        format!("{}: {source}", missing.display())
    );
    assert!(std::error::Error::source(&refused).is_some());
}

#[test]
fn a_folder_is_no_program() {
    let home = Home::new();
    let folder = home.dir.path().join("bin");

    let refused = home.copies.prepare(&folder, VERSION);

    assert!(
        matches!(refused, Err(ProgramError::Io { .. })),
        "{refused:?}"
    );
    assert!(home.names().is_empty(), "{:?}", home.names());
}

#[test]
fn a_version_that_would_lead_elsewhere_is_refused() {
    let home = Home::new();
    for version in ["", "..", ".hidden", "../0.13.0", "0.13.0/x", "0.13 0"] {
        let refused = home
            .copies
            .prepare(&home.program, version)
            .expect_err("refused");

        assert!(
            matches!(&refused, ProgramError::InvalidVersion(named) if named == version),
            "{refused:?}"
        );
        assert_eq!(refused.to_string(), format!("{version:?} is not a version"));
        assert!(std::error::Error::source(&refused).is_none());
    }
    assert!(!home.folder().exists());
}

#[test]
fn a_version_with_every_part_a_version_can_have_names_a_folder() {
    let home = Home::new();

    let copy = home
        .copies
        .prepare(&home.program, "1.0.0-rc.1+build-5")
        .expect("a copy");
    assert!(name(&copy).starts_with("1.0.0-rc.1+build-5-"));

    drop(copy);
    home.copies.remove_unused().expect("removed");
    assert!(home.names().is_empty(), "{:?}", home.names());
}

#[test]
fn a_process_that_runs_from_a_copy_gets_that_same_copy() {
    let home = Home::new();
    let started = home.prepare();
    // What a session puts on the search path is a link to the copy.
    let shim = home.dir.path().join("job");
    symlink(started.path(), &shim).expect("link");

    let own = home
        .copies
        .prepare(started.path(), "9.9.9")
        .expect("its own");
    let shimmed = home.copies.prepare(&shim, VERSION).expect("its own");

    assert_eq!(own.path(), started.path());
    assert_eq!(shimmed.path(), started.path());
    assert_eq!(home.names(), [name(&started)]);
    // It keeps the copy by itself, once the process that started it is gone.
    drop((started, shimmed));
    home.copies.remove_unused().expect("removed");
    assert_eq!(content(&own), "first build");
}

#[test]
fn a_program_among_the_copies_that_is_none_is_copied_as_any_other() {
    let home = Home::new();
    drop(home.prepare());
    let stray = home.folder().join("servo");
    install(&stray, "put there by hand");
    let deeper = home.planted("tools/0.13.0-0123456789abcdef").join("servo");

    for program in [stray, deeper] {
        let copy = home.copies.prepare(&program, VERSION).expect("a copy");

        assert_ne!(copy.path(), program);
        assert_eq!(copy.path(), home.folder().join(name(&copy)).join("servo"));
    }
}

#[test]
fn a_program_reached_through_a_link_is_copied_as_what_the_link_leads_to() {
    let home = Home::new();
    let link = home.dir.path().join("s");
    symlink(&home.program, &link).expect("link");

    let copy = home.copies.prepare(&link, VERSION).expect("a copy");

    assert_eq!(copy.path(), home.prepare().path());
    assert_eq!(copy.path().file_name(), home.program.file_name());
    assert!(fs::symlink_metadata(copy.path()).expect("there").is_file());
}

#[test]
fn two_names_for_one_program_have_a_copy_each() {
    let home = Home::new();
    let other = home.program.with_file_name("servo-nightly");
    fs::hard_link(&home.program, &other).expect("link");

    let first = home.prepare();
    let second = home.copies.prepare(&other, VERSION).expect("a copy");

    assert_eq!(first.path().file_name(), home.program.file_name());
    assert_eq!(second.path().file_name(), other.file_name());
}

#[test]
fn copies_nobody_holds_are_removed_and_the_others_kept() {
    let home = Home::new();
    let unused = home.prepare();
    install(&home.program, "the second build");
    let used = home.prepare();
    let used_twice = home.prepare();
    drop((unused, used_twice));

    home.copies.remove_unused().expect("removed");

    assert_eq!(home.names(), [name(&used)]);
    assert_eq!(listed(&home.locks()), [format!("{}.lock", name(&used))]);
    assert_eq!(content(&used), "the second build");
    drop(used);
    home.remove_everything();
}

/// Take the lock on what is at `path` through a descriptor that can only read it, as a
/// sandboxed command can.
fn locked(path: &Path) -> Flock<File> {
    let file = File::open(path).expect("open");
    Flock::lock(file, FlockArg::LockExclusiveNonblock).expect("lock")
}

#[test]
fn a_command_that_locks_what_it_can_read_keeps_no_program_from_starting() {
    let home = Home::new();
    let program = home.prepare().path().to_path_buf();
    let folder = program.parent().expect("a folder");
    let _locks = [&home.folder(), folder, &program].map(locked);
    let (tell, told) = mpsc::channel();

    thread::spawn(move || tell.send(content(&home.prepare())));

    // Not for as long as the locks are there, which would be for good.
    let started = told.recv_timeout(Duration::from_secs(20));
    assert_eq!(started.as_deref(), Ok("first build"));
}

#[test]
fn a_command_that_locks_what_it_can_read_keeps_no_copy_from_being_removed() {
    let home = Home::new();
    let program = home.prepare().path().to_path_buf();
    let folder = program.parent().expect("a folder");
    let _locks = [&home.folder(), folder, &program].map(locked);

    home.copies.remove_unused().expect("removed");

    assert!(home.names().is_empty(), "{:?}", home.names());
}

/// A command can outlive the process that started it, and would keep the copy forever.
#[test]
fn no_program_that_a_process_starts_gets_hold_of_its_copy() {
    let home = Home::new();

    let made = home.prepare();
    let found = home.prepare();

    assert!(closes_on_exec(&made._lock));
    assert!(closes_on_exec(&found._lock));
}

#[test]
fn a_home_without_copies_has_nothing_to_remove() {
    let home = Home::new();

    home.copies.remove_unused().expect("nothing to do");

    assert!(!home.dir.path().join("home").exists());
}

#[test]
fn only_what_is_named_as_a_copy_is_removed() {
    let home = Home::new();
    let elsewhere = home.dir.path().join("elsewhere");
    fs::create_dir(&elsewhere).expect("create");
    fs::write(elsewhere.join("servo"), "not ours").expect("write");
    let mut kept = vec![
        "0.13.0",
        "0.13.0-0123456789abcde",
        "0.13.0-0123456789ABCDEF",
        "-0123456789abcdef",
        "notes-0123456789abcdef0",
        ".0.13.0-0123456789abcdef.x.1.tmp",
        ".notes.77.1.tmp",
    ];
    for name in &kept {
        home.planted(name);
    }
    home.planted("0.12.0-0123456789abcdef");
    home.planted(".0.12.0-0123456789abcdef.77.1.tmp");
    // The names of a copy and of a leftover, for things that this never makes.
    for name in [
        "0.13.0-1111111111111111",
        ".0.13.0-1111111111111111.77.1.tmp",
    ] {
        symlink(&elsewhere, home.folder().join(name)).expect("link");
        kept.push(name);
    }
    fs::write(home.folder().join("0.13.0-2222222222222222"), "").expect("write");
    kept.push("0.13.0-2222222222222222");

    home.copies.remove_unused().expect("removed");

    kept.sort_unstable();
    assert_eq!(home.names(), kept);
    assert_eq!(
        fs::read_to_string(elsewhere.join("servo")).expect("untouched"),
        "not ours"
    );
}

#[test]
fn a_copy_that_cannot_be_removed_does_not_keep_the_others() {
    let home = Home::new();
    let stuck = home.planted("0.11.0-0123456789abcdef");
    home.planted("0.12.0-0123456789abcdef");
    // Nobody may look into it, so whether it is in use cannot be told.
    fs::set_permissions(&stuck, fs::Permissions::from_mode(0o000)).expect("close it");
    if File::open(&stuck).is_ok() {
        return; // Root may look into everything.
    }

    let refused = home.copies.remove_unused().expect_err("one is left");

    let left = home.names();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(temp_target(&left[0]), Some("0.11.0-0123456789abcdef"));
    let aside = home.folder().join(&left[0]);
    assert!(
        matches!(&refused, ProgramError::Io { path, .. } if *path == aside),
        "{refused:?}"
    );
    // It is tried again every time.
    fs::set_permissions(&aside, fs::Permissions::from_mode(0o700)).expect("open it");
    home.remove_everything();
}

#[test]
fn a_copy_that_is_being_made_is_not_taken_for_a_leftover() {
    let home = Home::new();
    let clear = |from: &Path, to: &Path| {
        home.copies.remove_unused().expect("removed");
        copy_file(from, to)
    };

    let copy = home
        .copies
        .prepare_by(&home.program, VERSION, clear, later)
        .expect("a copy");

    assert_eq!(content(&copy), "first build");
}

#[test]
fn a_name_that_a_crashed_process_with_the_same_number_used_is_passed_over() {
    let home = Home::new();
    // Which name comes first depends on the program, so it is asked for and planted.
    let first = name(&home.prepare());
    home.copies.remove_unused().expect("removed");
    for serial in 0..8 {
        home.planted(&format!(".{first}.{}.{serial}.tmp", std::process::id()));
    }

    let copy = home.prepare();

    assert_eq!(content(&copy), "first build");
    assert_eq!(name(&copy), first);
}

/// It is moved aside before it is removed, under a name that can be in use as well.
#[test]
fn a_damaged_copy_is_replaced_past_the_names_that_a_crashed_process_used() {
    let home = Home::new();
    let copy = home.prepare();
    let first = name(&copy);
    replace(copy.path(), "first");
    drop(copy);
    for serial in 0..8 {
        home.planted(&format!(".{first}.{}.{serial}.tmp", std::process::id()));
    }

    let copy = home.prepare();

    assert_eq!(content(&copy), "first build");
    assert_eq!(name(&copy), first);
}

#[test]
fn a_link_in_place_of_a_copy_or_of_their_folder_is_not_used() {
    let home = Home::new();
    let copy = home.prepare();
    let folder = home.folder().join(name(&copy));
    let elsewhere = home.dir.path().join("elsewhere");
    drop(copy);
    fs::rename(&folder, &elsewhere).expect("move");
    symlink(&elsewhere, &folder).expect("link");

    let refused = home.copies.prepare(&home.program, VERSION);
    assert!(
        matches!(&refused, Err(ProgramError::Io { path, .. }) if *path == folder),
        "{refused:?}"
    );

    let moved = home.dir.path().join("moved");
    fs::rename(home.folder(), &moved).expect("move");
    fs::create_dir(moved.join("0.12.0-0123456789abcdef")).expect("create");
    symlink(&moved, home.folder()).expect("link");

    let refused = home.copies.prepare(&home.program, VERSION);
    assert!(
        matches!(&refused, Err(ProgramError::Io { path, .. }) if *path == home.folder()),
        "{refused:?}"
    );
    home.copies.remove_unused().expect("nothing of its own");
    assert!(moved.join("0.12.0-0123456789abcdef").exists());
}

#[test]
fn a_link_in_place_of_the_folder_of_the_locks_is_not_used() {
    let home = Home::new();
    let copy = name(&home.prepare());
    let elsewhere = home.dir.path().join("elsewhere");
    fs::rename(home.locks(), &elsewhere).expect("move");
    symlink(&elsewhere, home.locks()).expect("link");

    // A lock there would keep out nobody who looks for it elsewhere.
    let refused = [home.try_prepare().map(|_| ()), home.copies.remove_unused()];

    for refused in refused {
        assert!(
            matches!(&refused, Err(ProgramError::Io { path, .. }) if *path == home.locks()),
            "{refused:?}"
        );
    }
    assert_eq!(home.names(), [copy.as_str()]);
    assert_eq!(listed(&elsewhere), [format!("{copy}.lock")]);
}

/// What can happen to a copy: a power cut can also leave one that is short or empty.
const DAMAGES: [fn(&Path); 4] = [
    |program| {
        fs::remove_file(program).expect("remove");
        fs::write(program.with_file_name("stray"), "").expect("write");
    },
    |program| replace(program, "first"),
    |program| replace(program, ""),
    |program| replace(program, "first build, and more"),
];

#[test]
fn a_copy_that_is_not_the_whole_program_is_made_again() {
    let home = Home::new();
    for damage in DAMAGES {
        let copy = home.prepare();
        damage(copy.path());

        // Not from under a process that says it uses it.
        let refused = home.try_prepare().expect_err("it is in use");
        assert!(
            matches!(&refused, ProgramError::Io { path, .. } if path == copy.path()),
            "{refused:?}"
        );
        assert_eq!(
            refused.to_string(),
            format!(
                "{}: this copy is incomplete, and another process uses it; end that process \
                 and try again",
                copy.path().display()
            )
        );

        drop(copy);
        assert_eq!(content(&home.prepare()), "first build");
        assert_eq!(home.names().len(), 1);
    }
}

#[test]
fn starters_that_come_together_share_one_copy() {
    const STARTERS: usize = 4;
    // None there yet, and one there that each of them finds damaged.
    let befores = [None].into_iter().chain(DAMAGES.map(Some));
    for before in befores.cycle().take(50) {
        let home = Home::new();
        if let Some(damage) = before {
            damage(home.prepare().path());
        }
        let start = Barrier::new(STARTERS);

        let copies: Vec<ProgramCopy> = thread::scope(|scope| {
            let starters: Vec<_> = (0..STARTERS)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        home.prepare()
                    })
                })
                .collect();
            starters
                .into_iter()
                .map(|starter| starter.join().expect("every start has a copy"))
                .collect()
        });

        for copy in &copies {
            assert_eq!(copy.path(), copies[0].path());
            assert_eq!(content(copy), "first build");
        }
        assert_eq!(home.names(), [name(&copies[0])]);
    }
}

#[test]
fn a_starter_never_gets_a_copy_that_is_being_removed() {
    const STARTERS: usize = 3;
    const REMOVERS: usize = 2;
    let home = Home::new();
    let start = Barrier::new(STARTERS + REMOVERS);
    let starting = AtomicU32::new(STARTERS as u32);

    let starts: u32 = thread::scope(|scope| {
        let starters: Vec<_> = (0..STARTERS)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    let end = Instant::now() + RACE;
                    let mut starts = 0;
                    while Instant::now() < end {
                        let copy = home.copies.prepare(&home.program, VERSION);
                        let whole = copy.map(|copy| {
                            thread::yield_now();
                            fs::read_to_string(copy.path())
                        });
                        if !matches!(&whole, Ok(Ok(content)) if content == "first build") {
                            starting.fetch_sub(1, Ordering::Relaxed);
                            panic!("{whole:?}");
                        }
                        starts += 1;
                    }
                    starting.fetch_sub(1, Ordering::Relaxed);
                    starts
                })
            })
            .collect();
        for _ in 0..REMOVERS {
            scope.spawn(|| {
                start.wait();
                while starting.load(Ordering::Relaxed) > 0 {
                    home.copies.remove_unused().expect("removed");
                }
            });
        }
        starters
            .into_iter()
            .map(|starter| starter.join().expect("every start had its copy"))
            .sum()
    });

    assert!(starts > 0);
    home.remove_everything();
}

/// One lock stands for a copy and for all that has a temporary name of it, so nobody can
/// tell a leftover from a copy that is just being made for as long as another one is used.
#[test]
fn what_a_crash_left_beside_a_copy_in_use_goes_with_that_copy() {
    let home = Home::new();
    let copy = home.prepare();
    let leftover = home.planted(&format!(".{}.77.1.tmp", name(&copy)));
    let other = home.planted(".0.12.0-0123456789abcdef.77.1.tmp");

    home.copies.remove_unused().expect("removed");
    assert!(leftover.exists() && !other.exists());

    drop(copy);
    home.remove_everything();
}

/// What can be there when a process ended between two steps of a start or of a removal: a
/// lock, a copy, and the content of a folder with a temporary name of it.
const LEFT_BY_A_CRASH: [(bool, bool, Option<&str>); 8] = [
    // A start: after the lock, the folder, half of the program, and the rename.
    (true, false, None),
    (true, false, Some("")),
    (true, false, Some("first")),
    (true, true, None),
    // A removal: while the program and the folder go. After that it is the lock alone.
    (true, false, Some("first build")),
    // A damaged copy that was made again, by one start after another crashed.
    (true, true, Some("first")),
    // Somebody removed the runtime folder besides.
    (false, true, None),
    (false, false, Some("first")),
];

#[test]
fn whatever_step_a_process_ends_at_the_next_one_can_start_and_can_clear_up() {
    for (has_lock, has_copy, leftover) in LEFT_BY_A_CRASH {
        for starts_first in [true, false] {
            let home = Home::new();
            let copy = name(&home.prepare());
            if !has_copy {
                home.remove_everything();
            }
            if has_lock {
                fs::write(home.lock(&copy), "").expect("write");
            } else {
                fs::remove_dir_all(home.dir.path().join("home/run")).expect("remove");
            }
            if let Some(content) = leftover {
                let folder = home.folder().join(format!(".{copy}.77.1.tmp"));
                fs::create_dir(&folder).expect("create");
                if !content.is_empty() {
                    install(&folder.join("servo"), content);
                }
            }

            if starts_first {
                assert_eq!(content(&home.prepare()), "first build");
            }
            home.remove_everything();
            assert_eq!(content(&home.prepare()), "first build");
        }
    }
}

/// A process opens the lock's file and locks it in two steps, and a removal can come
/// between the two.
#[test]
fn a_lock_whose_file_a_removal_took_away_keeps_nobody_out_and_counts_for_nothing() {
    let home = Home::new();
    let path = home.lock(&name(&home.prepare()));
    let [first, second] = [0, 1].map(|_| File::open(&path).expect("open"));
    let try_lock = |file| lock_at(file, &path, FlockArg::LockSharedNonblock).expect("a look");

    home.remove_everything();
    assert!(try_lock(first).is_none(), "there is none");

    let _copy = home.prepare();
    assert!(try_lock(second).is_none(), "there is another one");
}

#[test]
fn a_start_waits_for_a_removal_that_is_not_done() {
    let home = Home::new();
    let path = home.lock(&name(&home.prepare()));
    let removing = locked(&path);

    let copy = thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(300));
            drop(removing);
        });
        home.prepare()
    });

    assert_eq!(content(&copy), "first build");
}

#[test]
fn a_start_does_not_wait_without_end_for_a_process_that_was_stopped_in_a_removal() {
    let home = Home::new();
    let path = home.lock(&name(&home.prepare()));
    let _stopped = locked(&path);
    let started = Instant::now();

    let refused = home.try_prepare().expect_err("given up");

    let waited = started.elapsed();
    assert!(waited >= PATIENCE && waited < PATIENCE * 5, "{waited:?}");
    assert_eq!(
        refused.to_string(),
        format!(
            "{}: another process does not let go of this lock; end that process and try again",
            path.display()
        )
    );
    // Nor does it keep other copies, or this one from being looked at.
    home.planted("0.12.0-0123456789abcdef");
    home.copies.remove_unused().expect("the others are removed");
    assert_eq!(home.names().len(), 1);
}
