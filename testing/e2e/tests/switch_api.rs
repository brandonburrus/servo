//! One session across two provider APIs. What the model thought on one of them has
//! no place in a request to the other, and is there again after switching back.

#![cfg(unix)]

use std::path::Path;

use serde_json::{Value, json};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::{Mock, generate_content, interactions, messages, responses};
use servo_agent_e2e::common::scenario::Reply;

fn configure(home: &Path, mock: &Mock, api: &str) {
    let provider =
        |api: &str| json!({"api": api, "base_url": mock.base_url(), "api_key_env": "MOCK_API_KEY"});
    let config = json!({
        "model": {"default": "first/thinker"},
        "providers": {"first": provider(api), "second": provider("chat_completions")},
    });
    std::fs::create_dir_all(home.join(".servo")).expect("the servo home");
    std::fs::write(home.join(".servo/config.json"), config.to_string()).expect("the config");
}

fn succeeds(home: &Path, args: &[&str]) {
    let output = harness::command(home, "")
        .env_remove("SERVO_MODEL")
        .env_remove("SERVO_BASE_URL")
        .env_remove("SERVO_API_KEY_ENV")
        .args(args)
        .output()
        .expect("servo runs");
    assert!(
        output.status.success(),
        "servo {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn thinks(thought: &str, text: &str) -> Reply {
    Reply {
        reasoning: Some(thought.to_owned()),
        text: Some(text.to_owned()),
        ..Reply::default()
    }
}

/// The keys of the assistant messages in a Chat Completions request.
fn reply_keys(request: &Value) -> Vec<Vec<&str>> {
    request["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter(|message| message["role"] == "assistant")
        .map(|message| {
            let message = message.as_object().expect("a message");
            message.keys().map(String::as_str).collect()
        })
        .collect()
}

type SignatureOf = fn(&str) -> String;

#[test]
fn a_chat_completions_model_is_not_sent_what_another_api_s_model_thought() {
    let signs: [(&str, SignatureOf); 4] = [
        ("messages", messages::signature_of),
        ("responses", responses::encrypted),
        ("generate_content", generate_content::signature_of),
        ("interactions", interactions::signature_of),
    ];
    for (api, signature_of) in signs {
        let home = tempfile::tempdir().expect("a scratch directory");
        let mock = Mock::start(vec![
            thinks("weigh it up", "One."),
            Reply {
                text: Some("Two.".to_owned()),
                ..Reply::default()
            },
            thinks("again", "Three."),
        ]);
        configure(home.path(), &mock, api);

        succeeds(home.path(), &["run", "first"]);
        succeeds(home.path(), &["run", "-r", "-m", "second/plain", "second"]);
        succeeds(home.path(), &["run", "-r", "-m", "first/thinker", "third"]);
        assert_eq!(mock.failures(), Vec::<String>::new(), "{api}");

        let requests = mock.requests();
        assert_eq!(requests.len(), 3, "{api}");
        assert_eq!(reply_keys(&requests[1]), [["content", "role"]], "{api}");
        assert!(
            !requests[1].to_string().contains("weigh it up"),
            "{api}: {}",
            requests[1]
        );
        assert!(
            requests[2]
                .to_string()
                .contains(&signature_of("weigh it up")),
            "{api}: {}",
            requests[2]
        );
    }
}
