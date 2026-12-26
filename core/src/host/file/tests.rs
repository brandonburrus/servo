use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use nix::fcntl::FlockArg;

use super::*;
use crate::host::record::tests::record;
use crate::host::{HostState, NewsKind, closes_on_exec};

struct Home {
    dir: tempfile::TempDir,
    files: HostFiles,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let files = HostFiles::new(dir.path());
        Self { dir, files }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("run/hosts")
    }

    fn path(&self, session: &str) -> PathBuf {
        self.folder().join(format!("{session}.json"))
    }

    fn find(&self, session: &str) -> Option<HostRecord> {
        self.files.find(&SessionId::from(session)).expect("a look")
    }

    /// The names of everything in the folder, sorted.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.folder())
            .expect("list")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .into_string()
                    .expect("text")
            })
            .collect();
        names.sort();
        names
    }

    /// Make the folder of the host files as a host does.
    fn make_folder(&self) {
        crate::store::create_dir_private(&self.folder()).expect("folder");
    }

    /// The folder of the sockets.
    fn sockets(&self) -> PathBuf {
        socket::socket_dir_from(Some(self.dir.path().as_os_str()), None)
    }

    /// A socket named `name`, as the process that had it leaves it when it is killed.
    fn socket(&self, name: &str) -> PathBuf {
        crate::store::create_dir_private(&self.sockets()).expect("folder");
        let socket = self.sockets().join(name);
        drop(UnixListener::bind(&socket).expect("bound"));
        socket
    }

    /// The host of `session`, listening at a socket named `name`.
    fn host_at(&self, session: &str, name: &str) -> (HostRecord, HostFile) {
        let host = HostRecord {
            socket: self.socket(name),
            ..record(session)
        };
        let file = self.files.publish(&host).expect("published");
        (host, file)
    }

    /// A file named `name` with `content` in it, locked as a running host's is.
    fn held(&self, name: &str, content: &str) -> Flock<File> {
        self.make_folder();
        let mut file = File::create(self.folder().join(name)).expect("create");
        file.write_all(content.as_bytes()).expect("write");
        Flock::lock(file, FlockArg::LockExclusiveNonblock).expect("lock")
    }
}

fn mode(path: &Path) -> u32 {
    let there = fs::symlink_metadata(path).expect("it is there");
    there.permissions().mode() & 0o777
}

#[test]
fn a_published_host_is_found_as_it_described_itself() {
    let home = Home::new();
    let host = HostRecord {
        state: HostState::Working,
        line: Some("Building the docs".to_owned()),
        ..record("01JF")
    };

    let _file = home.files.publish(&host).expect("published");

    assert_eq!(home.find("01JF"), Some(host));
    assert_eq!(home.names(), ["01JF.json"]);
}

#[test]
fn a_host_file_and_its_folder_are_the_owners_alone() {
    let home = Home::new();

    let mut file = home.files.publish(&record("01JF")).expect("published");
    assert_eq!(mode(&home.path("01JF")), 0o600);

    file.update(&record("01JF")).expect("updated");
    assert_eq!(mode(&home.path("01JF")), 0o600);
    assert_eq!(mode(&home.folder()), 0o700);
}

#[test]
fn a_session_without_a_host_file_has_no_host() {
    let home = Home::new();
    assert_eq!(home.find("01JF"), None, "nothing was ever published");

    let _other = home.files.publish(&record("01JG")).expect("published");
    assert_eq!(home.find("01JF"), None);
}

#[test]
fn an_id_that_is_no_plain_name_reaches_no_file() {
    let home = Home::new();
    for id in ["", ".", "..", ".hidden", "a/b", "../01JF", "a.b", "a\0b"] {
        let session = SessionId::from(id);

        let looked = home.files.find(&session);
        let published = home.files.publish(&record(id)).map(|_| ());

        assert!(matches!(&looked, Err(HostError::InvalidId(named)) if *named == session));
        assert!(matches!(&published, Err(HostError::InvalidId(named)) if *named == session));
    }
    assert!(!home.folder().exists());
}

#[test]
fn a_host_that_crashed_is_not_running_and_leaves_its_file() {
    let home = Home::new();
    let file = home.files.publish(&record("01JF")).expect("published");

    drop(file);

    assert_eq!(home.find("01JF"), None);
    assert_eq!(home.names(), ["01JF.json"], "a look removes nothing");
}

