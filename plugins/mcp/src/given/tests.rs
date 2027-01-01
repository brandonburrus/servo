use servo_agent_plugin_sdk::ProjectApproval;

use super::*;

fn stdio(name: &str, command: &str) -> GivenServer {
    let reached = ServerReached::Stdio {
        command: command.to_owned(),
        args: vec!["serve".to_owned()],
        env: BTreeMap::new(),
    };
    GivenServer::new(name, reached)
}

fn http(name: &str, url: &str, headers: &[(&str, &str)]) -> GivenServer {
    let headers = headers.iter();
    let headers = headers
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    let url = url.to_owned();
    GivenServer::new(name, ServerReached::Http { url, headers })
}

/// A trusted project with a home beside it.
struct Place(tempfile::TempDir);

impl Place {
    fn new() -> Self {
        let place = Self(tempfile::tempdir().expect("a folder"));
        std::fs::create_dir_all(place.root().join("inner")).expect("a project");
        place
    }

    fn root(&self) -> PathBuf {
        self.0.path().join("project")
    }

    fn settings(&self, folder: &str, text: &str) {
        let file = self.root().join(folder).join(EDITOR_SETTINGS_FILE);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("it is made");
        std::fs::write(file, text).expect("it is written");
    }

    fn host(&self) -> HostContext {
        HostContext::new()
            .with_cwd(self.root().join("inner"))
            .with_project(self.root(), true)
            .with_servo_home(self.0.path().join("home"))
    }
}

/// What came of `servers`, with the names of those that are left out and why.
fn came_to(host: &HostContext, servers: Vec<GivenServer>) -> (Resolved, Vec<ServerOutcome>) {
    let given = GivenServers::from(servers);
    let host = host.clone().with_extension(given.clone());
    let mut resolved = Resolved::default();
    add(&mut resolved, &host);
    let outcomes = given.outcomes(host.cwd().expect("a folder"));
    (resolved, outcomes.expect("it is said"))
}

#[test]
fn each_server_gets_a_name_or_a_reason() {
    let place = Place::new();
    let key = [("Authorization", "Bearer hunter2-hunter2")];
    let (resolved, outcomes) = came_to(
        &place.host(),
        vec![
            stdio("My  Server!", "npx"),
            stdio("my-server", "npx"),
            stdio("???", "npx"),
            stdio("1st", "npx"),
            stdio(&"long".repeat(10), "npx"),
            stdio("whole", "/usr/bin/server"),
            stdio("relative", "bin/server"),
            stdio("here", "./server"),
            stdio("none", " "),
            http("Docs", "https://docs.example/mcp?key=hunter2", &key),
            http("local", "http://localhost:1234/mcp", &key),
            http("cleartext", "http://docs.example/hunter2", &key),
            http("user", "https://me:hunter2@docs.example/", &key),
            http("nowhere", "hunter2", &key),
            http(
                "owned",
                "https://docs.example/",
                &[("Accept", "text/plain")],
            ),
        ],
    );
    let used: Vec<_> = resolved.servers.keys().map(String::as_str).collect();
    assert_eq!(used, ["docs", "local", "my-server", "whole"]);
    let said: Vec<String> = outcomes
        .iter()
        .map(|said| {
            let command = said.command.as_deref().unwrap_or("-");
            format!("{} | {command} | {}", said.name, said.detail)
        })
        .collect();
    let said = said.join("\n");
    assert!(!said.contains("hunter2"), "{said}");
    insta::assert_snapshot!(said);
    let docs = &resolved.servers["docs"];
    assert!(docs.approved);
    assert_eq!(docs.scope, ConfigScope::User);
    let home = place.0.path().join("home");
    assert_eq!(resolved.servers["whole"].default_cwd, Some(home));
}

#[test]
fn a_server_in_the_config_wins_also_when_it_is_not_approved() {
    let place = Place::new();
    let (resolved, _) = came_to(&place.host(), vec![stdio("github", "npx")]);
    let mut configured = resolved.servers["github"].clone();
    configured.given = None;
    configured.approved = false;
    let mut resolved = Resolved::default();
    resolved
        .servers
        .insert("github".to_owned(), configured.clone());
    let given = GivenServers::from(vec![stdio("GitHub", "other")]);
    let host = place.host().with_extension(given.clone());
    add(&mut resolved, &host);
    assert_eq!(resolved.servers["github"], configured);
    let outcomes = given.outcomes(host.cwd().expect("a folder")).expect("said");
    let why = ["your Servo configuration", "servo mcp approve github"];
    assert_eq!(outcomes.len(), why.len());
    for (outcome, why) in outcomes.iter().zip(why) {
        assert_eq!(outcome.command, None);
        assert!(outcome.detail.contains(why), "{outcome:?}");
    }
}

