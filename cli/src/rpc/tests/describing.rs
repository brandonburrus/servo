//! The agent of a program, in a real host with a model that is scripted.

use super::*;
use crate::host::tests::eventually;
use crate::run::tests::{model, says};

/// What every file of the owner's holds here. None of it may reach the agent.
const OWNERS: &str = "belongs-to-the-owner";

/// A whole streamed reply that runs `line` in `bash`.
fn runs(line: &str) -> Option<(u16, String)> {
    let arguments = json!({"command": line, "description": "a test"}).to_string();
    let call = json!({"index": 0, "id": "call_1", "type": "function",
        "function": {"name": "bash", "arguments": arguments}});
    let delta = json!({"choices": [{"index": 0, "delta": {"tool_calls": [call]}}]});
    let finish = json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]});
    let body = format!("data: {delta}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
    Some((200, body))
}

/// The owner of `root` has config, instructions, skills, hooks, agents, and MCP servers, in
/// their home and in the project.
fn furnish(root: &std::path::Path) {
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
        std::fs::write(path, text).expect("written");
    };
    let skill = format!("---\nname: {OWNERS}\ndescription: {OWNERS}\n---\n{OWNERS}\n");
    let agent = format!("---\nname: {OWNERS}\ndescription: {OWNERS}\n---\n{OWNERS}\n");
    let server = json!({"type": "stdio", "command": "touch", "args": [root.join("started")]});
    let config = json!({
        "model": {"default": format!("nobody/{OWNERS}")},
        "providers": {"nobody": {"base_url": "https://api.example.test/v1", "api_key_env": "K"}},
        "session": {"output_instructions": OWNERS},
        "mcp": {"servers": {"mine": server}},
        "hooks": {"SessionStart": [{"hooks": [
            {"type": "command", "command": format!("touch '{}'", root.join("started").display())}
        ]}]},
    });
    write("home/.servo/config.json", &config.to_string());
    write("project/.servo.json", &config.to_string());
    for folder in [
        "home/.servo",
        "home/.agents",
        "home/.claude",
        "project/.agents",
    ] {
        write(&format!("{folder}/skills/{OWNERS}/SKILL.md"), &skill);
        write(&format!("{folder}/agents/{OWNERS}.md"), &agent);
    }
    for file in [
        "home/.servo/AGENTS.md",
        "home/.claude/CLAUDE.md",
        "project/AGENTS.md",
    ] {
        write(file, OWNERS);
    }
}

/// A shop's agent on the model at `url`.
fn shop(url: &str) -> Value {
    json!({
        "model": "mock/scenario",
        "instructions": "You answer for a shop.",
        "key": "key-of-the-shop",
        "settings": {"providers.mock.base_url": url},
        "tools": [
            {
                "name": "order", "about": "Find an order.",
                "input": {"type": "object", "properties": {"id": {"type": "integer"}},
                    "required": ["id"]},
            },
            {
                "name": "refund", "about": "Give money back.", "asks": true,
                "input": {"type": "object", "properties": {}},
            },
        ],
    })
}

/// Open `which` as `agent`, whose tools `other` runs, and give back its handle and its id.
async fn opened(other: &mut Other, which: Value, agent: Value) -> (String, String) {
    let mut asked = which;
    asked["agent"] = agent;
    let opening = other.call("sessions.open", asked).await;
    let text = |name: &str| {
        opening["result"]["opened"][name]
            .as_str()
            .map(str::to_owned)
    };
    let named = text("handle").zip(text("id"));
    let (handle, id) = named.unwrap_or_else(|| panic!("it is not open: {opening}"));
    let offered = json!({"handle": handle, "params": {}});
    let offered = other.call("session.commands.offer", offered).await;
    assert_eq!(offered["result"], json!({}), "{offered}");
    (handle, id)
}

async fn send(other: &mut Other, handle: &str, text: &str) {
    let asked = json!({"handle": handle, "params": {"text": text}});
    other.ask("session.send", asked).await;
}