#[test]
fn an_update_takes_the_place_of_what_was_said_before() {
    let home = Home::new();
    let mut file = home.files.publish(&record("01JF")).expect("published");
    let asking = HostRecord {
        state: HostState::NeedsYou,
        news: Some(crate::host::HostNews {
            at: "2026-12-24T16:20:11Z".to_owned(),
            kind: NewsKind::NeedsYou,
            line: "Needs you: permission".to_owned(),
        }),
        ..record("01JF")
    };

    file.update(&asking).expect("updated");

    assert_eq!(home.find("01JF"), Some(asking));
    assert_eq!(home.names(), ["01JF.json"]);
    drop(file);
    assert_eq!(home.find("01JF"), None, "the lock went with the host");
}

/// A command can outlive the host that started it. With the lock in its hands, the host
/// would go on to look alive.
#[test]
fn no_program_that_a_host_starts_gets_hold_of_its_file() {
    let home = Home::new();
    let temp = durable::open_new(&home.dir.path().join("temporary")).expect("open");
    assert!(closes_on_exec(&temp), "from the moment it is opened");

    let mut file = home.files.publish(&record("01JF")).expect("published");
    assert!(closes_on_exec(&file.lock));

    file.update(&record("01JF")).expect("updated");
    assert!(closes_on_exec(&file.lock), "an update makes another file");
}

#[test]
fn an_update_that_fails_leaves_the_host_as_it_was() {
    let home = Home::new();
    let mut file = home.files.publish(&record("01JF")).expect("published");
    // A folder cannot be replaced by a file, whoever runs this.
    fs::remove_file(home.path("01JF")).expect("remove");
    fs::create_dir(home.path("01JF")).expect("a folder in its place");

    let refused = file.update(&record("01JF"));

    assert!(matches!(refused, Err(HostError::Io { .. })), "{refused:?}");
    assert_eq!(home.names(), ["01JF.json"], "no temporary file is left");
    fs::remove_dir(home.path("01JF")).expect("remove");
    file.update(&record("01JF")).expect("it can go on");
    assert_eq!(home.find("01JF"), Some(record("01JF")));
}

#[test]
fn an_update_cannot_speak_for_another_session() {
    let home = Home::new();
    let mut file = home.files.publish(&record("01JF")).expect("published");

    let refused = file.update(&record("01JG"));

    assert!(
        matches!(&refused, Err(HostError::OtherSession { session, .. }) if session.as_str() == "01JG"),
        "{refused:?}"
    );
    assert_eq!(home.find("01JF"), Some(record("01JF")));
    assert_eq!(home.names(), ["01JF.json"]);
}

#[test]
fn a_host_that_removes_its_file_is_gone_without_a_trace() {
    let home = Home::new();
    let file = home.files.publish(&record("01JF")).expect("published");

    file.remove().expect("removed");

    assert_eq!(home.find("01JF"), None);
    assert!(home.names().is_empty());
}

#[test]
fn the_next_host_replaces_the_file_of_one_that_crashed() {
    let home = Home::new();
    drop(home.files.publish(&record("01JF")).expect("published"));
    let next = HostRecord {
        pid: 5,
        ..record("01JF")
    };

    let _file = home.files.publish(&next).expect("published again");

    assert_eq!(home.find("01JF"), Some(next));
    assert_eq!(home.names(), ["01JF.json"]);
}

/// The kernel frees the locks of a process that dies one after another, so the session's
/// can be free, and taken by the next host, a moment before the one on its file.
#[test]
fn a_host_can_publish_while_the_last_one_is_still_going() {
    let home = Home::new();
    let last = home.files.publish(&record("01JF")).expect("published");
    let next = HostRecord {
        pid: 5,
        ..record("01JF")
    };

    let _file = home.files.publish(&next).expect("published over it");

    // Neither the end of the last one nor its goodbye takes the file of the next.
    last.remove().expect("nothing of its own is left to remove");
    assert_eq!(home.find("01JF"), Some(next));
}

#[test]
fn a_removal_is_no_error_when_the_file_is_gone_already() {
    let home = Home::new();
    let file = home.files.publish(&record("01JF")).expect("published");
    fs::remove_file(home.path("01JF")).expect("remove");

    file.remove().expect("there is nothing to do");
}

