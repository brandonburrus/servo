//! Files attached to a task: what reaches the model, what the log keeps, and what
//! a resume, an inspection and a fork do with it afterwards.
//!
//! The behavior is a property of the whole journey through real processes (the
//! flag, the blob store, the encoder, the log, and the readers of that log), so it
//! lives here rather than in the unit tests that prove each step alone.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply, ToolCall};

/// The smallest PNG there is: one black pixel.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x3a, 0x7e, 0x9b,
    0x55, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x00, 0x00, 0x00,
    0x02, 0x00, 0x01, 0x48, 0xaf, 0xa4, 0x71, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

const PDF: &[u8] = b"%PDF-1.4\n1 0 obj<</Type/Catalog>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n";

fn reply(text: &str) -> Reply {
    Reply {
        assert: Assert::default(),
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }
}

/// A scratch directory holding `shot.png` and `spec.pdf`.
fn scratch() -> tempfile::TempDir {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    std::fs::write(scratch.path().join("shot.png"), PNG).expect("the image");
    std::fs::write(scratch.path().join("spec.pdf"), PDF).expect("the pdf");
    scratch
}

fn servo(cwd: &Path, mock: &Mock, args: &[&str]) -> Output {
    harness::command(cwd, &mock.base_url())
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("servo runs")
}

fn succeeded(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Every session directory the store under `cwd` holds, newest last by name.
fn sessions(cwd: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(cwd.join(".servo/sessions"))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.join("meta.json").is_file())
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

fn id_of(session: &Path) -> String {
    session
        .file_name()
        .expect("a directory has a name")
        .to_string_lossy()
        .into_owned()
}

fn events(session: &Path) -> Vec<Value> {
    std::fs::read_to_string(session.join("events.jsonl"))
        .expect("the log")
        .lines()
        .map(|line| serde_json::from_str(line).expect("a record"))
        .collect()
}

fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["type"] == kind)
        .collect()
}

fn image_url(bytes: &[u8]) -> Value {
    json!({
        "type": "image_url",
        "image_url": { "url": format!("data:image/png;base64,{}", BASE64.encode(bytes)) }
    })
}

/// The width and height of a PNG in a request.
fn size_of_picture(part: &Value) -> (u32, u32) {
    let url = part["image_url"]["url"].as_str().expect("a picture");
    let data = url.strip_prefix("data:image/png;base64,").expect("a PNG");
    let bytes = BASE64.decode(data).expect("base64");
    let number = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
    (number(16), number(20))
}

fn pdf_file(name: &str, bytes: &[u8]) -> Value {
    json!({
        "type": "file",
        "file": {
            "filename": name,
            "file_data": format!("data:application/pdf;base64,{}", BASE64.encode(bytes))
        }
    })
}

/// A user config, which is where a model's declared inputs live: they are
/// user-only, so a project file could not say them.
fn declare(cwd: &Path, parts: &Value) {
    std::fs::create_dir_all(cwd.join(".servo")).expect("the user config directory");
    std::fs::write(
        cwd.join(".servo/config.json"),
        json!({ "providers": { "mock": { "capabilities": { "parts": parts } } } }).to_string(),
    )
    .expect("the config");
}

/// `inspect request` re-encodes the stored request from the log and the blobs and
/// says whether it reproduced the bytes that were sent.
fn inspected(cwd: &Path, mock: &Mock, session: &str, seq: u64) -> String {
    let output = servo(
        cwd,
        mock,
        &["session", "inspect", "request", session, &seq.to_string()],
    );
    let stdout = succeeded(&output);
    assert!(
        stdout.contains("the replayed bytes match the record"),
        "{stdout}"
    );
    stdout
}

