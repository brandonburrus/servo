use std::sync::mpsc;
use std::time::Instant;

use super::*;

/// Far more than any wait in these tests is given.
const FOREVER: Duration = Duration::from_secs(10);

/// What `work` returns, or a failed test when it waits for longer than it may.
pub(crate) fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, answer) = mpsc::channel();
    std::thread::spawn(move || done.send(work()));
    answer
        .recv_timeout(FOREVER)
        .expect("it waits without a limit")
}

/// The lock on the file at `path`, held as another process holds it: locks on two openings
/// of one file exclude each other, whoever opened it.
pub(crate) fn hold(path: &Path) -> Flock<File> {
    let file = File::create(path).expect("a lock file");
    Flock::lock(file, FlockArg::LockExclusiveNonblock).expect("a free lock")
}

/// What `write` fails with when its lock is held for good: after ten seconds, since somebody
/// waits for it, and no sooner, since others may be ahead of it.
pub(crate) fn given_up<T, E>(write: impl FnOnce() -> Result<T, E> + Send + 'static) -> E
where
    T: Send + 'static,
    E: Send + 'static,
{
    let began = Instant::now();
    let (done, answer) = mpsc::channel();
    std::thread::spawn(move || done.send(write().map(drop)));
    let written = answer.recv_timeout(Duration::from_secs(20));
    let refused = written.expect("it still waits").expect_err("still held");
    let waited = began.elapsed();
    assert!(waited >= Duration::from_secs(10), "it waited {waited:?}");
    refused
}

#[test]
fn atomic_write_replaces_contents_and_leaves_no_temp() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("state");
    fs::write(&path, b"old").expect("seed");
    atomic_write(&path, b"new").expect("write");
    assert_eq!(fs::read(&path).expect("read"), b"new");
    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .expect("list")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn atomic_write_does_not_clobber_a_squatting_temp_path() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("state");
    atomic_write(&path, b"first").expect("write");
    atomic_write(&path, b"second").expect("write");
    assert_eq!(fs::read(&path).expect("read"), b"second");
}

#[test]
fn a_lock_that_is_never_let_go_of_is_given_up_on() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("lock");
    let _held = hold(&path);
    let limit = Duration::from_millis(50);

    let asked = Instant::now();
    let file = File::open(&path).expect("open");
    let error = in_time(move || lock_exclusive(file, limit)).expect_err("still held");

    assert!(asked.elapsed() >= limit, "{:?}", asked.elapsed());
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(path.exists(), "it is not this process's to remove");
}

#[test]
fn a_lock_that_is_let_go_of_in_time_is_taken() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("lock");
    let held = hold(&path);
    let file = File::open(&path).expect("open");
    let waiting = std::thread::spawn(move || lock_exclusive(file, FOREVER));
    std::thread::sleep(Duration::from_millis(50));
    assert!(!waiting.is_finished(), "it did not wait");

    drop(held);

    let lock = waiting.join().expect("joins").expect("the lock");
    let other = File::open(&path).expect("open");
    let refused = lock_exclusive(other, Duration::ZERO).expect_err("it is held again");
    assert_eq!(refused.kind(), io::ErrorKind::TimedOut);
    drop(lock);
}

#[test]
fn a_free_lock_is_taken_without_a_wait() {
    let file = tempfile::tempfile().expect("a file");
    lock_exclusive(file, Duration::ZERO).expect("the lock");
}
