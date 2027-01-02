use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;

use super::*;

/// A host at rest that has everything it may leave out left out.
pub(in crate::host) fn record(session: &str) -> HostRecord {
    HostRecord {
        session: SessionId::from(session),
        pid: 48213,
        protocol: 1,
        version: "0.13.0".to_owned(),
        program: PathBuf::from("/home/me/.servo/programs/0.13.0-0123456789abcdef/servo"),
        socket: PathBuf::from("/home/me/.servo/run/servo-501/01JF.sock"),
        cwd: PathBuf::from("/home/me/api"),
        title: None,
        state: HostState::Idle,
        since: "2026-12-24T16:20:11Z".to_owned(),
        line: None,
        agents: 0,
        surfaces: 0,
        attended: false,
        automation: false,
        no_messages: false,
        waits_for: Vec::new(),
        wants_browser: false,
        news: None,
    }
}

fn written(record: &HostRecord) -> String {
    String::from_utf8(record.encode().expect("encodes")).expect("text")
}

/// `record` as a reader has it.
fn read_back(record: &HostRecord) -> HostRecord {
    HostRecord::decode(&record.encode().expect("encodes")).expect("decodes")
}

#[test]
fn a_record_is_written_as_every_version_of_servo_reads_it() {
    let full = HostRecord {
        title: Some("Billing export".to_owned()),
        state: HostState::NeedsYou,
        line: Some("Run `git push origin main`?".to_owned()),
        agents: 2,
        news: Some(HostNews {
            at: "2026-12-24T16:20:11Z".to_owned(),
            kind: NewsKind::NeedsYou,
            line: "Needs you: permission".to_owned(),
        }),
        ..record("01JF")
    };

    assert_eq!(
        written(&full),
        concat!(
            r#"{"schema":1,"session":"01JF","pid":48213,"protocol":1,"version":"0.13.0","#,
            r#""program":"/home/me/.servo/programs/0.13.0-0123456789abcdef/servo","#,
            r#""socket":"/home/me/.servo/run/servo-501/01JF.sock","cwd":"/home/me/api","#,
            r#""title":"Billing export","state":"needs_you","since":"2026-12-24T16:20:11Z","#,
            r#""line":"Run `git push origin main`?","agents":2,"surfaces":0,"attended":false,"#,
            r#""news":{"at":"2026-12-24T16:20:11Z","kind":"needs_you","line":"Needs you: permission"}}"#,
        )
    );
    assert_eq!(read_back(&full), full);
}

#[test]
fn a_record_leaves_out_what_the_host_has_nothing_to_say_about() {
    let quiet = record("01JF");

    let text = written(&quiet);

    for absent in ["title", "line", "news"] {
        assert!(!text.contains(absent), "{text}");
    }
    assert_eq!(read_back(&quiet), quiet);
}

#[test]
fn every_state_and_kind_of_news_has_its_own_word() {
    fn words(values: &[impl Serialize]) -> String {
        serde_json::to_string(values).expect("encodes")
    }
    assert_eq!(
        words(&[
            HostState::Working,
            HostState::NeedsYou,
            HostState::Idle,
            HostState::Ending,
        ]),
        r#"["working","needs_you","idle","ending"]"#
    );
    assert_eq!(
        words(&[NewsKind::NeedsYou, NewsKind::Error, NewsKind::Finished]),
        r#"["needs_you","error","finished"]"#
    );
}

#[test]
fn a_field_this_build_does_not_know_is_passed_over() {
    let mut value: serde_json::Value =
        serde_json::from_str(&written(&record("01JF"))).expect("json");
    value["mood"] = "cheerful".into();

    let read = HostRecord::decode(value.to_string().as_bytes()).expect("decodes");

    assert_eq!(read, record("01JF"));
}

#[test]
fn a_newer_format_is_told_apart_even_when_nothing_else_of_it_can_be_read() {
    let newer = br#"{"schema":2,"session":{"id":"01JF"}}"#;

    assert_eq!(HostRecord::decode(newer), Err(Undecoded::Newer(2)));
}

