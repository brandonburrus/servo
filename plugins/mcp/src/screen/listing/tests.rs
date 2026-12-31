use std::path::PathBuf;

use serde_json::json;
use servo_agent_sdk::PageContent;

use super::*;
use crate::config::ValueSource;
use crate::offers::ArgumentInfo;
use crate::screen::tests::text_of;
use crate::testing;

fn tool(value: Value) -> Tool {
    serde_json::from_value(value).expect("a tool")
}

fn shown(name: &str, state: State) -> Shown {
    let entry = testing::entry(name, ConfigScope::User, "/home/me/.servo/config.json");
    Shown {
        entry,
        group: state.group().unwrap_or(Group::Ready),
        state,
        offers: Arc::default(),
        logged_in: false,
        also_in: Vec::new(),
    }
}

fn github() -> Shown {
    let search = tool(json!({
        "name": "search_issues",
        "description": "Search issues in a repository.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "What to look for." },
                "state": { "enum": ["open", "closed"] },
                "labels": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["query"]
        },
        "annotations": { "readOnlyHint": true }
    }));
    let comment = tool(json!({
        "name": "add_comment",
        "inputSchema": { "type": "object" },
        "annotations": { "readOnlyHint": false }
    }));
    let review = PromptInfo {
        name: "review".to_owned(),
        description: "Review a pull request.".to_owned(),
        arguments: vec![
            ArgumentInfo {
                name: "number".to_owned(),
                description: "The pull request.".to_owned(),
                required: true,
            },
            ArgumentInfo {
                name: "focus".to_owned(),
                ..ArgumentInfo::default()
            },
        ],
        ..PromptInfo::default()
    };
    let resource = |uri: &str, name: &str, template| ResourceInfo {
        uri: uri.to_owned(),
        name: name.to_owned(),
        template,
        ..ResourceInfo::default()
    };
    let mut github = shown("github", State::Ready(Arc::new(vec![search, comment])));
    github.offers = Arc::new(Offers {
        prompts: vec![review],
        resources: vec![
            resource("guide://two words", "Money", false),
            resource("api://{name}", "Any page", true),
        ],
    });
    github
}

fn listing(servers: Vec<Shown>) -> Listing {
    let servers = servers.into_iter();
    let servers = servers.map(|server| (server.name().to_owned(), server));
    Listing::new(servers.collect(), None)
}

fn rows(listing: &Listing, on: Option<&str>) -> (Vec<BrowserRow>, usize) {
    let PageContent::Browser { browser, .. } = listing.page(on).content else {
        panic!("the page lists rows");
    };
    (browser.rows, browser.start)
}

fn behind(listing: &Listing, id: &str) -> String {
    let at = listing.rows.iter().position(|(row, _)| row == id);
    text_of(&listing.read(at.expect("a row"), Sheet::Details))
}

#[test]
fn servers_stand_in_groups_with_those_that_need_somebody_first() {
    let listing = listing(vec![
        shown("asleep", State::Off),
        github(),
        shown("linear", State::NeedsLogin),
        shown("new", State::Starting),
    ]);
    let (rows, start) = rows(&listing, Some("github"));
    let top = rows.iter().filter(|row| row.within.is_none());
    let top: Vec<&str> = top.map(|row| row.text.as_str()).collect();
    assert_eq!(
        top,
        [
            "Needs you",
            "linear",
            "Ready",
            "github",
            "new",
            "Off",
            "asleep"
        ]
    );
    assert_eq!(rows[start].id, "server github");
    let within = rows.iter().filter(|row| row.within == Some(start));
    let within: Vec<&str> = within.map(|row| row.text.as_str()).collect();
    assert_eq!(
        within,
        [
            "Tools",
            "search_issues",
            "add_comment",
            "Prompts",
            "review",
            "Resources",
            "Money",
            "Any page"
        ]
    );
}

#[test]
fn a_tool_says_what_it_changes_and_takes() {
    let listing = listing(vec![github()]);
    assert_eq!(
        behind(&listing, "tool github search_issues"),
        "Search issues in a repository.\n\nChanges: nothing, the server says\nTakes\n\
         labels: list of text\nquery: text, needed. What to look for.\nstate: one of open, closed"
    );
    assert_eq!(
        behind(&listing, "tool github add_comment"),
        "Changes: yes, the server says it can change things\nTakes\nNothing."
    );
}

