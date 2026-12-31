use super::*;

#[test]
fn the_tail_keeps_only_the_last_lines_oldest_first() {
    let tail = StderrTail::default();
    for n in 0..TAIL_LINES + 5 {
        tail.push(format!("line {n}"));
    }
    let text = tail.text();
    assert_eq!(text.lines().count(), TAIL_LINES);
    assert!(text.starts_with("line 5\n"));
    assert!(text.ends_with(&format!("line {}", TAIL_LINES + 4)));
}

#[test]
fn spawn_problems_name_the_program_and_the_cause() {
    let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
    assert_eq!(
        spawn_problem("x", Path::new("/"), &missing),
        "x was not found on PATH"
    );
    let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    assert_eq!(
        spawn_problem("x", Path::new("/"), &denied),
        "x is not executable"
    );
    let other = std::io::Error::other("odd");
    assert!(spawn_problem("x", Path::new("/"), &other).contains("odd"));
}

#[tokio::test]
async fn a_program_that_does_not_exist_fails_permanently_with_its_name() {
    let error = start(
        Start {
            server: "s",
            program: "servo-mcp-no-such-program",
            shown: "servo-mcp-no-such-program",
            args: &[],
            env: &[],
            cwd: Path::new("."),
            only_base_env: false,
            pid_dir: None,
            confinement: None,
        },
        None,
        Arc::default(),
        Arc::new(ElicitationBridge::default()),
    )
    .await
    .expect_err("fails");
    match error {
        StartError::Permanent(detail) => assert!(detail.contains("servo-mcp-no-such-program")),
        other => panic!("expected a permanent failure, got {other:?}"),
    }
}

#[test]
fn stderr_lines_are_cut_at_a_fixed_bound() {
    let mut reader = LineReader::new();
    let mut lines = Vec::new();
    reader.feed(&vec![b'x'; MAX_LINE_BYTES * 3], |line| lines.push(line));
    reader.feed(b"\nnext\n", |line| lines.push(line));

    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with(&"x".repeat(MAX_LINE_BYTES)));
    assert!(lines[0].ends_with(TRUNCATED));
    assert_eq!(lines[0].len(), MAX_LINE_BYTES + TRUNCATED.len());
    assert_eq!(lines[1], "next");
}

#[test]
fn an_unterminated_stderr_line_is_still_bounded_at_eof() {
    let mut reader = LineReader::new();
    let mut lines = Vec::new();
    reader.feed(b"leading\n", |line| lines.push(line));
    reader.feed(&vec![b'y'; MAX_LINE_BYTES * 2], |line| lines.push(line));
    lines.extend(reader.finish());

    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "leading");
    assert_eq!(lines[1].len(), MAX_LINE_BYTES + TRUNCATED.len());
    assert!(lines[1].starts_with(&"y".repeat(MAX_LINE_BYTES)));
}

#[test]
fn non_utf8_stderr_is_decoded_without_losing_the_truncation_notice() {
    let mut reader = LineReader::new();
    let mut lines = Vec::new();
    reader.feed(&[0xff, b'a'], |line| lines.push(line));
    reader.feed(b"\n", |line| lines.push(line));
    assert_eq!(lines, vec!["\u{fffd}a"]);

    let mut reader = LineReader::new();
    reader.feed(&vec![b'z'; MAX_LINE_BYTES + 1], |line| lines.push(line));
    reader.feed(b"\n", |line| lines.push(line));
    assert!(lines[1].ends_with(TRUNCATED));
    assert!(std::str::from_utf8(lines[1].as_bytes()).is_ok());
}

#[tokio::test]
async fn a_huge_unterminated_line_from_a_program_is_kept_bounded_in_the_tail() {
    let error = start(
        Start {
            server: "s",
            program: "sh",
            shown: "sh",
            args: &[
                "-c".into(),
                format!(
                    "head -c {} /dev/zero | tr '\\0' x >&2; exit 3",
                    MAX_LINE_BYTES * 4
                ),
            ],
            env: &[],
            cwd: Path::new("."),
            only_base_env: false,
            pid_dir: None,
            confinement: None,
        },
        None,
        Arc::default(),
        Arc::default(),
    )
    .await
    .expect_err("fails");
    match error {
        StartError::Program(failed) => {
            let wrote = failed.wrote.expect("it wrote something");
            assert!(wrote.ends_with(TRUNCATED), "{}", wrote.len());
            assert!(wrote.len() < MAX_LINE_BYTES * 2, "{}", wrote.len());
        }
        other => panic!("expected a permanent failure, got {other:?}"),
    }
}

#[tokio::test]
async fn a_program_that_exits_at_once_fails_with_what_it_wrote_to_stderr() {
    let error = start(
        Start {
            server: "s",
            program: "sh",
            shown: "sh",
            args: &["-c".into(), "echo 'no token set' >&2; exit 3".into()],
            env: &[],
            cwd: Path::new("."),
            only_base_env: false,
            pid_dir: None,
            confinement: None,
        },
        None,
        Arc::default(),
        Arc::new(ElicitationBridge::default()),
    )
    .await
    .expect_err("fails");
    match error {
        StartError::Program(failed) => {
            assert_eq!(failed.wrote.as_deref(), Some("no token set"));
            assert!(failed.ended, "{failed:?}");
        }
        other => panic!("expected a permanent failure, got {other:?}"),
    }
}

#[test]
fn a_missing_folder_is_not_reported_as_a_missing_program() {
    let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
    let gone = Path::new("/no/such/folder");
    assert_eq!(
        spawn_problem("serve", gone, &missing),
        "there is no folder /no/such/folder to start it in"
    );
    assert_eq!(
        spawn_problem("serve", Path::new("/"), &missing),
        "serve was not found on PATH"
    );
}