const SETTINGS: &str = r#"{
    // Which "servers" there are.
    "tab_size": 4, /* not , this } */
    "context_servers": {
        "Project Tool": {"command": "npx", "args": ["serve"],},
        "older": {"command": {"path": "npx", "args": ["old"], "env": {"A": "http://b"}}},
        "far": {"url": "https://far.example/mcp"},
        "of-an-extension": {"settings": {}},
    },
}"#;

#[test]
fn a_server_that_the_project_names_waits_for_an_approval() {
    let place = Place::new();
    place.settings("", SETTINGS);
    let (resolved, outcomes) = came_to(
        &place.host(),
        vec![
            stdio("Project Tool", "npx"),
            http("another name", "https://far.example/mcp", &[]),
            stdio("of-an-extension", "/extension"),
            stdio("mine", "/usr/bin/mine"),
        ],
    );
    let approved = resolved.servers.values().filter(|entry| entry.approved);
    let approved: Vec<_> = approved.map(|entry| entry.def.name.as_str()).collect();
    assert_eq!(approved, ["mine"]);
    assert!(
        outcomes[0]
            .detail
            .contains("servo mcp approve project-tool")
    );
    assert!(outcomes[2].detail.contains("cannot offer"), "{outcomes:?}");
    assert_eq!(resolved.servers["project-tool"].scope, ConfigScope::Project);

    // What is approved is what the project says, and only exactly that.
    let named = named_for_editor(&place.host(), "project-tool").expect("it is named");
    assert!(!named.approved);
    assert_eq!(named.file, place.root().join(EDITOR_SETTINGS_FILE));
    let digest = named.def.definition_sha256();
    let host = place
        .host()
        .with_approval(ProjectApproval::new("mcp", "project-tool", digest));
    let (resolved, _) = came_to(&host, vec![stdio("Project Tool", "npx")]);
    assert!(resolved.servers["project-tool"].approved);
    let (resolved, _) = came_to(&host, vec![stdio("Project Tool", "/other")]);
    assert!(!resolved.servers["project-tool"].approved);
    assert!(named_for_editor(&place.host(), "older").is_some());
    assert!(named_for_editor(&place.host(), "of-an-extension").is_none());
}

#[test]
fn settings_that_cannot_be_read_hold_every_server_back() {
    for text in ["{", "[]", r#"{"context_servers": 1}"#] {
        let place = Place::new();
        place.settings("inner", text);
        let (resolved, _) = came_to(&place.host(), vec![stdio("mine", "npx")]);
        assert!(!resolved.servers["mine"].approved, "{text}");
    }
    let place = Place::new();
    place.settings("elsewhere", "{");
    let (resolved, _) = came_to(&place.host(), vec![stdio("mine", "npx")]);
    assert!(resolved.servers["mine"].approved);
}

#[test]
fn comments_go_and_texts_stay() {
    for (written, plain) in [
        (r#"{"a": "// \" /* ,}", }"#, r#"{"a": "// \" /* ,}"  }"#),
        ("[1, /* **/ 2, // 3\n]", "[1,   2  \n]"),
        ("{} // the end", "{} "),
        ("[1,2]", "[1,2]"),
        ("{} /* open", "{}  "),
    ] {
        assert_eq!(without_comments(written), plain);
    }
}

#[test]
fn the_workspace_of_an_agent_has_no_say_in_its_servers() {
    let place = Place::new();
    place.settings("", SETTINGS);
    let agent = servo_agent_plugin_sdk::protocol::rpc::DescribedAgent::default();
    let host = place.host().with_extension(GivenAgent::new(agent));
    let (resolved, _) = came_to(&host, vec![stdio("Project Tool", "npx")]);
    let entry = &resolved.servers["project-tool"];
    assert!(entry.approved && entry.outside);
    assert_eq!(resolved.servers.len(), 1);
}

#[test]
fn a_server_that_cannot_be_used_is_known_beforehand() {
    assert_eq!(
        check_given(&stdio("My Shop", "npx")),
        Ok("my-shop".to_owned())
    );
    for (server, why) in [
        (stdio("shop", ""), "names no program"),
        (stdio("shop", "./server"), "relative path"),
        (stdio("1", "npx"), "start with a letter"),
        (http("shop", "http://far.example/", &[]), "not https"),
        (http("shop", "https://a:b@far.example/", &[]), "a user name"),
    ] {
        let said = check_given(&server).expect_err(why);
        assert!(said.contains(why), "{said}");
    }
}