/// The primary journey: attach two files to a task, see them reach the model in
/// order ahead of the words, keep them across a resume, and have the stored
/// request replay to the bytes that went out, in the session and in a fork.
#[test]
fn files_attached_to_a_task_reach_the_model_and_survive_a_resume_an_inspect_and_a_fork() {
    let scratch = scratch();
    let mock = Mock::start(vec![reply("a picture and a document"), reply("still both")]);

    let first = servo(
        scratch.path(),
        &mock,
        &[
            "run",
            "--attach",
            "shot.png",
            "--attach",
            "spec.pdf",
            "describe both",
        ],
    );
    assert!(succeeded(&first).contains("a picture and a document"));

    let content = json!([
        image_url(PNG),
        pdf_file("spec.pdf", PDF),
        { "type": "text", "text": "describe both" }
    ]);
    assert_eq!(mock.requests()[0]["messages"][1]["content"], content);

    // The log holds references, the store holds the bytes.
    let [session] = sessions(scratch.path()).try_into().expect("one session");
    let log = events(&session);
    let [message] = of_type(&log, "user.message")[..] else {
        panic!("one user message: {log:?}");
    };
    let parts = message["content"].as_array().expect("parts");
    assert_eq!(parts.len(), 3, "{parts:?}");
    assert_eq!(parts[0]["type"], "image");
    assert_eq!(parts[0]["media_type"], "image/png");
    assert_eq!(parts[0]["name"], "shot.png");
    assert_eq!(parts[1]["type"], "document");
    assert_eq!(parts[1]["media_type"], "application/pdf");
    assert_eq!(parts[1]["name"], "spec.pdf");
    assert_eq!(parts[2]["text"], "describe both");
    let stored = |part: &Value| {
        let blob = part["blob"].as_str().expect("a blob reference");
        let hex = blob.strip_prefix("sha256:").expect("a content address");
        std::fs::read(session.join("blobs").join(hex)).expect("the blob")
    };
    assert_eq!(stored(&parts[0]), PNG);
    assert_eq!(stored(&parts[1]), PDF);

    // A resume starts with references only and sends the files again.
    let resumed = servo(scratch.path(), &mock, &["run", "-r", "and now?"]);
    assert!(succeeded(&resumed).contains("still both"));
    let second = &mock.requests()[1]["messages"];
    assert_eq!(second[1]["content"], content, "the files came back");
    assert_eq!(second[3]["content"], "and now?");

    // Both stored requests replay to the bytes that were sent.
    let log = events(&session);
    let requests: Vec<u64> = of_type(&log, "model.request")
        .iter()
        .map(|event| event["seq"].as_u64().expect("a seq"))
        .collect();
    assert_eq!(requests.len(), 2);
    let id = id_of(&session);
    let body = inspected(scratch.path(), &mock, &id, requests[0]);
    assert!(body.contains("data:image/png;base64,"), "{body}");
    inspected(scratch.path(), &mock, &id, requests[1]);

    // A fork holds its own copy of the files, so its requests replay too.
    let forked = servo(scratch.path(), &mock, &["session", "fork", &id]);
    let stdout = succeeded(&forked);
    let fork = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Resume with: servo session resume "))
        .unwrap_or_else(|| panic!("the fork names how to resume it: {stdout}"))
        .to_owned();
    let fork_dir = sessions(scratch.path())
        .into_iter()
        .find(|path| id_of(path) == fork)
        .expect("the fork's directory");
    for part in &parts[..2] {
        let blob = part["blob"].as_str().expect("a blob reference");
        let hex = blob.strip_prefix("sha256:").expect("a content address");
        assert!(fork_dir.join("blobs").join(hex).is_file(), "{hex}");
    }
    inspected(scratch.path(), &mock, &fork, requests[0]);
    assert_eq!(mock.failures(), Vec::<String>::new());
}

fn runs(command: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: json!({ "command": command, "description": "Look" }),
        }],
        ..reply("")
    }
}

fn fixture(cwd: &Path, mock: &Mock, args: &[&str]) -> String {
    let output = harness::command_for("servo-fixture", cwd, &mock.base_url())
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    succeeded(&output)
}

/// A picture that a command hands over is kept with its result: the next request has it, and
/// so do a resume, an inspection and a fork.
#[test]
fn a_commands_picture_reaches_the_model_and_survives_a_resume_an_inspect_and_a_fork() {
    let scratch = scratch();
    let mock = Mock::start(vec![
        runs("hello --picture shot.png; hello --picture spec.pdf"),
        reply("one pixel"),
        reply("still one"),
    ]);
    let said = fixture(scratch.path(), &mock, &["run", "look at it"]);
    assert!(said.contains("one pixel"), "{said}");

    let sent = &mock.requests()[1]["messages"];
    let result = sent[3]["content"].as_str().expect("text");
    assert!(result.contains("here it is"), "{result}");
    assert!(
        result.contains("it is not a PNG"),
        "the PDF is refused: {result}"
    );
    let picture = &sent[4]["content"];
    assert_eq!(sent[4]["role"], "user");
    assert_eq!(size_of_picture(&picture[0]), (1, 1), "{picture}");
    assert_eq!(picture.as_array().map(Vec::len), Some(2), "{picture}");

    let said = fixture(scratch.path(), &mock, &["run", "-r", "and now?"]);
    assert!(said.contains("still one"), "{said}");
    assert_eq!(&mock.requests()[2]["messages"][4]["content"], picture);

    let [session] = sessions(scratch.path()).try_into().expect("one session");
    let log = events(&session);
    let finished = of_type(&log, "tool.finished")[0];
    assert_eq!(finished["parts"][0]["name"], "shot.png", "{finished}");
    let last = of_type(&log, "model.request")
        .last()
        .and_then(|event| event["seq"].as_u64())
        .expect("a request");
    let id = id_of(&session);
    let replays = |session: &str| {
        let request = ["session", "inspect", "request", session, &last.to_string()];
        let said = fixture(scratch.path(), &mock, &request);
        assert!(
            said.contains("the replayed bytes match the record"),
            "{said}"
        );
    };
    replays(&id);
    let forked = fixture(scratch.path(), &mock, &["session", "fork", &id]);
    let fork = forked
        .lines()
        .find_map(|line| line.strip_prefix("Resume with: servo-fixture session resume "))
        .or_else(|| {
            forked
                .lines()
                .find_map(|line| line.strip_prefix("Resume with: servo session resume "))
        })
        .unwrap_or_else(|| panic!("the fork names how to resume it: {forked}"));
    replays(fork);
    assert_eq!(mock.failures(), Vec::<String>::new());
}

