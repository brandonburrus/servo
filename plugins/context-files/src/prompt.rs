//! The two prompt blocks: root context files, and rules.

use std::path::Path;
use std::sync::Arc;

use servo_agent_sdk::protocol::PromptEnv;
use servo_agent_sdk::{InstructionSource, PromptContribution};

use crate::Config;
use crate::files::{self, Excerpt};
use crate::rules::{self, Kind, Mode, Problem, Rule};

/// Follows the command index (100), so the model reads what it can run before
/// what the repository asks of it.
const FILES_ORDER: i32 = 200;
const RULES_ORDER: i32 = 210;

/// Root context files, verbatim and capped, plus a hint that nested ones exist.
#[derive(Debug)]
pub(crate) struct RootFiles(pub(crate) Arc<Config>);

impl PromptContribution for RootFiles {
    fn id(&self) -> &'static str {
        "files"
    }

    fn order(&self) -> i32 {
        FILES_ORDER
    }

    fn render(&self, env: &PromptEnv) -> Option<String> {
        self.render_with(env, &mut |_| {})
    }

    fn render_reporting(
        &self,
        env: &PromptEnv,
        report: &mut dyn FnMut(InstructionSource),
    ) -> Option<String> {
        self.render_with(env, report)
    }
}

impl RootFiles {
    fn render_with(
        &self,
        env: &PromptEnv,
        report: &mut dyn FnMut(InstructionSource),
    ) -> Option<String> {
        let root = Path::new(&env.workspace_root);
        let found = files::root_files(root, &self.0.files, self.0.limits);
        let nested = files::has_nested(root, &self.0.nested_names);
        if found.is_empty() && !nested {
            return None;
        }
        let mut out = String::from("# Repository context files\n");
        for (label, excerpt) in &found {
            report(InstructionSource {
                path: label.clone(),
                contribution: "files".to_owned(),
                kind: "context_file".to_owned(),
                bytes: excerpt.total,
                truncated: (excerpt.text.len() as u64) < excerpt.total,
            });
            out.push_str(&section(label, excerpt));
        }
        if nested {
            out.push_str(&format!(
                "\nMore context files ({}) exist in subdirectories. {}\n",
                self.0.nested_names.join(", "),
                if self.0.read_nested {
                    "They are attached to a command's output the first time it touches that directory."
                } else {
                    "Read the one in a directory before working there."
                }
            ));
        }
        Some(out)
    }
}

/// Always-on rules in full, and an index of the rest.
#[derive(Debug)]
pub(crate) struct Rules(pub(crate) Arc<Config>);

impl PromptContribution for Rules {
    fn id(&self) -> &'static str {
        "rules"
    }

    fn order(&self) -> i32 {
        RULES_ORDER
    }

    fn render(&self, env: &PromptEnv) -> Option<String> {
        self.render_with(env, &mut |_| {})
    }

    fn render_reporting(
        &self,
        env: &PromptEnv,
        report: &mut dyn FnMut(InstructionSource),
    ) -> Option<String> {
        self.render_with(env, report)
    }
}

impl Rules {
    fn render_with(
        &self,
        env: &PromptEnv,
        report: &mut dyn FnMut(InstructionSource),
    ) -> Option<String> {
        let (rules, problems) = load_all(Path::new(&env.workspace_root), &self.0);
        if rules.is_empty() && problems.is_empty() {
            return None;
        }
        let mut out = String::from("# Repository rules\n");
        for rule in rules
            .iter()
            .filter(|rule| matches!(rule.mode, Mode::Always))
        {
            let excerpt = files::cap_of(&rule.body, self.0.limits, rule.body_total);
            report(InstructionSource {
                path: rule.path.clone(),
                contribution: "rules".to_owned(),
                kind: "rule".to_owned(),
                bytes: rule.body_total,
                truncated: (excerpt.text.len() as u64) < excerpt.total,
            });
            out.push_str(&section(&rule.path, &excerpt));
        }
        let listed: Vec<String> = rules
            .iter()
            .filter_map(|rule| match &rule.mode {
                Mode::Described(text) => Some(format!("- {}: {}", rule.path, shorten(text))),
                Mode::Manual => Some(format!("- {} (manual)", rule.path)),
                Mode::Always | Mode::Glob(_) => None,
            })
            .chain(problems.iter().map(|problem| {
                format!(
                    "- {} (unreadable: {})",
                    problem.path,
                    shorten(&problem.reason)
                )
            }))
            .collect();
        if !listed.is_empty() {
            out.push_str("\nRules to read with `cat` when they apply:\n");
            out.push_str(&listed.join("\n"));
            out.push('\n');
        }
        if rules.iter().any(|rule| matches!(rule.mode, Mode::Glob(_))) {
            out.push_str(
                "\nRules scoped to file patterns are attached to a command's output the first time it touches a matching path.\n",
            );
        }
        Some(out)
    }
}

