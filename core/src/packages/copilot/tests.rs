use serde_json::json;
use tempfile::TempDir;

use super::super::contents::read as read_package;
use super::super::testing::write;
use super::*;

const AGENT: &str = "---\nname: Code Review Expert\ndescription: d\nmodel: GPT-5\n\
                     mcp-servers: {}\nhooks: {}\n---\nx";

fn package(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    dir
}

fn read_all(files: &[(&str, &str)]) -> Result<Contents, PackageError> {
    read_package(package(files).path(), "fallback", None)
}

fn names(contents: &Contents) -> Vec<String> {
    let parts = contents.approvable().into_iter();
    parts
        .map(|part| format!("{} {}", part.kind, part.name))
        .collect()
}

fn skipped(contents: &Contents) -> Vec<&str> {
    contents.skipped.iter().map(|it| it.what.as_str()).collect()
}

fn manifest_of(fields: &Value) -> String {
    fields.to_string()
}

#[test]
fn a_package_without_paths_has_the_usual_places() {
    for place in MANIFESTS {
        let contents = read_all(&[
            (place, r#"{"name":"dev-tools","version":"1.0.0"}"#),
            ("skills/plan/SKILL.md", "Plan"),
            ("agents/reviewer.agent.md", AGENT),
            ("commands/unnamed.md", "not named, so not a command"),
            (".github/mcp.json", r#"{"mcpServers":{"db":{"type":"local","command":"db","args":["${PLUGIN_ROOT}"],"tools":["*"]}}}"#),
            ("hooks/hooks.json", r#"{"version":1,"hooks":{}}"#),
            ("lsp.json", "{}"),
            ("bin/tool*", ""),
        ])
        .unwrap();
        assert_eq!(contents.format, Format::Copilot, "{place}");
        assert_eq!(
            names(&contents),
            [
                "skill dev-tools:plan",
                "agent dev-tools:reviewer",
                "mcp mcp-dev-tools-db",
            ]
        );
        assert!(contents.agents[0].for_copilot);
        assert!(contents.variables.is_empty(), "{:?}", contents.variables);
        assert_eq!(
            skipped(&contents),
            [
                "the hooks",
                "model of the agent dev-tools:reviewer",
                "mcp-servers of the agent dev-tools:reviewer",
                "hooks of the agent dev-tools:reviewer",
                "the language servers",
            ]
        );
    }
}

#[test]
fn the_paths_of_a_manifest_take_the_place_of_the_usual_ones() {
    let manifest = manifest_of(&json!({
        "name": "p",
        "skills": ["more/", "../out"],
        "agents": "team",
        "commands": ["commands"],
        "mcpServers": "servers.json",
        "extensions": { "paths": ["extensions"] },
    }));
    let contents = read_all(&[
        (".github/plugin/plugin.json", &manifest),
        ("skills/unused/SKILL.md", "x"),
        ("more/a/SKILL.md", "x"),
        ("team/b.md", "---\ndescription: d\n---\n"),
        ("commands/go.md", "Go"),
        (".mcp.json", r#"{"unused":{"command":"x"}}"#),
        (
            "servers.json",
            r#"{"s":{"command":"x","tools":["one"],"env":{"A":"${B}"}}}"#,
        ),
    ])
    .unwrap();
    assert_eq!(
        names(&contents),
        ["skill p:a", "agent p:b", "command p:go", "mcp mcp-p-s"]
    );
    assert!(contents.variables.contains_key("B"));
    assert_eq!(
        skipped(&contents),
        [
            "skills in the manifest",
            "tools of the MCP server s",
            "the Copilot extensions",
        ]
    );
}

#[test]
fn a_package_can_be_one_skill() {
    let contents = read_all(&[
        ("plugin.json", r#"{"name":"p"}"#),
        ("SKILL.md", "---\nname: one\n---\nx"),
    ])
    .unwrap();
    assert_eq!(names(&contents), ["skill p:one"]);

    let contents = read_all(&[
        ("plugin.json", r#"{"name":"p"}"#),
        (
            "examples/SKILL.md",
            "of the repository, and not of the package",
        ),
        ("README.md", ""),
    ])
    .unwrap();
    assert!(contents.is_empty());
    assert!(contents.skipped.is_empty(), "{:?}", contents.skipped);
}

#[test]
fn another_manifest_goes_first() {
    let skill = ("skills/a/SKILL.md", "---\nname: a\ndescription: d\n---\nx");
    let copilot = (".github/plugin/plugin.json", r#"{"name":"copilot"}"#);
    let both = [
        skill,
        copilot,
        (".claude-plugin/plugin.json", r#"{"name":"claude"}"#),
    ];
    assert_eq!(read_all(&both).unwrap().format, Format::Claude);

    let schema = |version: &str| {
        let schema = format!("https://agent-plugins.org/schemas/{version}/plugin.schema.json");
        json!({ "$schema": schema, "name": "standard" }).to_string()
    };
    let standard = schema("1.0.0");
    let both = [skill, copilot, ("plugin.json", standard.as_str())];
    assert_eq!(read_all(&both).unwrap().format, Format::Standard);

    let unknown = schema("9.0.0");
    let error = read_all(&[skill, ("plugin.json", unknown.as_str())]).unwrap_err();
    assert!(error.problem().contains("does not know"), "{error}");
}

#[test]
fn a_manifest_that_cannot_be_read_says_where_it_is() {
    for (manifest, problem) in [("{", "not valid JSON"), (r#"{"name":"é"}"#, "é cannot be")] {
        let error = read_all(&[(".github/plugin/plugin.json", manifest)]).unwrap_err();
        assert!(error.problem().contains(problem), "{error}");
        assert!(error.problem().contains(".github/plugin/plugin.json"));
    }
}

#[test]
fn a_package_of_the_standard_has_the_parts_for_copilot_too() {
    let contents = read_all(&[
        (
            "plugin.json",
            r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"p"}"#,
        ),
        ("agents/not-of-the-format.md", AGENT),
        ("com.github.copilot/agents/reviewer.md", AGENT),
        ("com.github.copilot/commands/go.md", "Go"),
        ("com.github.copilot/hooks/hooks.json", "{}"),
        ("com.github.copilot/rules/r.md", ""),
        ("com.github.copilot/lsp.json", "{}"),
        ("com.github.copilot/extensions/canvas/extension.mjs", ""),
    ])
    .unwrap();
    assert_eq!(contents.format, Format::Standard);
    assert_eq!(names(&contents), ["agent p:reviewer", "command p:go"]);
    assert_eq!(skipped(&contents)[0], "the hooks for GitHub Copilot");
    for what in [
        "the rules",
        "the language servers",
        "the Copilot extensions",
    ] {
        assert!(skipped(&contents).contains(&what), "{what}");
    }
}