/// The model opens a picture file by itself, and the next request has the picture.
#[test]
fn the_model_looks_at_a_picture_file() {
    let scratch = scratch();
    let mock = Mock::start(vec![
        runs("image view shot.png spec.pdf; echo exit=$?"),
        runs("image view --region 0,0,1,1 shot.png | cat; sh -c 'image view shot.png'"),
        runs("job start --name look -- image view shot.png; sleep 1; job logs 1"),
        reply("one pixel"),
    ]);
    let output = servo(scratch.path(), &mock, &["run", "look at it"]);
    assert!(succeeded(&output).contains("one pixel"), "{output:?}");

    let last = &mock.requests()[3]["messages"];
    let of_role = |role: &str| -> Vec<&Value> {
        let messages = last.as_array().expect("messages");
        messages.iter().filter(|it| it["role"] == role).collect()
    };
    let results = of_role("tool");
    let result = |index: usize| results[index]["content"].as_str().expect("text");
    assert!(
        result(0).contains(
            "shot.png: 1 x 1\nspec.pdf: not shown: it is a PDF, so convert it to a PNG first\nexit=1"
        ),
        "{}",
        result(0)
    );
    assert!(
        result(1).contains("shot.png: 1 x 1, region 0,0,1,1\nshot.png: 1 x 1\n"),
        "{}",
        result(1)
    );
    assert!(result(2).contains("not in a job"), "{}", result(2));
    // Beside the prompt there is a message with the pictures of each call that has some.
    let shown: Vec<usize> = of_role("user")
        .iter()
        .filter_map(|message| message["content"].as_array())
        .map(|parts| {
            parts
                .iter()
                .filter(|part| part["type"] == "image_url")
                .count()
        })
        .filter(|count| *count > 0)
        .collect();
    assert_eq!(shown, [1, 2], "{last}");
    assert_eq!(mock.failures(), Vec::<String>::new());
}

/// What the model shows the owner is kept as it was, also when the file is gone, and the
/// model is sent nothing of it.
#[test]
fn the_model_shows_the_owner_a_picture_file() {
    let scratch = scratch();
    let original = std::fs::read(scratch.path().join("shot.png")).expect("a picture");
    let mock = Mock::start(vec![
        runs("image show --compare shot.png -c Before shot.png; image show spec.pdf; rm shot.png"),
        runs("job start --name show -- image show shot.png; sleep 1; job logs 1"),
        reply("there it is"),
        reply("again"),
    ]);
    let output = servo(scratch.path(), &mock, &["run", "show me"]);
    assert!(succeeded(&output).contains("there it is"), "{output:?}");

    let requests = mock.requests();
    let sent = requests[2]["messages"].as_array().expect("messages");
    let results: Vec<&str> = sent
        .iter()
        .filter(|it| it["role"] == "tool")
        .map(|it| it["content"].as_str().expect("text"))
        .collect();
    assert!(
        results[0].contains(
            "shot.png: shown to the user, 1 x 1\nshot.png: shown to the user, 1 x 1\n\
             spec.pdf: not shown: it is a PDF"
        ),
        "{}",
        results[0]
    );
    assert!(results[1].contains("not in a job"), "{}", results[1]);
    assert!(!requests[2].to_string().contains("image_url"), "{sent:?}");

    let [session] = sessions(scratch.path()).try_into().expect("one session");
    let log = events(&session);
    let [shown] = of_type(&log, "pictures.shown")[..] else {
        panic!("one event holds both: {log:?}")
    };
    assert_eq!(shown["compare"], true, "{shown}");
    assert_eq!(shown["pictures"][0]["caption"], "Before", "{shown}");
    let blob = shown["pictures"][1]["blob"].as_str().expect("a blob");
    let blob = blob.strip_prefix("sha256:").expect("a hash");
    let kept = std::fs::read(session.join("blobs").join(blob)).expect("it is kept");
    assert_eq!(kept, original, "the file as it was");

    succeeded(&servo(scratch.path(), &mock, &["run", "-r", "and now?"]));
    assert_eq!(mock.failures(), Vec::<String>::new());
}