#[test]
fn a_prompt_says_what_to_type_and_a_resource_where_it_is() {
    let listing = listing(vec![github()]);
    let prompt = behind(&listing, "prompt github review");
    assert!(
        prompt.contains("You type: /github:review <number> [focus]"),
        "{prompt}"
    );
    assert!(
        prompt.contains("number: needed. The pull request."),
        "{prompt}"
    );
    assert!(prompt.contains("focus: optional"), "{prompt}");
    let page = behind(&listing, "resource github api://{name}");
    assert!(page.contains("Address: api://{name}"), "{page}");
    assert!(!page.contains("You type"), "{page}");

    let typed = |id: &str| listing.typed(listing.thing(id).expect("a row"));
    assert_eq!(
        typed("prompt github review").as_deref(),
        Some("/github:review ")
    );
    assert_eq!(typed("resource github guide://two words"), None);
    assert_eq!(typed("tool github search_issues"), None);
}

#[test]
fn a_search_goes_through_servers_and_all_they_offer() {
    let mut linear = shown("linear", State::NeedsLogin);
    linear.entry.def.description = Some("Issues and projects".to_owned());
    let listing = listing(vec![github(), linear]);
    let found = |text: &str| {
        let found = listing.find(text).into_iter();
        found
            .map(|at| listing.rows[at].0.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        found("ISSUE"),
        ["server linear", "tool github search_issues"]
    );
    assert_eq!(found("guide://"), ["resource github guide://two words"]);
    assert!(
        found("tools").is_empty(),
        "the name of a group is not found"
    );
}

#[test]
fn values_that_can_be_secret_are_not_shown() {
    let mut server = shown("db", State::Off);
    server.entry.def.transport = Transport::Stdio {
        command: "db".to_owned(),
        args: vec!["--name".to_owned(), "a b".to_owned()],
        env: [
            ("API_TOKEN", ValueSource::Plain("s3cret".to_owned())),
            ("PASSWORD", ValueSource::Secret("mcp-db".to_owned())),
            ("REGION", ValueSource::Plain("eu".to_owned())),
        ]
        .map(|(name, source)| (name.to_owned(), source))
        .into(),
        cwd: None,
    };
    server.entry.scope = ConfigScope::Project;
    server.entry.file = PathBuf::from("/repo/.servo.json");
    server.also_in = vec!["~/.servo/config.json".to_owned()];
    assert_eq!(
        text_of(&server.facts()),
        "Program: db --name \"a b\"\n\
         Sets: API_TOKEN written in the file\n\
         : PASSWORD stored key mcp-db\n\
         : REGION eu\n\
         Used in: this project\n\
         File: /repo/.servo.json\n\
         Also in: ~/.servo/config.json, not used in this project"
    );
    // Whoever approves it sees every value.
    server.entry.approved = false;
    let shown = text_of(&server.facts());
    assert!(shown.contains("Sets: API_TOKEN s3cret"), "{shown}");
}

#[test]
fn a_program_that_ends_as_it_starts_is_said_in_plain_words() {
    for said in [
        "connection closed: discover response",
        "Send message error Transport [rmcp] error: Broken pipe (os error 32)",
    ] {
        let error = McpError::connect("db", format!("{said}; it wrote:\nno config"));
        let listing = listing(vec![shown("db", State::Failed(error))]);
        let details = behind(&listing, "server db");
        assert!(
            details.contains("Did not start\nIt ended before it answered\nIt wrote:\nno config"),
            "{details}"
        );
    }
}

#[test]
fn a_failure_has_what_the_server_wrote_apart() {
    let error = McpError::connect("db", "it exited with 1; it wrote:\nno route\nto host");
    let listing = listing(vec![shown("db", State::Failed(error))]);
    let details = behind(&listing, "server db");
    assert!(
        details.contains("Did not start\nIt exited with 1\nIt wrote:\nno route\nto host"),
        "{details}"
    );
    assert!(!details.contains("servo mcp"), "{details}");
}

#[test]
fn an_empty_page_says_what_a_server_is_for() {
    let PageContent::Browser { browser, .. } = listing(Vec::new()).page(None).content else {
        panic!("the page lists rows");
    };
    assert!(browser.rows.is_empty());
    assert!(text_of(&browser.empty).contains("You have no MCP servers yet."));
    assert_eq!(browser.actions[0].label, "Add the first one");
}

#[test]
fn a_server_of_the_projects_file_names_what_it_reads_and_cannot_be_changed_here() {
    let dir = tempfile::tempdir().unwrap();
    let file = json!({ "mcpServers": { "a": {
        "url": "https://${HOST:-x.org}/mcp",
        "headers": { "K": "Bearer ${TOKEN}" },
    } } });
    std::fs::write(dir.path().join(".mcp.json"), file.to_string()).unwrap();
    let host = servo_agent_sdk::HostContext::new().with_project(dir.path(), true);
    let config = servo_agent_sdk::PluginConfig::new(serde_json::Map::new()).with_host(host);
    let mut resolved = crate::config::resolve(&config).unwrap();
    let state = State::Ready(Arc::default());
    let server = Shown {
        entry: Entry {
            approved: true,
            ..resolved.servers.remove("a").unwrap()
        },
        ..shown("a", state)
    };
    let labels: Vec<String> = server.actions().into_iter().map(|it| it.label).collect();
    assert_eq!(labels, ["Restart"]);
    let page = behind(&listing(vec![server]), "server a");
    assert!(page.contains("https://${HOST:-x.org}/mcp"), "{page}");
    assert!(page.contains("K written in the file"), "{page}");
    assert!(
        page.contains("HOST and TOKEN from Servo's environment"),
        "{page}"
    );
    assert!(!page.contains("Bearer"), "{page}");
}

/// A definition with a word of its own at every place an entry has one.
fn full(entry: Value) -> ServerDef {
    crate::config::parse_server("tools", &entry, "").expect("parses")
}

fn leaves(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(entries) => entries.values().for_each(|value| leaves(value, found)),
        Value::Array(items) => items.iter().for_each(|value| leaves(value, found)),
        other => found.push(plain(other)),
    }
}