#[test]
fn a_running_host_that_cannot_be_understood_is_not_taken_for_none() {
    let home = Home::new();
    let _bad = home.held("01JA.json", "{\"schema\":1");
    let _newer = home.held("01JB.json", r#"{"schema":7,"session":7}"#);
    let other = String::from_utf8(record("01JF").encode().expect("encodes")).expect("text");
    let _other = home.held("01JC.json", &other);

    let bad = home.files.find(&SessionId::from("01JA"));
    let newer = home.files.find(&SessionId::from("01JB"));
    let other = home.files.find(&SessionId::from("01JC"));

    assert!(
        matches!(&bad, Err(HostError::Unreadable { path, .. }) if *path == home.path("01JA")),
        "{bad:?}"
    );
    assert!(
        matches!(&newer, Err(HostError::Newer { path, schema: 7 }) if *path == home.path("01JB")),
        "{newer:?}"
    );
    assert!(
        matches!(&other, Err(HostError::OtherSession { path, session })
            if *path == home.path("01JC") && session.as_str() == "01JF"),
        "{other:?}"
    );
}

#[test]
fn a_host_file_that_may_not_be_opened_is_not_taken_for_none() {
    let home = Home::new();
    let _file = home.files.publish(&record("01JF")).expect("published");
    let closed = fs::Permissions::from_mode(0o000);
    fs::set_permissions(home.path("01JF"), closed).expect("close it");
    if File::open(home.path("01JF")).is_ok() {
        return; // Root may open everything.
    }

    let looked = home.files.find(&SessionId::from("01JF"));

    assert!(
        matches!(&looked, Err(HostError::Io { path, .. }) if *path == home.path("01JF")),
        "{looked:?}"
    );
}

#[test]
fn a_file_nobody_holds_is_no_host_whatever_it_says() {
    let home = Home::new();
    home.make_folder();
    fs::create_dir(home.path("01JC")).expect("a folder in place of one");
    assert_eq!(home.find("01JC"), None);
    drop(home.held("01JA.json", "{\"schema\":1"));
    drop(home.held("01JB.json", r#"{"schema":7,"session":7}"#));

    assert_eq!(home.find("01JA"), None);
    assert_eq!(home.find("01JB"), None);
}

#[test]
fn a_link_in_place_of_a_host_file_is_not_followed() {
    let home = Home::new();
    let text = String::from_utf8(record("01JF").encode().expect("encodes")).expect("text");
    let _held = home.held("elsewhere", &text);
    symlink(home.folder().join("elsewhere"), home.path("01JF")).expect("link");

    assert_eq!(home.find("01JF"), None);

    // The next host of the session puts its own file there, not where the link leads.
    let _file = home.files.publish(&record("01JF")).expect("published");
    assert!(
        fs::symlink_metadata(home.path("01JF"))
            .expect("there")
            .is_file()
    );
    assert_eq!(home.find("01JF"), Some(record("01JF")));
}

#[test]
fn a_link_in_place_of_the_folder_is_refused() {
    let home = Home::new();
    let elsewhere = home.dir.path().join("elsewhere");
    fs::create_dir(&elsewhere).expect("create");
    // Named as a leftover, but not in a folder of this home.
    let theirs = elsewhere.join(".01JA.json.77.0.tmp");
    fs::write(&theirs, "").expect("write");
    fs::create_dir(home.dir.path().join("run")).expect("create");
    symlink(&elsewhere, home.folder()).expect("link");

    let refused = home.files.publish(&record("01JF"));

    assert!(matches!(&refused, Err(HostError::Io { path, .. }) if *path == home.folder()));
    assert!(theirs.exists());
    assert_eq!(fs::read_dir(&elsewhere).expect("list").count(), 1);
}

/// What `find` and `list` say of a folder that `why` is wrong with.
fn assert_looks_refused(home: &Home, why: &str) {
    let found = home.files.find(&SessionId::from("01JF"));
    let listed = home.files.list();

    for refused in [found.map(|_| ()), listed.map(|_| ())] {
        let error = refused.expect_err(why);
        assert!(
            matches!(&error, HostError::Io { path, .. } if *path == home.folder()),
            "{error:?}"
        );
        assert!(error.to_string().contains(why), "{error}");
    }
}

/// Somebody else could have put the files there that a look finds.
#[test]
fn a_folder_that_others_can_reach_is_not_looked_into() {
    let home = Home::new();
    let _file = home.files.publish(&record("01JF")).expect("published");

    for mode in [0o770, 0o707, 0o755, 0o701] {
        fs::set_permissions(home.folder(), fs::Permissions::from_mode(mode)).expect("open it");
        assert_looks_refused(&home, &format!("{mode:o}"));
    }

    // The next host closes it again.
    let _other = home.files.publish(&record("01JG")).expect("published");
    assert_eq!(home.find("01JF"), Some(record("01JF")));
    assert_eq!(home.files.list().expect("listed").hosts.len(), 2);
}

#[test]
fn a_link_or_a_file_in_place_of_the_folder_is_not_looked_into() {
    let home = Home::new();
    let _file = home.files.publish(&record("01JF")).expect("published");
    let elsewhere = home.dir.path().join("elsewhere");
    fs::rename(home.folder(), &elsewhere).expect("move");

    symlink(&elsewhere, home.folder()).expect("link");
    assert_looks_refused(&home, "not a directory");

    fs::remove_file(home.folder()).expect("remove");
    fs::write(home.folder(), "").expect("a file in its place");
    assert_looks_refused(&home, "not a directory");
}

/// How long a race is run: long enough for thousands of looks, and a bound that does not
/// depend on how busy the machine is.
const RACE: Duration = Duration::from_millis(1500);

/// Do `round` over and over once every thread of the race is at `start`, and say how often.
fn race(start: &Barrier, mut round: impl FnMut()) -> u32 {
    start.wait();
    let end = Instant::now() + RACE;
    let mut rounds = 0;
    while Instant::now() < end {
        round();
        rounds += 1;
    }
    rounds
}

#[test]
fn no_look_during_an_update_misses_the_host_or_sees_half_of_it() {
    const READERS: usize = 3;
    let home = Home::new();
    // The number of agents says how long the line is, so a mix of two updates shows.
    let step = |agents: u32| HostRecord {
        agents,
        line: Some("n".repeat(agents as usize)),
        ..record("01JF")
    };
    let mut file = home.files.publish(&step(1)).expect("published");
    let start = Barrier::new(READERS + 1);
    let done = AtomicBool::new(false);

    let (looks, updates) = thread::scope(|scope| {
        let readers: Vec<_> = (0..READERS)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    let mut looks = 0;
                    while !done.load(Ordering::Relaxed) {
                        let host = home.find("01JF").expect("the host is running");
                        assert_eq!(host, step(host.agents));
                        looks += 1;
                    }
                    looks
                })
            })
            .collect();
        start.wait();
        let end = Instant::now() + RACE;
        let mut updates = 0;
        while Instant::now() < end {
            file.update(&step(1 + updates % 150)).expect("updated");
            updates += 1;
        }
        done.store(true, Ordering::Relaxed);
        let looks: u32 = readers
            .into_iter()
            .map(|reader| reader.join().expect("every look found it"))
            .sum();
        (looks, updates)
    });

    assert!(looks > 0 && updates > 0, "{looks} looks, {updates} updates");
    assert_eq!(home.names(), ["01JF.json"]);
}