/// The prompt says nothing of `image view`. The model hears of it once a picture file is
/// named, and once only, also when the session goes on later.
#[test]
fn the_model_hears_of_image_once_there_is_a_picture() {
    let scratch = scratch();
    let mock = Mock::start(vec![
        runs("echo nothing yet"),
        runs("ls shot.png"),
        runs("ls shot.png"),
        reply("done"),
        reply("still done"),
    ]);
    succeeded(&servo(scratch.path(), &mock, &["run", "go"]));
    succeeded(&servo(
        scratch.path(),
        &mock,
        &["run", "-r", "and shot.png?"],
    ));

    let told: Vec<usize> = mock
        .requests()
        .iter()
        .map(|request| {
            let messages = request["messages"].as_array().expect("messages");
            let texts = messages.iter().filter(|it| it["role"] != "assistant");
            let text = |it: &Value| {
                it["content"]
                    .to_string()
                    .matches("image view <path>")
                    .count()
            };
            texts.map(text).sum()
        })
        .collect();
    assert_eq!(told, [0, 0, 1, 1, 1]);
    assert_eq!(mock.failures(), Vec::<String>::new());
}

/// What the model no longer has names nothing, also for a session that reads its log again.
#[test]
fn a_picture_that_was_dropped_is_not_told_of_after_a_resume() {
    let scratch = scratch();
    // The call with its output, and the note behind it.
    let drops = "context drop msg_4; context drop msg_5; context drop msg_6; echo dropped";
    let mock = Mock::start(vec![
        runs("ls shot.png"),
        runs(drops),
        reply("done"),
        reply("still done"),
    ]);
    succeeded(&servo(scratch.path(), &mock, &["run", "go"]));
    succeeded(&servo(scratch.path(), &mock, &["run", "-r", "go on"]));
    let last = mock.requests().last().expect("a request").to_string();
    assert!(last.contains("dropped"), "{last}");
    assert!(!last.contains("shot.png"), "{last}");
    assert!(!last.contains("image view <path>"), "{last}");
    assert_eq!(mock.failures(), Vec::<String>::new());
}

/// A model that is declared not to take pictures reads why, and nothing is stored. It hears
/// that it can show the user one, and can.
#[test]
fn a_model_that_cannot_see_reads_why_a_commands_picture_is_not_shown() {
    let scratch = scratch();
    declare(scratch.path(), &json!(["text"]));
    let mock = Mock::start(vec![
        runs("hello --picture shot.png"),
        runs("image view shot.png; image show shot.png"),
        reply("a pity"),
    ]);
    let said = fixture(scratch.path(), &mock, &["run", "look at it"]);
    assert!(said.contains("a pity"), "{said}");
    let sent = &mock.requests()[1]["messages"];
    let result = sent[3]["content"].as_str().expect("text");
    assert!(result.contains("image"), "{result}");
    assert!(!result.contains("here it is"), "{result}");
    assert_eq!(sent.as_array().map(Vec::len), Some(5), "{sent}");
    let note = sent[4]["content"].as_str().expect("text");
    assert!(note.contains("`image show <path>`"), "{note}");
    assert!(!note.contains("image view"), "{note}");
    let last = mock.requests()[2].to_string();
    assert!(last.contains("image view: "), "{last}");
    assert!(
        last.contains("shot.png: shown to the user, 1 x 1"),
        "{last}"
    );
    assert!(!last.contains("image_url"), "{last}");
}

