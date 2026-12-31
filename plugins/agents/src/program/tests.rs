use serde_json::json;

use super::*;

const NAMES: [AgentProgram; 2] = AgentProgram::ALL;

fn program(name: AgentProgram) -> Program {
    Program::new(name, "/bin/it".into(), &ProgramSettings::default())
}

#[test]
fn a_version_is_read_from_what_each_one_says() {
    let claude = program(AgentProgram::ClaudeCode);
    let account = r#"{"loggedIn": true, "authMethod": "claude.ai"}"#;
    let read = claude.read_answers("2.1.400 (Claude Code)", (true, account));
    let read = read.unwrap();
    assert_eq!(read.version, "2.1.400");
    assert_eq!(read.paid_by(), "Claude plan");

    let codex = program(AgentProgram::Codex);
    let read = codex.read_answers(
        "codex-cli 0.181.0-alpha.2",
        (true, "Logged in using ChatGPT"),
    );
    let read = read.unwrap();
    assert_eq!(read.version, "0.181.0-alpha.2");
    assert_eq!(read.paid_by(), "ChatGPT plan");
}

#[test]
fn an_account_that_is_no_plan_is_not_called_one() {
    let key = r#"{"loggedIn": true, "authMethod": "api_key"}"#;
    let read = program(AgentProgram::ClaudeCode).read_answers("2.1.358", (true, key));
    assert_eq!(read.unwrap().paid_by(), "its own account");
    let read = program(AgentProgram::Codex)
        .read_answers("codex 0.180.0", (true, "Logged in using an API key"));
    assert_eq!(read.unwrap().paid_by(), "its own account");
}

#[test]
fn one_that_is_too_old_or_not_signed_in_says_what_to_do() {
    let refused = |name, version, account| {
        let read = program(name).read_answers(version, account);
        read.unwrap_err().message().to_owned()
    };
    for (name, account) in [
        (AgentProgram::ClaudeCode, r#"{"loggedIn": true}"#),
        (AgentProgram::Codex, "Logged in"),
    ] {
        let why = refused(name, "0.9.9", (true, account));
        assert!(why.contains("0.9.9 is too old"), "{why}");
        let why = refused(name, "hello", (true, account));
        assert!(why.contains("does not say its version"), "{why}");
    }
    let why = refused(
        AgentProgram::ClaudeCode,
        "2.1.358",
        (true, r#"{"loggedIn": false}"#),
    );
    assert!(why.contains("run `claude` once"), "{why}");
    let why = refused(AgentProgram::ClaudeCode, "2.1.358", (true, "what"));
    assert!(why.contains("not signed in"), "{why}");
    let why = refused(AgentProgram::Codex, "0.180.0", (false, "Not logged in"));
    assert!(why.contains("run `codex login`"), "{why}");
}

#[test]
fn what_could_bill_someone_else_is_not_handed_on_unless_the_user_names_it() {
    let given = || {
        [
            "PATH",
            "LC_ALL",
            "ANTHROPIC_API_KEY",
            "MY_TOKEN",
            "OPENAI_API_KEY",
        ]
        .map(|name| (name.to_owned(), "x".to_owned()))
    };
    for name in NAMES {
        let env = program(name).environment(given());
        let names: Vec<&str> = env.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["LC_ALL", "PATH", MARKER]);
        assert_eq!(env[2].1, name.as_str());
    }
    let settings = ProgramSettings {
        env: vec!["MY_TOKEN".to_owned()],
        ..ProgramSettings::default()
    };
    let named = Program::new(AgentProgram::Codex, "/bin/it".into(), &settings);
    let env = named.environment(given());
    assert!(env.iter().any(|(name, _)| name == "MY_TOKEN"));
    assert!(!env.iter().any(|(name, _)| name == "OPENAI_API_KEY"));
}

#[test]
fn the_settings_are_read_or_refused_by_the_name_of_the_key() {
    let read = read_settings(Some(json!({
        "claude-code": { "path": "/opt/claude", "env": ["A"] },
        "codex": { "disabled": true },
    })));
    let read = read.unwrap();
    let claude = &read[&AgentProgram::ClaudeCode];
    assert_eq!(claude.path.as_deref(), Some(Path::new("/opt/claude")));
    assert_eq!(claude.env, ["A"]);
    assert!(read[&AgentProgram::Codex].disabled);

    for (settings, named) in [
        (json!([]), "agents.programs is not an object"),
        (json!({ "cursor": {} }), "has no cursor"),
        (json!({ "codex": 1 }), "agents.programs.codex is not"),
        (
            json!({ "codex": { "path": "codex" } }),
            "codex.path is not an absolute path",
        ),
        (
            json!({ "codex": { "disabled": "yes" } }),
            "codex.disabled is not true or false",
        ),
        (
            json!({ "codex": { "env": [1] } }),
            "codex.env is not a list",
        ),
        (json!({ "codex": { "model": "x" } }), "has no codex.model"),
    ] {
        let why = read_settings(Some(settings)).unwrap_err();
        assert!(why.message().contains(named), "{}", why.message());
    }
}