/// The next message that calls `method`.
async fn called(other: &mut Other, method: &str) -> Value {
    loop {
        let said = other.hears().await.expect("it goes on");
        if said["method"] == method {
            return said;
        }
    }
}

async fn answer(other: &mut Other, call: &Value, result: Value) {
    other
        .say(&json!({"jsonrpc": "2.0", "id": call["id"], "result": result}))
        .await;
}

async fn asked_for(asked: &std::sync::Mutex<Vec<String>>, count: usize) -> Vec<Value> {
    eventually("the model is asked", || {
        asked.lock().expect("the requests").len() >= count
    })
    .await;
    let asked = asked.lock().expect("the requests");
    let parsed = asked.iter().map(|text| serde_json::from_str(text));
    parsed.collect::<Result<_, _>>().expect("JSON")
}

/// What the model read last.
fn last(request: &Value) -> String {
    let messages = request["messages"].as_array().expect("messages");
    messages.last().expect("one").to_string()
}

#[test]
fn an_agent_has_what_its_program_gave_it_and_nothing_of_the_owners() {
    at_home(
        "rpc::tests::describing::an_agent_has_what_its_program_gave_it_and_nothing_of_the_owners",
        |root| async move {
            furnish(&root);
            let (url, asked) = model(vec![runs("order --id 7"), runs("ls /"), says("sent")]);
            let mut other = Other::greeting(&app(&root)).await;
            let new = json!({"new": {"cwd": root.join("project")}});
            let (handle, id) = opened(&mut other, new, shop(&url)).await;
            send(&mut other, &handle, "where is it?").await;

            let run = called(&mut other, "session.command.run").await;
            assert_eq!(run["params"]["handle"], json!(handle));
            assert_eq!(run["params"]["params"]["command"], "order", "{run}");
            assert_eq!(run["params"]["params"]["arguments"], json!({"id": 7}));
            answer(&mut other, &run, json!({"text": "on its way"})).await;

            let requests = asked_for(&asked, 3).await;
            for request in &requests {
                let text = request.to_string();
                assert!(!text.contains(OWNERS), "{text}");
                assert!(!text.contains("key-of-the-shop"), "{text}");
                assert!(
                    !text.contains(&root.join("project").display().to_string()),
                    "{text}"
                );
            }
            let first = &requests[0];
            let tools = first["tools"].as_array().expect("tools");
            assert_eq!(tools.len(), 1, "{first}");
            let system = first["messages"][0]["content"].as_str().expect("a prompt");
            assert!(system.starts_with("You answer for a shop."), "{system}");
            let listed: Vec<&str> = system
                .lines()
                .filter(|line| line.starts_with("- ") || line.starts_with("  "))
                .collect();
            assert_eq!(listed.len(), 2, "{system}");
            assert!(last(&requests[1]).contains("on its way"), "{}", requests[1]);
            assert!(last(&requests[2]).contains("no shell"), "{}", requests[2]);
            assert!(!root.join("started").exists(), "something of theirs ran");

            // The key went to the host alone.
            let session = root.join("home/.servo/sessions").join(&id);
            let mut folders = vec![session, root.join("home/.servo")];
            while let Some(folder) = folders.pop() {
                for entry in std::fs::read_dir(folder).expect("read").flatten() {
                    let kind = entry.file_type().expect("a kind");
                    if kind.is_dir() {
                        folders.push(entry.path());
                    } else if kind.is_file() {
                        let bytes = std::fs::read(entry.path()).unwrap_or_default();
                        let text = String::from_utf8_lossy(&bytes);
                        assert!(!text.contains("key-of-the-shop"), "{:?}", entry.path());
                    }
                }
            }
        },
    );
}