/// A file that cannot be sent ends the run before a session exists for it: a
/// usage error with the remedy, no request, nothing stored.
#[test]
fn a_file_that_cannot_be_sent_ends_the_run_with_a_remedy_and_no_session() {
    let scratch = scratch();
    std::fs::write(scratch.path().join("notes.txt"), "just words").expect("a text file");
    std::fs::write(scratch.path().join("blank.png"), "").expect("an empty file");
    let mock = Mock::start(vec![reply("never asked")]);

    for (file, said) in [
        ("nope.png", "could not be read"),
        (
            "notes.txt",
            "is not a PNG, JPEG, GIF, WebP, PDF, WAV, or MP3 file",
        ),
        ("blank.png", "is empty"),
        (".", "is not a file"),
    ] {
        let output = servo(
            scratch.path(),
            &mock,
            &["run", "--attach", file, "describe"],
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{file}: {output:?}");
        assert!(stderr.contains(said), "{file}: {stderr}");
    }
    let output = servo(scratch.path(), &mock, &["run", "--attach"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("--attach takes a file"),
        "{output:?}"
    );
    assert_eq!(mock.received(), 0, "the model was never asked");
    assert_eq!(sessions(scratch.path()), Vec::<PathBuf>::new());
}

/// A config that says what a model takes is believed: a kind it leaves out is
/// refused before anything is stored, and one it lists goes through.
#[test]
fn a_kind_the_config_rules_out_is_refused_before_a_session_is_made() {
    let scratch = scratch();
    declare(scratch.path(), &json!(["text", "image"]));
    let mock = Mock::start(vec![reply("an image is fine")]);

    let refused = servo(
        scratch.path(),
        &mock,
        &["run", "--attach", "spec.pdf", "read it"],
    );
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(
        stderr.contains("provider mock model scenario is declared not to accept pdf input"),
        "{stderr}"
    );
    assert!(stderr.contains("capabilities.parts"), "{stderr}");
    assert_eq!(mock.received(), 0);
    assert_eq!(sessions(scratch.path()), Vec::<PathBuf>::new());

    let taken = servo(
        scratch.path(),
        &mock,
        &["run", "--attach", "shot.png", "look"],
    );
    assert!(succeeded(&taken).contains("an image is fine"));
    assert_eq!(
        mock.requests()[0]["messages"][1]["content"][0],
        image_url(PNG)
    );
}

/// A session whose model the config now says takes text only still has the file in
/// its history. The model reads a note where it was, the person is told, the log
/// keeps the file, and the request that went out replays from what it recorded.
#[test]
fn a_file_already_in_the_history_becomes_a_note_for_a_model_that_takes_text_only() {
    let scratch = scratch();
    let mock = Mock::start(vec![reply("a picture"), reply("no picture here")]);
    succeeded(&servo(
        scratch.path(),
        &mock,
        &["run", "--attach", "shot.png", "what is this?"],
    ));

    declare(scratch.path(), &json!([]));
    succeeded(&servo(scratch.path(), &mock, &["run", "-r", "and now?"]));

    let sent = &mock.requests()[1];
    assert_eq!(
        sent["messages"][1]["content"],
        json!([
            { "type": "text", "text": "[image shot.png omitted: model scenario does not accept images]" },
            { "type": "text", "text": "what is this?" }
        ])
    );
    assert!(!sent.to_string().contains("data:image"), "{sent}");

    let [session] = sessions(scratch.path()).try_into().expect("one session");
    let log = events(&session);
    let warnings: Vec<&Value> = of_type(&log, "session.warning")
        .into_iter()
        .filter(|event| event["code"] == "attachments")
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0]["message"]
            .as_str()
            .expect("a message")
            .contains("left out of the request"),
        "{warnings:?}"
    );
    // The log still holds the picture, and the request that left it out replays.
    let [first, _] = of_type(&log, "user.message")[..] else {
        panic!("two user messages: {log:?}");
    };
    assert_eq!(first["content"][0]["type"], "image");
    let requests = of_type(&log, "model.request");
    let seq = requests[1]["seq"].as_u64().expect("a seq");
    assert!(
        requests[1]["messages_blob"].is_string(),
        "{:?}",
        requests[1]
    );
    inspected(scratch.path(), &mock, &id_of(&session), seq);
}

/// An endpoint that turns a request with a file away, for a model nobody said
/// refuses files, earns one hint at the place the person can act on it.
#[test]
fn an_endpoint_refusing_a_file_points_at_the_declaration() {
    let scratch = scratch();
    let mut refusal = reply("");
    refusal.text = None;
    refusal.status = Some(400);
    let mock = Mock::start(vec![refusal]);

    let output = servo(
        scratch.path(),
        &mock,
        &["run", "--attach", "shot.png", "what is this?"],
    );

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let [session] = sessions(scratch.path()).try_into().expect("one session");
    let log = events(&session);
    let hints: Vec<&Value> = of_type(&log, "session.warning")
        .into_iter()
        .filter(|event| event["code"] == "attachments")
        .collect();
    assert_eq!(hints.len(), 1, "{log:?}");
    let message = hints[0]["message"].as_str().expect("a message");
    assert!(message.contains("capabilities.parts"), "{message}");
    assert!(message.contains("scenario"), "{message}");
}