#[test]
fn a_list_has_every_running_host_by_session_and_no_other() {
    let home = Home::new();
    let _second = home.files.publish(&record("01JG")).expect("published");
    let _first = home.files.publish(&record("01JF")).expect("published");
    drop(home.files.publish(&record("01JA")).expect("published"));

    let list = home.files.list().expect("listed");

    assert_eq!(list.hosts, [record("01JF"), record("01JG")]);
    assert!(list.unreadable.is_empty(), "{:?}", list.unreadable);
}

/// The folder is read while its files are replaced, made, and removed.
#[test]
fn no_list_misses_a_host_that_runs_throughout_or_has_it_twice() {
    const READERS: usize = 3;
    // What crashed hosts leave can be more than the system reads of a folder in one go.
    for dead in [0, 500] {
        let home = Home::new();
        let running = [0, 1, 2, 3].map(|number| record(&format!("01J{number}")));
        let mut files = running
            .each_ref()
            .map(|host| home.files.publish(host).expect("published"));
        for number in 0..dead {
            fs::write(home.path(&format!("01K{number}")), "").expect("write");
        }
        let visitor = record("01JV");
        let start = Barrier::new(running.len() + 1 + READERS);
        let list = || {
            let list = home.files.list().expect("listed");
            assert!(list.unreadable.is_empty(), "{:?}", list.unreadable);
            let (visits, others): (Vec<_>, Vec<_>) =
                list.hosts.into_iter().partition(|host| *host == visitor);
            assert_eq!(others, running);
            assert!(visits.len() <= 1, "{visits:?}");
        };

        let rounds = thread::scope(|scope| {
            let mut threads = Vec::new();
            for (file, host) in files.iter_mut().zip(&running) {
                let update = || file.update(host).expect("updated");
                threads.push(scope.spawn(|| race(&start, update)));
            }
            threads.push(scope.spawn(|| {
                race(&start, || {
                    let file = home.files.publish(&visitor).expect("published");
                    file.remove().expect("removed");
                })
            }));
            for _ in 0..READERS {
                threads.push(scope.spawn(|| race(&start, list)));
            }
            let rounds = threads.into_iter().map(thread::ScopedJoinHandle::join);
            rounds.collect::<Result<Vec<u32>, _>>()
        });

        let rounds = rounds.expect("every list had every host");
        assert!(rounds.iter().all(|rounds| *rounds > 0), "{rounds:?}");
    }
}

