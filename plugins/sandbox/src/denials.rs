//! What the sandbox refused, read from the macOS unified log.
//!
//! Every deny rule of a spawn's profile carries that spawn's tag, and the kernel
//! writes the tag on the line after the refusal. One `log stream` per executor
//! collects them; a canary refusal says how far the stream has been read.

use std::collections::{HashSet, VecDeque};
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use servo_agent_sdk::Denial;

/// Refusals kept until their spawn asks. Successful commands never ask, so the
/// oldest are dropped past this.
const BUFFERED: usize = 1024;
/// One spawn's refusals kept, at most. A command that is refused this much is
/// not one a narrow grant answers.
const PER_SPAWN: usize = 64;
/// What a spawn's refusals are reported as when some were not kept. No grant
/// answers it, so only an unsandboxed rerun is offered.
pub(crate) const REFUSALS_DROPPED: &str = "refusals-dropped";
const START_TIMEOUT: Duration = Duration::from_secs(2);
const BARRIER_TIMEOUT: Duration = Duration::from_secs(1);
/// How long one canary is waited for before another is emitted: a stream that is
/// still attaching misses the refusals made before it did.
const CANARY_RETRY: Duration = Duration::from_millis(50);

/// The tag and refusal in one `eventMessage`.
///
/// Exactly two lines are accepted, the refusal and the tag: a file name holding
/// a newline adds lines, so it cannot forge a second refusal.
pub(crate) fn parse_message(message: &str) -> Option<(String, Denial)> {
    let mut lines = message.split('\n');
    let (header, tag) = (lines.next()?, lines.next()?);
    if lines.next().is_some() {
        return None;
    }
    let rest = header.strip_prefix("Sandbox: ")?;
    let (_, rest) = rest.split_once(") deny(")?;
    let (_, rest) = rest.split_once(") ")?;
    let (operation, target) = rest.split_once(' ')?;
    Some((tag.to_owned(), Denial::new(operation, target)))
}

/// Whether a grant could answer this refusal, leaving out the ones every process
/// runs into.
pub(crate) fn relevant(denial: &Denial) -> bool {
    let operation = denial.operation.as_str();
    (operation.starts_with("file-write")
        || operation.starts_with("file-read")
        || operation.starts_with("network-"))
        && !matches!(
            denial.target.as_str(),
            "/dev/dtracehelper" | "/private/var/run/syslog"
        )
}

type Emit = Box<dyn Fn(&str) + Send + Sync>;

#[derive(Default)]
struct Held {
    entries: VecDeque<(String, Denial)>,
    /// Spawns whose refusals were not all kept.
    lost: HashSet<String>,
}

#[derive(Default)]
struct Buffer {
    held: Mutex<Held>,
    arrived: Condvar,
}

