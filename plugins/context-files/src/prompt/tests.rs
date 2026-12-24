use super::*;
use crate::Settings;
use std::fs;

fn env(root: &Path) -> PromptEnv {
    PromptEnv::new("linux", "x86_64", root.to_string_lossy())
}

fn config(settings: serde_json::Value) -> Arc<Config> {
    Arc::new(Config::resolve(serde_json::from_value::<Settings>(settings).unwrap()).unwrap())
}

#[tokio::test]
async fn root_files_appear_once_under_their_names() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "Use tabs.").unwrap();
    std::os::unix::fs::symlink("AGENTS.md", dir.path().join("CLAUDE.md")).unwrap();
    fs::write(dir.path().join("CONTEXT.md"), "Domain notes.").unwrap();
    let text = RootFiles(config(serde_json::json!({})))
        .render(&env(dir.path()))
        .await
        .unwrap()
        .text;
    assert_eq!(text.matches("Use tabs.").count(), 1);
    assert!(text.contains("## AGENTS.md\nUse tabs."));
    assert!(text.contains("## CONTEXT.md\nDomain notes."));
    assert!(!text.contains("subdirectories"));
}

#[tokio::test]
async fn nothing_found_contributes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        RootFiles(config(serde_json::json!({})))
            .render(&env(dir.path()))
            .await,
        None
    );
}

#[tokio::test]
async fn the_nested_line_follows_read_nested() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("sub/AGENTS.md"), "sub").unwrap();
    let on = RootFiles(config(serde_json::json!({})))
        .render(&env(dir.path()))
        .await
        .unwrap()
        .text;
    assert!(on.contains(
        "Context files in subdirectories are auto-attached to a bash command's output \
         the first time it touches that directory."
    ));
    assert_eq!(
        RootFiles(config(serde_json::json!({ "read_nested": false })))
            .render(&env(dir.path()))
            .await,
        None,
        "no nested hint when nothing attaches"
    );
}

#[tokio::test]
async fn an_oversize_file_says_where_the_rest_is() {
    let dir = tempfile::tempdir().unwrap();
    let long: String = (1..=300).map(|n| format!("line {n}\n")).collect();
    fs::write(dir.path().join("AGENTS.md"), long).unwrap();
    let text = RootFiles(config(serde_json::json!({})))
        .render(&env(dir.path()))
        .await
        .unwrap()
        .text;
    assert!(text.contains("[truncated: shown 200 of 300 lines; read AGENTS.md for the rest]"));
}

#[tokio::test]
async fn rules_split_into_inline_listed_and_attached() {
    let dir = tempfile::tempdir().unwrap();
    let cursor = dir.path().join(".cursor/rules");
    fs::create_dir_all(&cursor).unwrap();
    fs::write(
        cursor.join("always.mdc"),
        "---\nalwaysApply: true\n---\nAlways text",
    )
    .unwrap();
    fs::write(
        cursor.join("desc.mdc"),
        "---\ndescription: RPC style\n---\nx",
    )
    .unwrap();
    fs::write(cursor.join("manual.mdc"), "---\n---\nx").unwrap();
    fs::write(
        cursor.join("scoped.mdc"),
        "---\nglobs: *.rs\n---\nScoped text",
    )
    .unwrap();
    fs::write(cursor.join("bad.mdc"), "---\nunclosed").unwrap();
    let text = Rules(config(serde_json::json!({})))
        .render(&env(dir.path()))
        .await
        .unwrap()
        .text;
    assert!(text.contains("## .cursor/rules/always.mdc\nAlways text"));
    assert!(text.contains("- .cursor/rules/desc.mdc: RPC style"));
    assert!(text.contains("- .cursor/rules/manual.mdc (manual)"));
    assert!(text.contains("- .cursor/rules/bad.mdc (unreadable: "));
    assert!(
        !text.contains("Scoped text"),
        "scoped rules are not in the prompt"
    );
    assert!(text.contains("scoped to file patterns"));
}

#[tokio::test]
async fn a_long_description_or_error_is_cut_in_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let cursor = dir.path().join(".cursor/rules");
    fs::create_dir_all(&cursor).unwrap();
    let long = "d".repeat(5000);
    fs::write(
        cursor.join("desc.mdc"),
        format!("---\ndescription: {long}\n---\nx"),
    )
    .unwrap();
    fs::write(cursor.join("bad.mdc"), format!("---\n{long}\n---\nx")).unwrap();
    let text = Rules(config(serde_json::json!({})))
        .render(&env(dir.path()))
        .await
        .unwrap()
        .text;
    assert!(text.len() < 1200, "{}", text.len());
    assert!(text.contains("..."));
}

#[tokio::test]
async fn no_rules_contributes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        Rules(config(serde_json::json!({})))
            .render(&env(dir.path()))
            .await,
        None
    );
}

#[tokio::test]
async fn a_block_names_the_context_files_it_loaded() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("AGENTS.md"), "y".repeat(20_000)).unwrap();
    let block = RootFiles(config(serde_json::json!({})))
        .render(&env(dir.path()))
        .await
        .unwrap();
    assert_eq!(
        block.instructions,
        [
            InstructionSource::new("AGENTS.md", "files", "context_file", 20_000)
                .with_truncated(true)
        ]
    );
}

#[tokio::test]
async fn a_rules_block_names_only_the_rules_it_inlined() {
    let dir = tempfile::tempdir().unwrap();
    let cursor = dir.path().join(".cursor/rules");
    fs::create_dir_all(&cursor).unwrap();
    fs::write(
        cursor.join("always.mdc"),
        "---\nalwaysApply: true\n---\nAlways text",
    )
    .unwrap();
    fs::write(cursor.join("manual.mdc"), "---\n---\nx").unwrap();
    let block = Rules(config(serde_json::json!({})))
        .render(&env(dir.path()))
        .await
        .unwrap();
    let named: Vec<(&str, &str, bool)> = block
        .instructions
        .iter()
        .map(|source| (source.path.as_str(), source.kind.as_str(), source.truncated))
        .collect();
    assert_eq!(named, [(".cursor/rules/always.mdc", "rule", false)]);
}