#[test]
fn a_list_of_a_home_without_hosts_is_empty() {
    let home = Home::new();

    let list = home.files.list().expect("listed");

    assert!(list.hosts.is_empty() && list.unreadable.is_empty());
    assert!(!home.folder().exists(), "a look makes nothing");
}

#[test]
fn a_list_goes_on_past_a_file_it_cannot_read_and_names_its_session() {
    let home = Home::new();
    let _bad = home.held("01JA.json", "half of");
    let _newer = home.held("01JB.json", r#"{"schema":2}"#);
    let _good = home.files.publish(&record("01JF")).expect("published");

    let list = home.files.list().expect("listed");

    assert_eq!(list.hosts, [record("01JF")]);
    let unreadable: Vec<&str> = list.unreadable.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(unreadable, ["01JA", "01JB"]);
    assert!(matches!(list.unreadable[0].1, HostError::Unreadable { .. }));
    assert!(matches!(
        list.unreadable[1].1,
        HostError::Newer { schema: 2, .. }
    ));
}

#[test]
fn a_list_takes_only_what_is_named_as_a_host_file_for_one() {
    let home = Home::new();
    let text = String::from_utf8(record("01JF").encode().expect("encodes")).expect("text");
    let _strangers = [
        ".01JF.json.77.0.tmp",
        "01JF",
        "01JF.json.bak",
        "01 JF.json",
        ".json",
    ]
    .map(|name| home.held(name, &text));

    let list = home.files.list().expect("listed");

    assert!(list.hosts.is_empty(), "{:?}", list.hosts);
    assert!(list.unreadable.is_empty(), "{:?}", list.unreadable);
}

#[test]
fn a_host_that_starts_clears_what_crashed_writers_left() {
    let home = Home::new();
    drop(home.held(".01JA.json.77.0.tmp", "half of"));
    drop(home.held(".01JF.json.78.12.tmp", ""));
    drop(home.held("01JA.json", "half of"));
    // Another host is just writing this one.
    let _writing = home.held(".01JB.json.79.3.tmp", "half of");
    let strangers = [".notes.tmp", ".01JF.json.x.1.tmp", "01JA.json.77.0.tmp"];
    for name in strangers {
        drop(home.held(name, ""));
    }

    let _file = home.files.publish(&record("01JF")).expect("published");

    let mut kept = vec![".01JB.json.79.3.tmp", "01JA.json", "01JF.json"];
    kept.extend(strangers);
    kept.sort_unstable();
    assert_eq!(home.names(), kept);
}

#[test]
fn a_name_that_a_crashed_process_with_the_same_number_used_is_passed_over() {
    let home = Home::new();
    let used = [0, 1, 2].map(|serial| {
        let name = format!(".01JF.json.{}.{serial}.tmp", std::process::id());
        home.held(&name, "half of")
    });

    let _file = home.files.publish(&record("01JF")).expect("published");

    assert_eq!(home.find("01JF"), Some(record("01JF")));
    assert_eq!(home.names().len(), used.len() + 1);
}

/// Two hosts that start clear the same leftover, and a lock that kept the other one out
/// would keep a reader out as well.
#[test]
fn a_leftover_that_another_host_is_just_clearing_is_no_hindrance() {
    let home = Home::new();
    let name = ".01JA.json.77.0.tmp";
    drop(home.held(name, "half of"));
    let leftover = File::open(home.folder().join(name)).expect("open");
    let _clearing = Flock::lock(leftover, FlockArg::LockSharedNonblock).expect("lock");

    let _file = home.files.publish(&record("01JF")).expect("published");

    assert_eq!(home.names(), ["01JF.json"]);
}

#[test]
fn the_sockets_of_a_host_that_was_killed_go_when_the_next_one_starts() {
    for next in ["01JA", "01JF"] {
        let home = Home::new();
        let (_, killed) = home.host_at("01JA", "killed-0.sock");
        // The ones its session and an agent of that one run their commands over.
        let (commands, agents) = (home.socket("killed-1.sock"), home.socket("killed-12.sock"));
        let first = home.sockets().join("killed-0.sock");
        drop(killed);
        let left = [first, commands, agents];
        assert!(left.iter().all(|socket| socket.exists()));

        let (host, _file) = home.host_at(next, "next-0.sock");

        assert!(left.iter().all(|socket| !socket.exists()), "{next}");
        assert!(host.socket.exists(), "{next}");
        assert_eq!(home.find(next), Some(host));
    }
}

/// A host listens before it says where it is, and a session of a process that is no host
/// has a socket that no file names.
#[test]
fn the_sockets_of_a_process_that_may_still_run_stay() {
    let home = Home::new();
    drop(home.host_at("01JA", "killed-0.sock"));
    let (_, _running) = home.host_at("01JB", "running-0.sock");
    let stay = [
        home.socket("running-1.sock"),
        home.socket("starting-0.sock"),
        home.socket("killed.sock"),
        home.socket("killed-by-another-0.sock"),
        home.sockets().join("running-0.sock"),
    ];

    let (_, _next) = home.host_at("01JC", "next-0.sock");

    for socket in stay {
        assert!(socket.exists(), "{}", socket.display());
    }
}

/// The host of a session that gets another id says so in a second file, and may fail to
/// take the first one away.
#[test]
fn a_file_that_a_running_host_let_go_of_costs_it_no_socket() {
    let home = Home::new();
    let (host, before) = home.host_at("01JA", "running-0.sock");
    let renamed = HostRecord {
        session: SessionId::from("01JB"),
        ..host.clone()
    };
    let _after = home.files.publish(&renamed).expect("published");
    drop(before);

    let (_, _next) = home.host_at("01JC", "next-0.sock");

    assert!(host.socket.exists());
}

/// Any program of the same user can write such a file.
#[test]
fn a_host_file_has_nothing_removed_but_sockets_from_their_folder() {
    let home = Home::new();
    let elsewhere = home.dir.path().join("killed-0.sock");
    drop(UnixListener::bind(&elsewhere).expect("bound"));
    let host = HostRecord {
        socket: elsewhere.clone(),
        ..record("01JA")
    };
    drop(home.files.publish(&host).expect("published"));
    let file = home.socket("killed-1.sock");
    fs::remove_file(&file).expect("removed");
    fs::write(&file, "not a socket").expect("written");

    let (_, _next) = home.host_at("01JB", "next-0.sock");

    assert!(elsewhere.exists());
    assert!(file.exists());
}

/// Every host clears as it starts, while others listen already and have no file yet.
#[test]
fn hosts_that_start_together_leave_each_other_their_sockets() {
    const HOSTS: usize = 4;
    let home = Home::new();
    let start = Barrier::new(HOSTS);

    let starts: u32 = thread::scope(|scope| {
        let hosts: Vec<_> = (0..HOSTS)
            .map(|number| {
                let (home, start) = (&home, &start);
                scope.spawn(move || {
                    let mut starts = 0;
                    race(start, || {
                        let name = format!("host{number}x{starts}-0.sock");
                        let (host, file) = home.host_at(&format!("01J{number}"), &name);
                        assert!(host.socket.exists(), "{}", host.socket.display());
                        drop(file); // As when it is killed.
                        starts += 1;
                    });
                    starts
                })
            })
            .collect();
        let starts = hosts.into_iter().map(|host| host.join().expect("no panic"));
        starts.sum()
    });

    assert!(starts > 0);
    let left = fs::read_dir(home.sockets()).expect("list").count();
    assert!(left <= HOSTS * 2, "{left} sockets are left");
}

/// A host clears leftovers as it starts, and must not take what another one is writing for
/// one, in the moment before that one is locked. Nor may it hold that file when it has got
/// its name and its host is gone, or a reader takes the host for a running one.
#[test]
fn hosts_that_start_together_do_not_disturb_each_other() {
    const HOSTS: usize = 4;
    let home = Home::new();
    let start = Barrier::new(HOSTS);

    let starts: u32 = thread::scope(|scope| {
        let hosts: Vec<_> = (0..HOSTS)
            .map(|number| {
                let (home, start) = (&home, &start);
                scope.spawn(move || {
                    let session = format!("01J{number}");
                    let host = record(&session);
                    let mut starts = 0;
                    start.wait();
                    let end = Instant::now() + RACE;
                    while Instant::now() < end {
                        let mut file = home.files.publish(&host).expect("published");
                        if starts % 4 == 0 {
                            file.update(&host).expect("updated");
                            assert_eq!(home.find(&session).as_ref(), Some(&host));
                            file.remove().expect("removed");
                        } else {
                            drop(file); // As the end of its process does.
                        }
                        assert_eq!(home.find(&session), None, "it is gone");
                        starts += 1;
                    }
                    let last = home.files.publish(&host).expect("published");
                    last.remove().expect("removed");
                    starts
                })
            })
            .collect();
        hosts
            .into_iter()
            .map(|host| host.join().expect("no start failed"))
            .sum()
    });

    assert!(starts > 0);
    assert!(home.names().is_empty(), "{:?}", home.names());
}

/// A host file can be written by any program of the same user, and the owner reads the error.
#[test]
fn an_error_does_not_draw_what_a_host_file_says_for_its_session() {
    let home = Home::new();
    let session = format!("01JF\u{1b}[2J\n\u{202e}{}", "n".repeat(5000));
    let forged = String::from_utf8(record(&session).encode().expect("encodes")).expect("text");
    let _held = home.held("01JC.json", &forged);

    let error = home
        .files
        .find(&SessionId::from("01JC"))
        .expect_err("another session's");

    let said = error.to_string();
    assert!(said.contains("and session 01JF nn"), "{said}");
    assert!(!said.contains(['\u{1b}', '\n', '\u{202e}']), "{said:?}");
    assert!(said.chars().count() < 1000, "{said}");
}

#[test]
fn an_error_says_which_file_and_what_is_wrong_with_it() {
    let home = Home::new();
    let _newer = home.held("01JB.json", r#"{"schema":7}"#);
    let _bad = home.held("01JA.json", "");
    let said = |session: &str| {
        let error = home
            .files
            .find(&SessionId::from(session))
            .expect_err("fails");
        error.to_string()
    };

    let path = home.path("01JB");
    assert_eq!(
        said("01JB"),
        format!(
            "{} was written by a newer Servo, in format 7; this one reads up to format 1",
            path.display()
        )
    );
    assert!(said("01JA").starts_with(&format!("{}: ", home.path("01JA").display())));
    assert_eq!(said("../x"), "\"../x\" is not a session id");

    let mut file = home.files.publish(&record("01JF")).expect("published");
    let other = file.update(&record("01JG")).expect_err("fails");
    assert_eq!(
        other.to_string(),
        format!(
            "{} and session 01JG do not belong together",
            home.path("01JF").display()
        )
    );

    fs::remove_file(home.path("01JF")).expect("remove");
    fs::create_dir(home.path("01JF")).expect("a folder in its place");
    let failed = file.update(&record("01JF")).expect_err("fails");
    let source = std::error::Error::source(&failed).expect("the cause");
    assert_eq!(
        failed.to_string(),
        format!("{}: {source}", home.path("01JF").display())
    );
    assert!(std::error::Error::source(&other).is_none());
}

#[test]
fn a_host_that_was_killed_at_work_is_told_from_one_that_had_nothing_to_do() {
    let home = Home::new();
    for (session, state) in [
        ("01JA", HostState::Working),
        ("01JB", HostState::NeedsYou),
        ("01JC", HostState::Idle),
    ] {
        let host = HostRecord {
            state,
            ..record(session)
        };
        // Dropped without being removed, as the end of a process does.
        drop(home.files.publish(&host).expect("published"));
    }
    let _runs = home
        .files
        .publish(&HostRecord {
            state: HostState::Working,
            ..record("01JD")
        })
        .expect("published");
    let mut crashed: Vec<String> = home
        .files
        .crashed()
        .expect("read")
        .into_iter()
        .map(|(host, _)| host.session.to_string())
        .collect();
    crashed.sort();
    assert_eq!(crashed, ["01JA", "01JB"]);
}