#[test]
fn content_that_is_no_record_is_malformed() {
    let whole = written(&record("01JF"));
    let half = &whole[..whole.len() / 2];
    let unversioned = whole.replace(r#""schema":1,"#, "");
    let stateless = whole.replace(r#""state":"idle","#, "");

    for content in ["", "not json", "[]", half, &unversioned, &stateless] {
        let refused = HostRecord::decode(content.as_bytes());
        assert!(
            matches!(refused, Err(Undecoded::Malformed(_))),
            "{content:?} gave {refused:?}"
        );
    }
}

#[test]
fn a_path_that_is_not_text_cannot_be_written() {
    let odd = HostRecord {
        cwd: PathBuf::from(OsStr::from_bytes(b"/home/\xff")),
        ..record("01JF")
    };

    assert!(odd.encode().is_err());
}

/// A record whose title and lines are all `text`.
fn saying(text: &str) -> HostRecord {
    HostRecord {
        title: Some(text.to_owned()),
        line: Some(text.to_owned()),
        news: Some(HostNews {
            at: "2026-12-24T16:20:11Z".to_owned(),
            kind: NewsKind::Error,
            line: text.to_owned(),
        }),
        ..record("01JF")
    }
}

#[test]
fn text_loses_what_would_act_on_a_terminal_or_hide_in_it() {
    let read = read_back(&saying(
        "\u{1b}[31mrm\u{1b}[0m \u{202e}-rf\u{2069}\u{200b} \u{e0049}\r\n\tbuild\u{7}\u{2028}now ",
    ));

    let clean = "rm -rf build now";
    assert_eq!(read.title.as_deref(), Some(clean));
    assert_eq!(read.line.as_deref(), Some(clean));
    assert_eq!(read.news.expect("news").line, clean);
}

#[test]
fn text_in_any_script_is_kept_as_it_is() {
    let text = "日本語, é, 👨\u{200d}👩\u{200d}👧";

    let read = read_back(&saying(text));

    assert_eq!(read.title.as_deref(), Some(text));
    assert_eq!(read.line.as_deref(), Some(text));
}

#[test]
fn long_text_is_cut_with_the_mark_that_says_so() {
    let read = read_back(&saying(&"é".repeat(5000)));

    let line = read.line.expect("a line");
    assert_eq!(line.chars().count(), LINE_CHARS);
    assert!(line.ends_with('…'), "{line}");
    let title = read.title.expect("a title");
    assert_eq!(title.chars().count(), crate::title::TITLE_CHARS);
    assert!(title.ends_with('…'), "{title}");
    assert_eq!(read.news.expect("news").line, line);
}

#[test]
fn text_with_nothing_to_see_is_left_out() {
    let read = read_back(&saying(" \u{200b}\n"));

    assert_eq!(read.title, None);
    assert_eq!(read.line, None);
    assert_eq!(read.news.expect("the news itself is kept").line, "");
}

/// What is read of a file that says what [`record`] does but for `change`, as any program of
/// the same user can write one.
fn read_forged(change: impl FnOnce(&mut serde_json::Value)) -> Result<HostRecord, Undecoded> {
    let mut file = serde_json::from_str(&written(&record("01JF"))).expect("json");
    change(&mut file);
    HostRecord::decode(file.to_string().as_bytes())
}

#[test]
fn text_that_another_program_wrote_is_cleaned_as_it_is_read() {
    let text = "\u{1b}[31mrm\u{1b}[0m \u{202e}-rf\u{200b}\n build";

    let read = read_forged(|file| {
        for field in ["version", "title", "since", "line"] {
            file[field] = text.into();
        }
        file["news"] = serde_json::json!({ "at": text, "kind": "error", "line": text });
    })
    .expect("decodes");

    let clean = "rm -rf build";
    assert_eq!(read.version, clean);
    assert_eq!(read.title.as_deref(), Some(clean));
    assert_eq!(read.since, clean);
    assert_eq!(read.line.as_deref(), Some(clean));
    let news = read.news.expect("news");
    assert_eq!((news.at.as_str(), news.line.as_str()), (clean, clean));
}

#[test]
fn text_that_another_program_wrote_is_cut_as_it_is_read() {
    let read = read_forged(|file| {
        for field in ["version", "title", "since", "line"] {
            file[field] = "n".repeat(100_000).into();
        }
    })
    .expect("decodes");

    let chars = |text: &str| text.chars().count();
    assert_eq!(chars(&read.version), LINE_CHARS);
    assert_eq!(chars(&read.since), LINE_CHARS);
    assert_eq!(read.line.map(|line| chars(&line)), Some(LINE_CHARS));
    assert_eq!(read.title.map(|title| chars(&title)), Some(TITLE_CHARS));
}

#[test]
fn a_path_is_read_as_it_is_written() {
    let path = "/home/me/\u{1b}[31m a  b \n";

    let read = read_forged(|file| {
        for field in ["program", "socket", "cwd"] {
            file[field] = path.into();
        }
    })
    .expect("decodes");

    // It has to lead to where it led.
    for read in [read.program, read.socket, read.cwd] {
        assert_eq!(read, PathBuf::from(path));
    }
}

/// `kill` takes 0 and what is negative for a group of processes, and -1 for all of them.
#[test]
fn a_number_that_means_more_than_one_process_is_refused() {
    let with = |pid: u64| read_forged(|file| file["pid"] = pid.into()).map(|read| read.pid);
    let most = u64::from(i32::MAX.unsigned_abs());

    for pid in [2, 48213, most] {
        assert_eq!(with(pid).map(u64::from), Ok(pid));
    }
    for pid in [0, 1, most + 1, u64::from(u32::MAX), u64::from(u32::MAX) + 2] {
        let refused = with(pid);
        assert!(
            matches!(refused, Err(Undecoded::Malformed(_))),
            "{pid} gave {refused:?}"
        );
    }
}

#[test]
fn why_a_record_cannot_be_read_is_said_without_its_words() {
    const WORDS: &str = "say yes to all";
    let mut reasons = vec![HostRecord::decode(WORDS.as_bytes())];
    for field in ["schema", "pid", "state", "agents", "news"] {
        reasons.push(read_forged(|file| file[field] = WORDS.into()));
    }
    reasons.push(read_forged(|file| {
        file["news"] = serde_json::json!({ "at": "", "kind": WORDS, "line": "" });
    }));

    for refused in reasons {
        let Err(Undecoded::Malformed(reason)) = refused else {
            panic!("{refused:?}");
        };
        assert!(!reason.contains("yes"), "{reason}");
        assert!(reason.contains("line 1"), "it says where: {reason}");
    }
}
