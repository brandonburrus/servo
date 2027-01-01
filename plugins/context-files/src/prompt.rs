//! The two prompt blocks: root context files, and rules.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::PromptEnv;
use servo_agent_plugin_sdk::{InstructionSource, PromptBlock, PromptContribution, PromptEntry};

use crate::Config;
use crate::files::{self, Seen, Shown};
use crate::gate::Gate;
use crate::imports::Importer;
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
        let (config, home) = (Arc::clone(&self.config), self.servo_home.clone());
        let root = PathBuf::from(&env.workspace_root);
        // Files are read, and git is asked about those that a link or an import leads to.
        let reading = tokio::task::spawn_blocking(move || {
            let mut read = Seen::default();
            let own = home.map(|home| files::user_files(&home, config.limits, &mut read));
            let found = config.root_files(&root, &mut read);
            let nested =
                config.read_nested && crate::ahead::has_nested(&root, &config.nested_names);
            (own.unwrap_or_default(), found, nested)
        });
        let (own, found, nested) = reading.await.ok()?;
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
            own.iter().for_each(|file| out.push_str(&section(file)));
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
        found.iter().for_each(|file| out.push_str(&section(file)));
        let entries = own
            .iter()
            .chain(&found)
            .map(|file| {
                PromptEntry::document(
                    "context file",
                    file.label.clone(),
                    section(file).trim().to_owned(),
                )
            })
            .collect();
        let loaded = own
            .iter()
            .chain(&found)
            .map(|file| {
                InstructionSource::new(
                    file.label.clone(),
                    "files",
                    "context_file",
                    file.excerpt.total,
                )
                .with_truncated(file.excerpt.truncated())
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

impl Config {
    pub(crate) fn importer<'a>(&'a self, root: &'a Path) -> Importer<'a> {
        Importer::new(
            root,
            self.home.as_deref(),
            self.closed.as_ref(),
            self.limits,
        )
    }

    /// The files of the workspace that are in the prompt, without what `read` has.
    pub(crate) fn root_files(&self, root: &Path, read: &mut Seen) -> Vec<Shown> {
        // These are in the prompt on their own, so an import adds nothing.
        let rules = load_all(root, self);
        let always = rules
            .rules
            .iter()
            .filter(|rule| matches!(rule.mode, Mode::Always));
        for rule in always {
            if let Ok(real) = fs::canonicalize(root.join(&rule.path)) {
                read.skip(real);
            }
        }
        files::root_files(root, &self.files, &self.importer(root), self.limits, read)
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
        let (config, root) = (Arc::clone(&self.0), PathBuf::from(&env.workspace_root));
        let reading = tokio::task::spawn_blocking(move || load_all(&root, &config));
        let loaded = reading.await.ok()?;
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
            let text = headed(&rule.path, &excerpt.render(&rule.path));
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

/// Every rule from all formats, sorted by path.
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
    let kinds = [
        (&config.rule_directories, Kind::Cursor),
        (&config.instruction_directories, Kind::Copilot),
        (&config.claude_rule_directories, Kind::Claude),
    ];
    let (mut rules, mut problems) = (Vec::new(), Vec::new());
    let gate = Gate::new(root, config.closed.as_ref());
    for (directories, kind) in kinds {
        let (more, more_problems) = rules::load(&gate, directories, kind);
        rules.extend(more);
        problems.extend(more_problems);
    }
    rules.sort_by(|a, b| a.path.cmp(&b.path));
    problems.sort_by(|a, b| a.path.cmp(&b.path));
    let rules = rules::without_copies(rules);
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
pub(crate) fn shorten(text: &str) -> String {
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

fn section(file: &Shown) -> String {
    headed(&file.label, &file.render())
}

fn headed(label: &str, text: &str) -> String {
    format!("\n## {label}\n{text}\n")
}

#[cfg(test)]
mod tests;
