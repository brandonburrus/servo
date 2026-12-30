use serde_json::json;
use tempfile::TempDir;

use super::super::testing::write;
use super::*;

const PLUGIN: &str = ".claude-plugin/plugin.json";

fn package(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    dir
}

fn read_all(files: &[(&str, &str)]) -> Result<Contents, PackageError> {
    read(package(files).path(), "fallback", None)
}

fn skill(name: &str) -> String {
    format!("---\nname: {name}\ndescription: d\n---\nBody\n")
}

fn why<'a>(contents: &'a Contents, what: &str) -> &'a str {
    let found = contents
        .skipped
        .iter()
        .find(|skipped| skipped.what.contains(what));
    &found
        .unwrap_or_else(|| panic!("{what} is not in {:?}", contents.skipped))
        .why
}

fn names(contents: &Contents) -> Vec<String> {
    let parts = contents.approvable().into_iter();
    parts
        .map(|part| format!("{} {}", part.kind, part.name))
        .collect()
}

#[test]
fn a_claude_package_has_every_part_it_can_have() {
    let contents = read_all(&[
        (PLUGIN, r#"{"name":"My_Pkg","version":"1.2","description":"Does it"}"#),
        ("skills/plan/SKILL.md", &skill("Plan It")),
        ("skills/bare/SKILL.md", "Just text\n"),
        ("skills/README.md", "no skill"),
        ("commands/db/migrate.md", "---\ndescription: Use when: late\nargument-hint: [a]\n---\nRun $1"),
        ("commands/go.md", "Go"),
        ("agents/review/security.md", "---\nname: sec\ndescription: d\ntools: Read\n---\nx"),
        ("agents/README.md", "# Agents"),
        (".mcp.json", r#"{"db":{"command":"npx","args":["-y","db@1","${TOKEN}","${X:-1}"],"env":{"R":"${CLAUDE_PLUGIN_ROOT}"}}}"#),
        ("bin/tool*", "#!"),
        ("bin/notes.txt", ""),
    ])
    .unwrap();
    assert_eq!(
        (contents.name.as_str(), contents.format),
        ("my-pkg", Format::Claude)
    );
    assert_eq!(contents.version.as_deref(), Some("1.2"));
    assert_eq!(contents.description.as_deref(), Some("Does it"));
    assert_eq!(
        names(&contents),
        [
            "skill my-pkg:bare",
            "skill my-pkg:plan-it",
            "agent my-pkg:review:sec",
            "command my-pkg:db:migrate",
            "command my-pkg:go",
            "mcp mcp-my-pkg-db",
            "program tool",
        ]
    );
    let migrate = &contents.commands[0];
    assert_eq!(migrate.description.as_deref(), Some("Use when: late"));
    assert_eq!(migrate.argument_hint.as_deref(), Some("[a]"));
    assert_eq!(
        contents.variables,
        BTreeMap::from([("TOKEN".to_owned(), false), ("X".to_owned(), true)])
    );
    assert!(why(&contents, "agents/README.md").contains("no description"));
    assert!(why(&contents, "tools of the agent my-pkg:review:sec").contains("list of tools"));
}

#[test]
fn a_manifest_adds_to_the_skills_and_replaces_the_rest() {
    let contents = read_all(&[
        (
            PLUGIN,
            &json!({
                "name": "p",
                "skills": ["./more", "./one", "../out", "./gone", 3],
                "commands": { "hi": { "content": "Hi $ARGUMENTS", "description": "Greets", "argumentHint": "<who>" },
                              "from": { "source": "./text.md" }, "bad": {}, "lost": { "source": "./no.md" } },
                "agents": ["./extra/a.md"],
                "mcpServers": [{ "one": { "type": "http", "url": "https://x.org/mcp" } }, "./s.json", "./b.mcpb", 1],
            })
            .to_string(),
        ),
        ("skills/a/SKILL.md", &skill("a")),
        ("more/b/SKILL.md", &skill("b")),
        ("one/SKILL.md", &skill("c")),
        ("commands/unused.md", "x"),
        ("agents/unused.md", "---\ndescription: d\n---\n"),
        ("extra/a.md", "---\ndescription: d\n---\n"),
        ("text.md", "T"),
        (".mcp.json", r#"{"mcpServers":{"one":{"command":"old"},"two":{"command":"two"}}}"#),
        ("s.json", r#"{"mcpServers":{"three":{"command":"./run"}}}"#),
        ("run*", ""),
    ])
    .unwrap();
    assert_eq!(
        names(&contents),
        [
            "skill p:a",
            "skill p:b",
            "skill p:c",
            "agent p:a",
            "command p:hi",
            "command p:from",
            "mcp mcp-p-one",
            "mcp mcp-p-three",
            "mcp mcp-p-two",
        ]
    );
    assert!(
        matches!(&contents.servers[0].transport, Transport::Http(http) if http.url == "https://x.org/mcp")
    );
    assert_eq!(contents.commands[0].description.as_deref(), Some("Greets"));
    assert!(why(&contents, "skills: ./gone").contains("not in the package"));
    assert!(
        contents
            .skipped
            .iter()
            .any(|it| it.why.contains("leads out of the package"))
    );
    assert!(why(&contents, "command bad").contains("source or a content"));
    assert!(why(&contents, "command lost").contains("not in the package"));
    assert!(why(&contents, "b.mcpb").contains("bundles"));
}

#[test]
fn what_servo_does_not_have_is_named() {
    let contents = read_all(&[
        (
            PLUGIN,
            &json!({
                "name": "p", "userConfig": { "k": {} }, "dependencies": ["other", { "name": "third" }],
                "lspServers": {}, "hooks": { "Notification": [{}], "Empty": [] }, "channels": [{}],
            })
            .to_string(),
        ),
        ("skills/a/SKILL.md", "Uses ${CLAUDE_PLUGIN_DATA}/x"),
        ("hooks/hooks.json", r#"{"modules":{},"hooks":{"PreToolUse":[{"hooks":[{"type":"prompt"}]}]}}"#),
        ("output-styles/x.md", ""),
        (".mcp.json", r#"{"a":{"command":"x","args":["${user_config.k}"]},"b":{"type":"ws","url":"wss://x"},
          "c":{"type":"http","url":"http://x.org"},"d":{"command":"y","oauth":{}},"e":3,
          "f":{"type":"http","url":"https://x","headersHelper":"x"},"g":{"command":"./gone"},"h":{}}"#),
    ])
    .unwrap();
    for (what, reason) in [
        ("the Notification hooks", "does not have that event"),
        ("a PreToolUse hook", "of the type prompt"),
        ("the mods", "does not have them"),
        ("the language servers", "does not have them"),
        ("the output styles", "does not have them"),
        ("the channels", "does not have them"),
        ("the settings", "does not ask"),
        ("the plugin other", "install it yourself"),
        ("the plugin third", "install it yourself"),
        ("the data folder in skills/a/SKILL.md", "own programs"),
        ("server a", "setting"),
        ("server b", "transport ws"),
        ("server c", "not https"),
        ("oauth of the MCP server d", "does not read"),
        ("server e", "not an object"),
        ("server f", "from a program"),
        ("server g", "not in the package"),
        ("server h", "no command"),
    ] {
        assert!(
            why(&contents, what).contains(reason),
            "{what}: {}",
            why(&contents, what)
        );
    }
    assert!(!contents.skipped.iter().any(|it| it.what.contains("Empty")));
    assert_eq!(contents.servers.len(), 1);
}

#[test]
fn a_folder_without_a_manifest_is_taken_by_its_layout() {
    let contents = read_all(&[("skills/a/SKILL.md", &skill("a"))]).unwrap();
    assert_eq!(names(&contents), ["skill fallback:a"]);
    let alone = read_all(&[("SKILL.md", "Do it")]).unwrap();
    assert_eq!(names(&alone), ["skill fallback:fallback"]);
    let error = read_all(&[("README.md", "")]).unwrap_err();
    assert!(error.problem().contains("no Agent Plugin"), "{error}");
}

#[test]
fn the_entry_of_a_list_stands_in_for_a_manifest_or_adds_to_it() {
    let files = [
        ("skills/a/SKILL.md", "a"),
        ("x/SKILL.md", "b"),
        ("c.md", "c"),
    ];
    let entry = |extra: Value| {
        let mut entry =
            json!({ "name": "listed", "version": "9", "skills": ["./x"], "commands": "./c.md" });
        entry
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        entry.as_object().unwrap().clone()
    };
    let bare = package(&files);
    let contents = read(bare.path(), "f", Some(&entry(json!({})))).unwrap();
    assert_eq!(
        names(&contents),
        ["skill listed:a", "skill listed:x", "command listed:c"]
    );

    let own = package(&[&files[..], &[(PLUGIN, r#"{"name":"own"}"#)]].concat());
    let contents = read(own.path(), "f", Some(&entry(json!({})))).unwrap();
    assert_eq!(
        names(&contents),
        ["skill own:a", "skill own:x", "command own:c"]
    );
    assert_eq!(contents.version.as_deref(), Some("9"));
    let error = read(own.path(), "f", Some(&entry(json!({ "strict": false })))).unwrap_err();
    assert!(error.problem().contains("both say"), "{error}");
}

fn standard(extra: &str) -> String {
    let schema = "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json";
    format!(r#"{{"$schema":"{schema}","name":"std"{extra}}}"#)
}

#[test]
fn a_package_of_the_standard_is_read_by_its_rules() {
    let mcp = json!({
        "$schema": "https://agent-plugins.org/schemas/1.1.0/mcp.schema.json",
        "mcpServers": {
            "std": { "type": "stdio", "command": "./bin/s", "args": ["${PLUGIN_DATA}/x"], "cwd": "${PLUGIN_ROOT}/bin" },
            "far": { "type": "streamable-http", "url": "http://localhost:1/x", "headers": { "X-A": "b" } },
            "old": { "type": "sse", "url": "https://x.org/s" },
            "a": { "type": "stdio", "command": "/bin/sh" },
            "b": { "type": "stdio", "command": "x", "cwd": "${PLUGIN_ROOT}/../.." },
            "c": { "type": "stdio", "command": "x", "cwd": "/tmp" },
            "d": { "type": "stdio", "command": "x", "env": { "PLUGIN_ROOT": "/" } },
            "e": { "type": "stdio", "command": "x", "url": "https://x.org" },
            "f": { "type": "sse", "url": "https://u:p@x.org" },
            "g": { "type": "sse", "url": "http://x.org" },
            "h": { "type": "sse", "url": "https://x.org#f" },
            "i": { "type": "sse", "url": "https://x.org", "headers": { "A": "1", "a": "2" } },
            "j": { "command": "x" },
            "k": { "type": "http", "url": "https://x.org" },
            "l": { "type": "stdio", "command": "x", "args": [1] },
            "m": { "type": "sse", "url": "https://x.org", "headers": { "A B": "1" } },
        },
    });
    let contents = read_all(&[
        (
            "plugin.json",
            &standard(r#","version":"1","mystery":1,"author":{"name":"x"},"keywords":["a"]"#),
        ),
        (
            PLUGIN,
            "not even JSON is a problem of the other format, unless it is read",
        ),
        ("mcp.json", &mcp.to_string()),
        ("skills/good/SKILL.md", &skill("good")),
        ("skills/other/SKILL.md", &skill("name")),
        ("skills/text/SKILL.md", "no fields"),
        ("bin/s*", ""),
        (
            "hooks.json",
            r#"{"$schema":"https://agent-plugins.org/schemas/1.1.0/hooks.schema.json","hooks":{"Stop":[{}]}}"#,
        ),
    ]);
    // Its own manifest comes first, so that of the other format is not looked at.
    let contents = contents.unwrap();
    assert_eq!(contents.format, Format::Standard);
    assert_eq!(
        names(&contents),
        [
            "skill std:good",
            "mcp mcp-std",
            "mcp mcp-std-far",
            "mcp mcp-std-old"
        ]
    );
    assert!(why(&contents, "mystery").contains("no such field"));
    assert!(why(&contents, "skills/other").contains("folder is other"));
    assert!(why(&contents, "skills/text").contains("no name"));
    assert!(why(&contents, "a Stop hook").contains("no command"));
    for name in [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m",
    ] {
        why(&contents, &format!("the MCP server {name}"));
    }
}

#[test]
fn a_manifest_of_the_standard_that_breaks_a_rule_refuses_the_package() {
    for extra in [
        r#","version":1"#,
        r#","author":{"name":"x","phone":"1"}"#,
        r#","keywords":[1]"#,
        r#","extensions":{"a":1}"#,
        r#","name":"Bad_Name""#,
        r#","name":7"#,
    ] {
        let error = read_all(&[("plugin.json", &standard(extra)), ("skills/a/SKILL.md", "")]);
        assert!(error.is_err(), "{extra}");
    }
    for (path, text) in [
        ("mcp.json", "{}"),
        ("mcp.json", "["),
        ("hooks.json", r#"{"hooks":{}}"#),
    ] {
        let contents = read_all(&[("plugin.json", &standard("")), (path, text)]).unwrap();
        why(&contents, path);
    }
}

#[test]
fn an_unknown_version_of_the_standard_is_passed_over_only_for_the_other_format() {
    let unknown =
        r#"{"$schema":"https://agent-plugins.org/schemas/9.0.0/plugin.schema.json","name":"x"}"#;
    let error = read_all(&[("plugin.json", unknown), ("skills/a/SKILL.md", "a")]).unwrap_err();
    assert!(error.problem().contains("9.0.0"), "{error}");
    let contents = read_all(&[
        ("plugin.json", unknown),
        (PLUGIN, r#"{"name":"other"}"#),
        ("skills/a/SKILL.md", "a"),
    ])
    .unwrap();
    assert_eq!(contents.name, "other");
    assert!(why(&contents, "plugin.json").contains("9.0.0"));
}

#[test]
fn names_that_meet_or_do_not_fit_leave_the_later_part_out() {
    let long = "a".repeat(70);
    let contents = read_all(&[
        (PLUGIN, r#"{"name":"p"}"#),
        ("skills/a/SKILL.md", &skill("same")),
        ("skills/b/SKILL.md", &skill("Same")),
        (&format!("commands/{long}.md"), "x"),
        ("commands/x.md", "x"),
        ("commands/X.agent.md", "x"),
        ("commands/broken.md", "---\nx"),
        ("agents/a.md", "---\ndescription: d\n---\n"),
        ("agents/b.md", "---\nname: a\ndescription: d\n---\n"),
        (".mcp.json", &json!({ "a.b": { "command": "x" }, "a_b": { "command": "x" }, (long.clone()): { "command": "x" } }).to_string()),
    ])
    .unwrap();
    assert_eq!(
        names(&contents),
        ["skill p:same", "agent p:a", "command p:x", "mcp mcp-p-a-b"]
    );
    assert_eq!(contents.skipped.len(), 7, "{:?}", contents.skipped);
}

#[test]
fn only_what_was_approved_is_kept() {
    let files = [
        (PLUGIN, r#"{"name":"p"}"#),
        ("skills/a/SKILL.md", "a"),
        ("commands/c.md", "c"),
        (".mcp.json", r#"{"s":{"command":"x"}}"#),
        ("bin/t*", ""),
    ];
    let before = read_all(&files).unwrap();
    let approved = before.approvable();
    let mut now = read_all(
        &[
            &files[..3],
            &[(".mcp.json", r#"{"s":{"command":"y"}}"#), ("bin/u*", "")],
        ]
        .concat(),
    )
    .unwrap();
    assert_eq!(now.keep_only(|part| approved.contains(part)), 2);
    assert_eq!(names(&now), ["skill p:a", "command p:c"]);
    assert!(!now.is_empty());
    assert_eq!(now.keep_only(|_| false), 2);
    assert!(now.is_empty());
}
