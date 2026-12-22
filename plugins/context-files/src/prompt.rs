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
        let loaded = load_all(Path::new(&env.workspace_root), &self.0);
        let (rules, problems) = (&loaded.rules, &loaded.problems);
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