/// Every rule from both formats, sorted by path.
pub(crate) fn load_all(root: &Path, config: &Config) -> (Vec<Rule>, Vec<Problem>) {
    let (mut rules, mut problems) = rules::load(root, &config.rule_directories, Kind::Cursor);
    let (more, more_problems) = rules::load(root, &config.instruction_directories, Kind::Copilot);
    rules.extend(more);
    problems.extend(more_problems);
    rules.sort_by(|a, b| a.path.cmp(&b.path));
    problems.sort_by(|a, b| a.path.cmp(&b.path));
    (rules, problems)
}

/// The longest a rule's description or a parse error may be in the index. They are
/// the file's own words, and the index is in the prompt on every request.
const INDEX_TEXT_LIMIT: usize = 200;

/// `text` on one line, cut on a character boundary with an ellipsis when long.
fn shorten(text: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.len() <= INDEX_TEXT_LIMIT {
        return one_line;
    }
    let mut end = INDEX_TEXT_LIMIT;
    while !one_line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &one_line[..end])
}

fn section(label: &str, excerpt: &Excerpt) -> String {
    format!("\n## {label}\n{}\n", excerpt.render(label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;
    use std::fs;

    fn env(root: &Path) -> PromptEnv {
        PromptEnv::new("linux", "x86_64", root.to_string_lossy(), "2026-12-17")
    }

    fn config(settings: serde_json::Value) -> Arc<Config> {
        Arc::new(Config::resolve(serde_json::from_value::<Settings>(settings).unwrap()).unwrap())
    }

    #[test]
    fn root_files_appear_once_under_their_names() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "Use tabs.").unwrap();
        std::os::unix::fs::symlink("AGENTS.md", dir.path().join("CLAUDE.md")).unwrap();
        fs::write(dir.path().join("CONTEXT.md"), "Domain notes.").unwrap();
        let text = RootFiles(config(serde_json::json!({})))
            .render(&env(dir.path()))
            .unwrap();
        assert_eq!(text.matches("Use tabs.").count(), 1);
        assert!(text.contains("## AGENTS.md\nUse tabs."));
        assert!(text.contains("## CONTEXT.md\nDomain notes."));
        assert!(!text.contains("subdirectories"));
    }

    #[test]
    fn nothing_found_contributes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            RootFiles(config(serde_json::json!({}))).render(&env(dir.path())),
            None
        );
    }

    #[test]
    fn the_nested_line_follows_read_nested() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub/AGENTS.md"), "sub").unwrap();
        let on = RootFiles(config(serde_json::json!({})))
            .render(&env(dir.path()))
            .unwrap();
        assert!(on.contains("exist in subdirectories"));
        assert!(on.contains("attached to a command's output"));
        let off = RootFiles(config(serde_json::json!({ "read_nested": false })))
            .render(&env(dir.path()))
            .unwrap();
        assert!(off.contains("Read the one in a directory"));
    }

    #[test]
    fn an_oversize_file_says_where_the_rest_is() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("AGENTS.md"), "y".repeat(9000)).unwrap();
        let text = RootFiles(config(serde_json::json!({})))
            .render(&env(dir.path()))
            .unwrap();
        assert!(
            text.contains("[truncated: shown 6000 of 9000 bytes; read AGENTS.md for the rest]")
        );
    }

    #[test]
    fn rules_split_into_inline_listed_and_attached() {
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
            .unwrap();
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

    #[test]
    fn a_long_description_or_error_is_cut_in_the_index() {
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
            .unwrap();
        assert!(text.len() < 1200, "{}", text.len());
        assert!(text.contains("..."));
    }

    #[test]
    fn no_rules_contributes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Rules(config(serde_json::json!({}))).render(&env(dir.path())),
            None
        );
    }
}