#[test]
fn whoever_approves_a_server_sees_every_value_the_approval_covers() {
    let program = json!({
        "command": "serve-it",
        "args": ["--level", "7"],
        "env": { "MODE": "fast", "TOKEN": { "secret": "stored-one" } },
        "cwd": "/work/here",
        "description": "Finds things.",
        "timeout_s": 77
    });
    let remote = json!({
        "type": "http",
        "url": "https://h.example/mcp",
        "headers": { "X-Team": "blue", "X-Key": { "secret": "stored-two" } },
        "oauth": {
            "client_id": "client-9",
            "client_secret": { "secret": "stored-three" },
            "scopes": ["read:all", "write:all"],
            "callback_port": 4711
        },
        "description": "Finds more things.",
        "timeout_s": 88
    });
    for entry in [program, remote] {
        let def = full(entry);
        let text = crate::surface::definition_text(&def);
        let mut entry = def.to_json();
        // Said by which facts are there: a program, or an address.
        entry.as_object_mut().expect("an object").remove("type");
        let mut values = Vec::new();
        leaves(&entry, &mut values);
        for value in values {
            assert!(text.contains(&value), "{value} is not in:\n{text}");
        }

        let mut server = shown("tools", State::Off);
        server.entry.def = def;
        server.entry.approved = false;
        let page = text_of(&server.facts());
        for line in text.lines().filter(|line| !line.contains("Sets:")) {
            let value = line.split_once(": ").expect("a name and a value").1;
            assert!(page.contains(value), "{value} is not in:\n{page}");
        }
    }
}

#[test]
fn whoever_approves_a_server_reads_what_a_switch_does() {
    let old = full(json!({
        "type": "sse",
        "url": "http://h.example/sse",
        "insecure": true,
        "start": "eager"
    }));
    assert_eq!(
        crate::surface::definition_text(&old),
        "  Address: http://h.example/sse\n  \
         Speaks: the older HTTP+SSE transport\n  \
         Allows: plain http, which is not encrypted\n  \
         Starts: when a session begins\n"
    );
}
