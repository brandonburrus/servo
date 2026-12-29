//! The two prompt blocks: root context files, and rules.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::protocol::PromptEnv;
use servo_agent_sdk::{InstructionSource, PromptBlock, PromptContribution, PromptEntry};

use crate::Config;
use crate::files::{self, Excerpt, Seen};
use crate::rules::{self, Kind, Mode, Problem, Rule};

/// Follows the command index (100), so the model reads what it can run before
/// what the repository asks of it.
const FILES_ORDER: i32 = 200;
const RULES_ORDER: i32 = 210;

/// The user's own context files and the root ones, verbatim and capped, plus a hint
/// that nested ones exist.
#[derive(Debug)]
pub(crate) struct RootFiles {
    pub(crate) config: Arc<Config>,
    /// Where the user's own files are.
    pub(crate) servo_home: Option<PathBuf>,
}

#[async_trait]
impl PromptContribution for RootFiles {
    fn id(&self) -> &'static str {
        "files"
    }

    fn order(&self) -> i32 {
        FILES_ORDER
    }

    async fn render(&self, env: &PromptEnv) -> Option<PromptBlock> {
        let root = Path::new(&env.workspace_root);
        let limits = self.config.limits;
        let mut read = Seen::default();
        let own = self
            .servo_home
            .as_deref()
            .map(|home| files::user_files(home, limits, &mut read))
            .unwrap_or_default();
        let found = files::root_files(root, &self.config.files, limits, &mut read);
        let nested =
            self.config.read_nested && crate::ahead::has_nested(root, &self.config.nested_names);
        if own.is_empty() && found.is_empty() && !nested {
            return None;
        }
        let mut out = String::new();
        if !own.is_empty() {
            out.push_str(
                "# User context files\n\nThe user's own instructions for every project. The \
                 repository's context files win where they differ, and the user's own request wins \
                 over both.\n",
            );
            own.iter()
                .for_each(|(label, excerpt)| out.push_str(&section(label, excerpt)));
        }
        if !found.is_empty() || nested {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(
                "# Repository context files\n\nInstructions for working in this repository. The \
                 user's own request wins where they differ.\n",
            );
        }
        found
            .iter()
            .for_each(|(label, excerpt)| out.push_str(&section(label, excerpt)));
        let entries = own
            .iter()
            .chain(&found)
            .map(|(label, excerpt)| {
                PromptEntry::document(
                    "context file",
                    label.clone(),
                    section(label, excerpt).trim().to_owned(),
                )
            })
            .collect();
        let loaded = own
            .iter()
            .chain(&found)
            .map(|(label, excerpt)| {
                InstructionSource::new(label.clone(), "files", "context_file", excerpt.total)
                    .with_truncated(excerpt.truncated())
            })
            .collect();
        if nested {
            out.push_str(
                "\nContext files in subdirectories are auto-attached to a bash command's output \
                 the first time it touches that directory.\n",
            );
        }
        Some(
            PromptBlock::new(out)
                .with_instructions(loaded)
                .with_entries(entries),
        )
    }
}

/// Always-on rules in full, and an index of the rest.
#[derive(Debug)]
pub(crate) struct Rules(pub(crate) Arc<Config>);

#[async_trait]
impl PromptContribution for Rules {
    fn id(&self) -> &'static str {
        "rules"
    }

    fn order(&self) -> i32 {
        RULES_ORDER
    }

    async fn render(&self, env: &PromptEnv) -> Option<PromptBlock> {
        let loaded = load_all(Path::new(&env.workspace_root), &self.0);
        let (rules, problems) = (&loaded.rules, &loaded.problems);
        if rules.is_empty() && problems.is_empty() {
            return None;
        }
        let mut out = String::from("# Repository rules\n");
        let mut inlined = Vec::new();
        let mut entries = Vec::new();
        for rule in rules
            .iter()
            .filter(|rule| matches!(rule.mode, Mode::Always))
        {
            let excerpt =
                files::cap_of(&rule.body, self.0.limits, rule.body_total, rule.body_lines);
            inlined.push(
                InstructionSource::new(rule.path.clone(), "rules", "rule", rule.body_total)
                    .with_truncated(excerpt.truncated()),
            );
            let text = section(&rule.path, &excerpt);
            out.push_str(&text);
            entries.push(PromptEntry::document(
                "rule",
                rule.path.clone(),
                text.trim().to_owned(),
            ));
        }
        let listed: Vec<(&str, String)> = rules
            .iter()
            .filter_map(|rule| match &rule.mode {
                Mode::Described(text) => Some((
                    rule.path.as_str(),
                    format!("- {}: {}", rule.path, shorten(text)),
                )),
                Mode::Manual => Some((rule.path.as_str(), format!("- {} (manual)", rule.path))),
                Mode::Always | Mode::Glob(_) => None,
            })
            .chain(problems.iter().map(|problem| {
                let line = format!(
                    "- {} (unreadable: {})",
                    problem.path,
                    shorten(&problem.reason)
                );
                (problem.path.as_str(), line)
            }))
            .collect();
        if !listed.is_empty() {
            out.push_str("\nRules to read with `cat` when they apply:\n");
            for (path, line) in listed {
                out.push_str(&line);
                out.push('\n');
                entries.push(PromptEntry::line("rule", path, line));
            }
        }
        if rules.iter().any(|rule| matches!(rule.mode, Mode::Glob(_))) {
            out.push_str(
                "\nRules scoped to file patterns are attached to a command's output the first time it touches a matching path.\n",
            );
        }
        Some(
            PromptBlock::new(out)
                .with_instructions(inlined)
                .with_entries(entries),
        )
    }
}

/// Every rule from both formats, sorted by path.
#[derive(Debug)]
pub(crate) struct LoadedRules {
    pub(crate) rules: Vec<Rule>,
    pub(crate) problems: Vec<Problem>,
}

/// Reads the rules once per workspace root for a registered configuration, so
/// the prompt and the attachment hook share one walk and one set of reads.
pub(crate) fn load_all(root: &Path, config: &Config) -> Arc<LoadedRules> {
    if let Some(loaded) = config
        .rules_cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(root)
    {
        return Arc::clone(loaded);
    }
    let (mut rules, mut problems) = rules::load(root, &config.rule_directories, Kind::Cursor);
    let (more, more_problems) = rules::load(root, &config.instruction_directories, Kind::Copilot);
    rules.extend(more);
    problems.extend(more_problems);
    rules.sort_by(|a, b| a.path.cmp(&b.path));
    problems.sort_by(|a, b| a.path.cmp(&b.path));
    let loaded = Arc::new(LoadedRules { rules, problems });
    config
        .rules_cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(root.to_path_buf(), Arc::clone(&loaded));
    loaded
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
mod tests;
