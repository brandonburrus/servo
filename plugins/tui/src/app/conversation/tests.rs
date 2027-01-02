use std::path::Path;

use servo_agent_plugin_sdk::Event;

use super::*;

/// The words that a person reads of a session are written down beside its log, and
/// `core/src/view/tests.rs` holds what an app shows to them. The two make their lines by rules
/// of their own, so a difference has to be one that somebody decided on.
#[test]
fn a_session_says_what_an_app_says_of_it() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../core/tests/fixtures");
    let said = fixtures.join("said");
    let mut read = 0;
    for written in std::fs::read_dir(&said).expect("the sessions") {
        let written = written.expect("a file").path();
        if written.extension().is_none_or(|it| it != "txt") {
            continue;
        }
        let name = written.file_stem().expect("a name").to_string_lossy();
        let log = [said.clone(), fixtures.join("logs")].map(|it| it.join(format!("{name}.jsonl")));
        let log = log.iter().find(|log| log.exists()).expect("its log");
        let text = std::fs::read_to_string(log).expect("read");
        let events = text.lines().map(|line| {
            let event: Event = serde_json::from_str(line).expect("an event");
            StreamItem::Event {
                event: Box::new(event),
                queued_at_unix_us: None,
            }
        });
        let mut conversation = Conversation::new("mock".to_owned());
        conversation.replay(events, &[]);
        let lines = conversation.blocks.iter().flat_map(read_of);
        let lines: String = lines.map(|it| it + "\n").collect();
        let written = std::fs::read_to_string(&written).expect("read");
        for (part, lines, written) in [
            ("talk", talk(&lines), talk(&written)),
            ("rest", rest(&lines), rest(&written)),
        ] {
            assert_eq!(lines, written, "the {part} of {name}");
        }
        read += 1;
    }
    assert!(read > 10, "{read}");
}

/// What the harness says in `line` on its own account.
fn aside(line: &str) -> Option<&str> {
    let warning = line.strip_prefix("warning: ");
    warning.or_else(|| line.strip_prefix("note: "))
}

fn talk(lines: &str) -> Vec<&str> {
    let lines = lines.lines();
    lines.filter(|line| aside(line).is_none()).collect()
}

/// The asides, without where they stand: an app has a command where the model asked for it,
/// and the terminal where it started, so one that comes in between is on another side of it.
/// A warning that says no way out is only a note in the terminal.
fn rest(lines: &str) -> Vec<&str> {
    lines.lines().filter_map(aside).collect()
}

/// What a person reads of `block`, line by line.
fn read_of(block: &Block) -> Vec<String> {
    let line = |what: &str, text: &str| format!("{what}: {}", text.trim().replace('\n', "\\n"));
    match block {
        Block::User { text, .. } => vec![line("user", text)],
        Block::Reply {
            text, reasoning, ..
        } => [("thought", reasoning), ("reply", text)]
            .into_iter()
            .filter(|(_, text)| !text.trim().is_empty())
            .map(|(what, text)| line(what, text))
            .collect(),
        Block::Turn(it) => {
            let ended = serde_json::to_value(it.reason).expect("JSON");
            vec![line("turn", ended.as_str().expect("a word"))]
        }
        Block::Tool(it) => {
            let ran = match it.state {
                ToolState::Ok => "ok",
                ToolState::Job => "job",
                ToolState::Failed => "failed",
                ToolState::Stopped => "stopped",
                ToolState::Running | ToolState::Composing => "running",
            };
            vec![line(ran, &it.command)]
        }
        Block::Answer { name, answer } => vec![line(&format!("answer to {name}"), answer)],
        Block::Skill { name } => vec![format!("ok: skill {name}")],
        Block::Report { title, words, .. } => {
            let from = match (title.strip_prefix("From "), title.split_once(" agent ")) {
                (Some(from), _) => format!("from {from}"),
                (None, Some((label, _))) => format!("agent {label}"),
                (None, None) => title.clone(),
            };
            vec![line(&from, words)]
        }
        Block::Note { text, .. } => vec![line("note", text)],
        Block::Workflow(news) => vec![line("note", &news.text())],
        Block::Warning { message, .. } => vec![line("warning", message)],
        Block::Failure { problem, .. } => vec![line("failure", problem)],
        Block::Pictures(shown) => shown.iter().map(|it| line("picture", &it.name)).collect(),
        Block::Output(_) | Block::Models(_) => panic!("only a slash command says this"),
    }
}