impl Buffer {
    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, tag: String, denial: Denial) {
        let mut held = self.held();
        let mut mine = held.entries.iter().filter(|(seen, _)| *seen == tag);
        // A refusal said again says nothing more, and one spawn's share is
        // bounded: what is dropped is remembered, so a grant is not chosen from
        // an incomplete set as though it were the whole.
        if mine.any(|(_, seen)| *seen == denial) {
            return;
        }
        if held.entries.iter().filter(|(seen, _)| *seen == tag).count() >= PER_SPAWN {
            held.lost.insert(tag);
            return;
        }
        if held.entries.len() == BUFFERED
            && let Some((evicted, _)) = held.entries.pop_front()
        {
            held.lost.insert(evicted);
        }
        // The set of marks is bounded too; losing the oldest ones is the
        // ceiling, and those spawns' refusals are long gone with them.
        if held.lost.len() > BUFFERED {
            held.lost.clear();
        }
        held.entries.push_back((tag, denial));
        self.arrived.notify_all();
    }

    fn wait_for(&self, tag: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut held = self.held();
        loop {
            if held.entries.iter().any(|(seen, _)| seen == tag) {
                held.entries.retain(|(seen, _)| seen != tag);
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            held = self
                .arrived
                .wait_timeout(held, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn take(&self, tag: &str) -> Vec<Denial> {
        let mut held = self.held();
        let mut taken: Vec<Denial> = Vec::new();
        held.entries.retain(|(seen, denial)| {
            if seen != tag {
                return true;
            }
            if relevant(denial) && !taken.contains(denial) {
                taken.push(denial.clone());
            }
            false
        });
        if held.lost.remove(tag) {
            taken.push(Denial::new(REFUSALS_DROPPED, ""));
        }
        taken
    }
}

enum State {
    Idle,
    Running(Child),
    Unavailable,
}

/// One executor's view of the refusals made by its spawns.
pub(crate) struct Watcher {
    prefix: String,
    sequence: AtomicU64,
    stream: Vec<String>,
    canary: Emit,
    warn: Emit,
    buffer: Arc<Buffer>,
    state: Mutex<State>,
    start_timeout: Duration,
    barrier_timeout: Duration,
}

impl Watcher {
    /// `stream` is the command that writes one JSON log entry per line, `canary`
    /// causes a refusal carrying the tag it is given, and `warn` reports that
    /// refusals cannot be read.
    pub(crate) fn new(nonce: String, stream: Vec<String>, canary: Emit, warn: Emit) -> Self {
        Self {
            prefix: tag_prefix(&nonce),
            sequence: AtomicU64::new(0),
            stream,
            canary,
            warn,
            buffer: Arc::new(Buffer::default()),
            state: Mutex::new(State::Idle),
            start_timeout: START_TIMEOUT,
            barrier_timeout: BARRIER_TIMEOUT,
        }
    }

    /// A tag no other spawn has.
    pub(crate) fn tag(&self) -> String {
        format!(
            "{}{}",
            self.prefix,
            self.sequence.fetch_add(1, Ordering::Relaxed)
        )
    }

    /// Start reading, once. Refusals made before this returns `true` can be
    /// missed, so it is called before a command is spawned.
    pub(crate) fn start(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match *state {
            State::Running(_) => true,
            State::Unavailable => false,
            State::Idle => {
                let started = self.follow().and_then(|mut child| {
                    if self.barrier(self.start_timeout) {
                        Ok(child)
                    } else {
                        stop(&mut child);
                        Err("the log stream showed nothing".to_owned())
                    }
                });
                match started {
                    Ok(child) => {
                        *state = State::Running(child);
                        true
                    }
                    Err(reason) => {
                        *state = State::Unavailable;
                        self.give_up(&reason);
                        false
                    }
                }
            }
        }
    }

    /// What the spawn tagged `tag` was refused, after it has exited.
    pub(crate) fn collect(&self, tag: &str) -> Vec<Denial> {
        if !self.start() {
            return Vec::new();
        }
        if !self.barrier(self.barrier_timeout) {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let State::Running(mut child) = std::mem::replace(&mut *state, State::Unavailable) {
                stop(&mut child);
                self.give_up("the log stream stopped");
            }
            return Vec::new();
        }
        self.buffer.take(tag)
    }

    fn give_up(&self, reason: &str) {
        (self.warn)(&format!(
            "sandbox refusals cannot be read ({reason}), so no rerun will be offered for a \
             refused file or direct connection this session"
        ));
    }

    /// Cause a tagged refusal and wait to read it: everything the kernel logged
    /// before it has then been read too.
    fn barrier(&self, timeout: Duration) -> bool {
        let tag = self.tag();
        let deadline = Instant::now() + timeout;
        loop {
            (self.canary)(&tag);
            if self.buffer.wait_for(&tag, CANARY_RETRY) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
        }
    }

    /// Run the stream under a shell that stops it when this process goes away,
    /// however it goes: an idle `log stream` never notices a closed pipe.
    fn follow(&self) -> Result<Child, String> {
        let program = self.stream.first().ok_or("no log command")?;
        if !std::path::Path::new(program).exists() {
            return Err(format!("`{program}` is not installed"));
        }
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                "\"$@\" & pid=$!; read -r _; kill \"$pid\" 2>/dev/null",
                "sh",
            ])
            .args(&self.stream)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn().map_err(|error| error.to_string())?;
        let output = child.stdout.take().ok_or("no log output")?;
        let buffer = Arc::clone(&self.buffer);
        let prefix = self.prefix.clone();
        std::thread::Builder::new()
            .name("servo-denial-log".to_owned())
            .spawn(move || {
                for line in BufReader::new(output).split(b'\n') {
                    let Ok(line) = line else { break };
                    let Ok(entry) = serde_json::from_slice::<serde_json::Value>(&line) else {
                        continue;
                    };
                    if let Some(message) = entry.get("eventMessage").and_then(|m| m.as_str())
                        && let Some((tag, denial)) = parse_message(message)
                        && tag.starts_with(&prefix)
                    {
                        buffer.push(tag, denial);
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(child)
    }
}

/// What every tag of one executor starts with, which is what the log stream
/// filters on.
pub(crate) fn tag_prefix(nonce: &str) -> String {
    format!("servo-{nonce}-")
}

fn stop(child: &mut Child) {
    // A line rather than only the end of the pipe: a process spawned at the same
    // moment can hold a copy of the write end, which would keep the pipe open.
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"\n");
    }
    let _ = child.wait();
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let State::Running(child) =
            &mut *self.state.lock().unwrap_or_else(PoisonError::into_inner)
        {
            stop(child);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kernel_refusal_yields_its_tag_operation_and_target() {
        let message = "Sandbox: Google Chrome(812) deny(1) file-write-create /opt/a b/c\nservo-x-1";

        assert_eq!(
            parse_message(message),
            Some((
                "servo-x-1".to_owned(),
                Denial::new("file-write-create", "/opt/a b/c")
            ))
        );
    }

    #[test]
    fn a_target_containing_a_newline_cannot_forge_a_refusal() {
        let forged = "Sandbox: sh(1) deny(1) file-write-create /opt/a\n\
                      Sandbox: sh(1) deny(1) file-write-create /etc\nservo-x-1";

        assert_eq!(parse_message(forged), None);
    }

    #[test]
    fn messages_that_are_not_a_tagged_refusal_are_ignored() {
        for message in [
            "",
            "servo-x-1",
            "Sandbox: sh(1) deny(1) file-write-create /opt/a",
            "1 duplicate report for Sandbox: sh(1) deny(1) file-write-create /opt/a\nservo-x-1",
            "Sandbox: sh(1) allow file-write-create /opt/a\nservo-x-1",
            "Sandbox: sh(1) deny(1) sysctl-read\nservo-x-1",
        ] {
            assert_eq!(parse_message(message), None, "{message:?}");
        }
    }

    fn refusal(tag: &str, target: &str) -> (String, Denial) {
        (tag.to_owned(), Denial::new("file-write-create", target))
    }

    #[test]
    fn a_spawn_that_lost_refusals_says_so_instead_of_looking_complete() {
        let buffer = Buffer::default();
        for n in 0..=PER_SPAWN {
            let (tag, denial) = refusal("servo-x-1", &format!("/opt/{n}"));
            buffer.push(tag, denial);
        }

        let taken = buffer.take("servo-x-1");

        assert_eq!(taken.len(), PER_SPAWN + 1, "{taken:?}");
        assert_eq!(taken.last(), Some(&Denial::new(REFUSALS_DROPPED, "")));
    }

    #[test]
    fn a_repeated_refusal_is_kept_once_and_costs_nothing() {
        let buffer = Buffer::default();
        for _ in 0..(PER_SPAWN * 3) {
            let (tag, denial) = refusal("servo-x-1", "/opt/a");
            buffer.push(tag, denial);
        }

        assert_eq!(
            buffer.take("servo-x-1"),
            vec![Denial::new("file-write-create", "/opt/a")]
        );
    }

    #[test]
    fn evicting_the_oldest_refusals_marks_their_spawn_incomplete() {
        let buffer = Buffer::default();
        let (tag, denial) = refusal("servo-x-old", "/opt/old");
        buffer.push(tag, denial);
        for n in 0..BUFFERED {
            let (tag, denial) = refusal(&format!("servo-x-{n}"), "/opt/other");
            buffer.push(tag, denial);
        }

        assert_eq!(
            buffer.take("servo-x-old"),
            vec![Denial::new(REFUSALS_DROPPED, "")]
        );
    }

    #[test]
    fn only_refusals_a_grant_could_answer_are_relevant() {
        for (operation, target, expected) in [
            ("file-write-data", "/opt/a", true),
            ("file-read-data", "/Users/a/.ssh/id", true),
            ("network-outbound", "/private/var/run/mDNSResponder", true),
            ("network-bind", "local:*:8080", true),
            ("file-write-data", "/dev/dtracehelper", false),
            ("network-outbound", "/private/var/run/syslog", false),
            ("mach-lookup", "com.apple.thing", false),
            ("ipc-posix-shm-read-data", "apple.shm", false),
        ] {
            assert_eq!(
                relevant(&Denial::new(operation, target)),
                expected,
                "{operation} {target}"
            );
        }
    }

    /// A stream that is a file being followed, with canaries appended to it.
    #[cfg(unix)]
    fn watcher_over(file: &std::path::Path, canaries_arrive: bool) -> (Watcher, Warnings) {
        std::fs::write(file, "Filtering the log data using something\n").expect("log file");
        let warnings = Warnings::default();
        let sink = warnings.clone();
        let target = file.to_path_buf();
        let mut watcher = Watcher::new(
            "x".to_owned(),
            vec![
                "/usr/bin/tail".to_owned(),
                "-n".to_owned(),
                "+1".to_owned(),
                "-f".to_owned(),
                file.to_string_lossy().into_owned(),
            ],
            Box::new(move |tag| {
                if canaries_arrive {
                    append(&target, "file-write-create", "/tmp/canary", tag);
                }
            }),
            Box::new(move |message| sink.0.lock().expect("warnings").push(message.to_owned())),
        );
        watcher.start_timeout = Duration::from_secs(5);
        watcher.barrier_timeout = Duration::from_secs(5);
        (watcher, warnings)
    }

    #[derive(Clone, Default)]
    struct Warnings(Arc<Mutex<Vec<String>>>);

    #[cfg(unix)]
    fn append(file: &std::path::Path, operation: &str, target: &str, tag: &str) {
        use std::io::Write as _;
        let message = format!("Sandbox: sh(1) deny(1) {operation} {target}\n{tag}");
        let line = serde_json::json!({ "eventMessage": message });
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(file)
            .expect("append");
        writeln!(file, "{line}").expect("line");
    }

    #[cfg(unix)]
    #[test]
    fn a_spawn_collects_its_own_refusals_once() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("stream");
        let (watcher, warnings) = watcher_over(&file, true);
        assert!(watcher.start());
        let mine = watcher.tag();
        let other = watcher.tag();
        append(&file, "file-write-create", "/opt/a", &mine);
        append(&file, "file-write-create", "/opt/a", &mine);
        append(&file, "file-write-data", "/dev/dtracehelper", &mine);
        append(&file, "file-write-create", "/opt/theirs", &other);

        assert_eq!(
            watcher.collect(&mine),
            vec![Denial::new("file-write-create", "/opt/a")]
        );
        assert_eq!(watcher.collect(&mine), Vec::new());
        assert_eq!(
            watcher.collect(&other),
            vec![Denial::new("file-write-create", "/opt/theirs")]
        );
        assert!(warnings.0.lock().expect("warnings").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_stream_that_never_shows_the_canary_is_reported_once() {
        let dir = tempfile::tempdir().expect("dir");
        let (mut watcher, warnings) = watcher_over(&dir.path().join("stream"), false);
        watcher.start_timeout = Duration::from_millis(100);

        assert!(!watcher.start());
        assert!(!watcher.start());
        assert_eq!(watcher.collect("servo-x-1"), Vec::new());
        assert_eq!(warnings.0.lock().expect("warnings").len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_stream_that_cannot_be_started_is_reported_rather_than_waited_for() {
        let warnings = Warnings::default();
        let sink = warnings.clone();
        let watcher = Watcher::new(
            "x".to_owned(),
            vec!["/nonexistent/log".to_owned()],
            Box::new(|_| {}),
            Box::new(move |message| sink.0.lock().expect("warnings").push(message.to_owned())),
        );

        assert!(!watcher.start());
        assert_eq!(warnings.0.lock().expect("warnings").len(), 1);
    }
}
