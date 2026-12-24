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
        ("file-clone", "/Users/a", true),
        ("file-link", "/work/migrations/1.sql", true),
        ("network-outbound", "/private/var/run/mDNSResponder", true),
        ("network-bind", "local:*:8080", true),
        ("file-write-data", "/dev/dtracehelper", false),
        ("file-write-data", "/dev/tty", false),
        ("file-write-data", "/dev/ttys001", true),
        ("network-outbound", "/private/var/run/syslog", false),
        ("mach-lookup", "com.apple.thing", false),
        ("ipc-posix-shm-read-data", "apple.shm", false),
        ("process-info-pidinfo", "others", false),
        ("sysctl-read", "kern.procargs2.42", false),
    ] {
        assert_eq!(
            relevant(&Denial::new(operation, target)),
            expected,
            "{operation} {target}"
        );
    }
}

#[test]
fn a_refused_terminal_is_no_reason_to_ask_and_hides_no_other_refusal() {
    let buffer = Buffer::default();
    let terminal = || Denial::new("file-write-data", "/dev/tty");
    buffer.push("servo-x-1".to_owned(), terminal());
    buffer.push("servo-x-2".to_owned(), terminal());
    let (tag, denial) = refusal("servo-x-2", "/opt/a");
    buffer.push(tag, denial.clone());

    assert_eq!(buffer.take("servo-x-1"), Vec::new());
    assert_eq!(buffer.take("servo-x-2"), vec![denial]);
}

#[test]
fn refused_terminals_do_not_push_out_a_refusal_that_matters() {
    let buffer = Buffer::default();
    let (tag, denial) = refusal("servo-x-old", "/opt/old");
    buffer.push(tag, denial.clone());
    for n in 0..BUFFERED {
        buffer.push(
            format!("servo-x-{n}"),
            Denial::new("file-write-data", "/dev/tty"),
        );
    }

    assert_eq!(buffer.take("servo-x-old"), vec![denial]);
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