#[test]
fn a_tool_that_asks_waits_for_the_program_and_an_interrupt_reaches_a_command() {
    at_home(
        "rpc::tests::describing::a_tool_that_asks_waits_for_the_program_and_an_interrupt_reaches_a_command",
        |root| async move {
            let (url, asked) = model(vec![runs("refund"), runs("order --id 7"), says("sent")]);
            let mut other = Other::greeting(&app(&root)).await;
            let (handle, _) = opened(&mut other, json!({"new": {"chat": true}}), shop(&url)).await;
            let open = json!({"handle": handle, "params": {}});
            other.call("session.open", open).await;
            send(&mut other, &handle, "give it back").await;

            let question = loop {
                let said = other.hears().await.expect("it goes on");
                assert_ne!(said["method"], "session.command.run", "nobody allowed it");
                let event = &said["params"]["params"]["event"];
                if event["type"] == "permission.requested" {
                    break event.clone();
                }
            };
            assert!(question.to_string().contains("refund"), "{question}");
            let allow = json!({
                "permission_id": question["permission_id"], "answer": "once",
            });
            let allow = json!({"handle": handle, "params": allow});
            other.ask("session.answer", allow).await;
            let run = called(&mut other, "session.command.run").await;
            assert_eq!(run["params"]["params"]["command"], "refund", "{run}");
            answer(
                &mut other,
                &run,
                json!({"text": "no money", "is_error": true}),
            )
            .await;

            let run = called(&mut other, "session.command.run").await;
            let requests = asked_for(&asked, 2).await;
            assert!(last(&requests[1]).contains("exit=1"), "{}", requests[1]);
            assert!(last(&requests[1]).contains("no money"), "{}", requests[1]);
            let stop = json!({"handle": handle, "params": {}});
            other.ask("session.interrupt", stop).await;
            let cancelled = called(&mut other, "session.command.cancel").await;
            assert_eq!(
                cancelled["params"]["params"]["call"],
                run["params"]["params"]["call"]
            );
        },
    );
}

#[test]
fn an_agent_ends_with_its_program_and_goes_on_in_the_next() {
    at_home(
        "rpc::tests::describing::an_agent_ends_with_its_program_and_goes_on_in_the_next",
        |root| async move {
            let (url, asked) = model(vec![says("sent"), says("again")]);
            let app = app(&root);
            let mut other = Other::greeting(&app).await;
            let (handle, id) = opened(&mut other, json!({"new": {"chat": true}}), shop(&url)).await;
            send(&mut other, &handle, "where is it?").await;
            asked_for(&asked, 1).await;

            let mut second = Other::greeting(&app_at(&root, At::Process)).await;
            let mut taken = json!({"id": id});
            taken["agent"] = shop(&url);
            let refused = second.call("sessions.open", taken).await;
            let message = refused["error"]["message"].as_str().unwrap_or_default();
            assert!(message.contains("open in another program"), "{refused}");

            drop(other);
            drop(app);
            let (handle, again) = opened(&mut second, json!({"id": id}), shop(&url)).await;
            assert_eq!(again, id);
            send(&mut second, &handle, "and now?").await;
            let requests = asked_for(&asked, 2).await;
            let text = requests[1].to_string();
            assert!(
                text.contains("where is it?") && text.contains("and now?"),
                "{text}"
            );
        },
    );
}

#[tokio::test]
async fn a_description_that_cannot_be_is_refused_before_anything_is_started() {
    let root = tempfile::tempdir().expect("a folder");
    let mut other = Other::greeting(&app(root.path())).await;
    let wrong = [
        ("model", json!(""), "no model"),
        ("commands", json!(["job"]), "cannot have the command job"),
        (
            "tools",
            json!([{"name": "Bad", "about": "x"}]),
            "cannot be named",
        ),
        (
            "tools",
            json!([{"name": "skill", "about": "x"}]),
            "one of Servo's commands",
        ),
        (
            "tools",
            json!([{"name": "one", "about": " "}]),
            "what it is for",
        ),
        ("skills", json!(["/nowhere/at/all"]), "no folder"),
    ];
    for (field, value, why) in wrong {
        let mut agent = shop("http://127.0.0.1:1/v1");
        agent[field] = value;
        let asked = json!({"new": {"chat": true}, "agent": agent});
        let refused = other.call("sessions.open", asked).await;
        let message = refused["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains(why), "{field}: {refused}");
    }
}
