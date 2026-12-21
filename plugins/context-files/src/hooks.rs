//! Attaching context files to the output of the command that touched them.
//!
//! Three hooks cooperate through per-session state. `Track` runs last at
//! `tool_before`, so it reads the command after every other plugin has rewritten
//! it, and remembers which paths that call named. `Attach` runs at `tool_after`,
//! ahead of the secrets redactor, so what it appends is redacted like the rest of
//! the output. `Resync` runs on every model request and works out what the model
//! has actually been sent.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::protocol::{CallId, HookPoint, Message};
use servo_agent_sdk::{FaultPolicy, Hook, HookEvent, HookOutcome, Result, SessionCtx};

use crate::Config;
use crate::files::{self, Excerpt};
use crate::paths;
use crate::prompt::load_all;
use crate::rules::{Mode, Rule};

/// After every plugin that rewrites a command, so the command read is the one that runs.
const TRACK_PRIORITY: i32 = 1000;
/// Before the secrets redactor (100).
const ATTACH_PRIORITY: i32 = 50;
/// What one command's attachments may add up to, in per-file limits. One path can
/// match many rule files and one command can name many directories, and the
/// per-file cap alone would let their sum fill the context window.
const ATTACHMENT_BUDGET_FILES: usize = 4;

const OPEN: &str = "<context_files>";
const CLOSE: &str = "</context_files>";
const MANIFEST: &str = "attached: ";

/// What one session has seen: paths awaiting their call's output, what the model
/// has been sent, and the glob rules (read once per configuration).
#[derive(Default)]
struct Seen {
    pending: HashMap<CallId, Vec<PathBuf>>,
    attached: HashSet<PathBuf>,
    /// The rules and the configuration they were read under: a reload registers a
    /// new configuration, and rules read under the old one are not trusted.
    rules: Option<(Arc<Config>, Arc<Vec<Rule>>)>,
}

/// Rebuilds what has been attached from the requests the model is sent.
///
/// The request, not this process's memory, is the record of what the model has
/// been shown: a resumed session starts with an empty `Seen` and a full history,
/// and a tool output that the context policy dropped is no longer in front of the
/// model, so its files are attached again the next time they are touched.
#[derive(Debug)]
pub(crate) struct Resync;

#[async_trait]
impl Hook for Resync {
    fn point(&self) -> HookPoint {
        HookPoint::ModelRequest
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        if let HookEvent::ModelRequest { request } = event {
            let shown = attached_in(&request.messages, ctx.cwd());
            ctx.with_state(|seen: &mut Seen| seen.attached = shown);
        }
        Ok(HookOutcome::Continue)
    }
}

/// The files the attachment blocks in `messages` already showed, by absolute path.
///
/// Each block ends with a manifest line naming what it carried, after every file
/// body, and a body cannot contain the block's closing tag (it is escaped when
/// written). The last complete block counts wherever it sits, so a meter or a
/// later hook appending text after it does not make the model forget it. A label
/// is believed only when it names a file that exists.
fn attached_in(messages: &[Message], root: &Path) -> HashSet<PathBuf> {
    let mut shown = HashSet::new();
    for message in messages {
        let Message::Tool { content, .. } = message else {
            continue;
        };
        let lines: Vec<&str> = content.lines().collect();
        let Some(close) = lines.iter().rposition(|line| *line == CLOSE) else {
            continue;
        };
        let Some(open) = lines[..close].iter().rposition(|line| *line == OPEN) else {
            continue;
        };
        let manifest = lines[open + 1..close]
            .iter()
            .rev()
            .find_map(|line| line.strip_prefix(MANIFEST));
        let labels: Vec<String> = manifest
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default();
        for label in labels {
            let path = root.join(label);
            if path.is_file() {
                shown.insert(path);
            }
        }
    }
    shown
}

#[derive(Debug)]
pub(crate) struct Track {
    pub(crate) home: Option<PathBuf>,
}

#[async_trait]
impl Hook for Track {
    fn point(&self) -> HookPoint {
        HookPoint::ToolBefore
    }

    fn priority(&self) -> i32 {
        TRACK_PRIORITY
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        if let HookEvent::ToolBefore { call } = event {
            let touched = paths::touched(
                &call.args.command,
                call.args.dir.as_deref(),
                ctx.cwd(),
                self.home.as_deref(),
            );
            let id = call.call_id.clone();
            // Replace or drop the entry on every call: a call that failed before its
            // output left one behind, and a provider may reuse an id.
            ctx.with_state(|seen: &mut Seen| {
                if touched.is_empty() {
                    seen.pending.remove(&id);
                } else {
                    seen.pending.insert(id, touched);
                }
            });
        }
        Ok(HookOutcome::Continue)
    }
}

#[derive(Debug)]
pub(crate) struct Attach(pub(crate) Arc<Config>);

#[async_trait]
impl Hook for Attach {
    fn point(&self) -> HookPoint {
        HookPoint::ToolAfter
    }

    fn priority(&self) -> i32 {
        ATTACH_PRIORITY
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::ToolAfter { output } = event else {
            return Ok(HookOutcome::Continue);
        };
        let root = ctx.cwd();
        let Some(touched) = ctx.with_state(|seen: &mut Seen| seen.pending.remove(&output.call_id))
        else {
            return Ok(HookOutcome::Continue);
        };
        let rules = ctx.with_state(|seen: &mut Seen| match &seen.rules {
            Some((config, rules)) if Arc::ptr_eq(config, &self.0) => Arc::clone(rules),
            _ => {
                let rules: Arc<Vec<Rule>> = Arc::new(
                    load_all(root, &self.0)
                        .0
                        .into_iter()
                        .filter(|rule| matches!(rule.mode, Mode::Glob(_)))
                        .collect(),
                );
                seen.rules = Some((Arc::clone(&self.0), Arc::clone(&rules)));
                rules
            }
        });
        let candidates = self.candidates(root, &touched, &rules);
        let (fresh, omitted) = ctx.with_state(|seen: &mut Seen| {
            let budget = self.0.limits.bytes.saturating_mul(ATTACHMENT_BUDGET_FILES);
            let mut spent = 0;
            let mut fresh: Vec<(PathBuf, Excerpt)> = Vec::new();
            let mut omitted: Vec<PathBuf> = Vec::new();
            for (path, excerpt) in candidates {
                if seen.attached.contains(&path) {
                    continue;
                }
                // Reading the file itself already put its text in the output.
                if touched.contains(&path) && output_has(&output.text, &excerpt) {
                    seen.attached.insert(path);
                    continue;
                }
                if spent + excerpt.text.len() > budget {
                    omitted.push(path);
                    continue;
                }
                spent += excerpt.text.len();
                seen.attached.insert(path.clone());
                fresh.push((path, excerpt));
            }
            (fresh, omitted)
        });
        if fresh.is_empty() && omitted.is_empty() {
            return Ok(HookOutcome::Continue);
        }
        output.set_text(render(&output.text, root, &fresh, &omitted));
        Ok(HookOutcome::Continue)
    }
}

impl Attach {
    /// The files this call's paths pull in, with their text, in the order they
    /// should read: nested context files shallowest first, then matching rules.
    fn candidates(
        &self,
        root: &Path,
        touched: &[PathBuf],
        rules: &[Rule],
    ) -> Vec<(PathBuf, Excerpt)> {
        let mut found: Vec<(PathBuf, Excerpt)> = Vec::new();
        let mut push = |path: PathBuf, excerpt: Option<Excerpt>| {
            if let Some(excerpt) = excerpt
                && !found.iter().any(|(known, _)| *known == path)
            {
                found.push((path, excerpt));
            }
        };
        if self.0.read_nested {
            for path in touched {
                for nested in files::nested_for(root, path, &self.0.nested_names) {
                    let excerpt = files::contained(root, &nested)
                        .then(|| files::excerpt(&nested, self.0.limits))
                        .flatten();
                    push(nested, excerpt);
                }
            }
        }
        for path in touched {
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            let relative = relative.to_string_lossy().replace('\\', "/");
            for rule in rules.iter().filter(|rule| rule.matches(&relative)) {
                let excerpt = files::cap_of(&rule.body, self.0.limits, rule.body_total);
                push(root.join(&rule.path), Some(excerpt));
            }
        }
        found
    }
}

/// Whether a command's own output already carries `excerpt`, so naming the file
/// was reading it. Naming it (`ls sub/AGENTS.md`) is not.
fn output_has(output: &str, excerpt: &Excerpt) -> bool {
    let needle: String = excerpt.text.trim().chars().take(200).collect();
    !needle.is_empty() && output.contains(&needle)
}

/// The output with the attachment block after it.
///
/// A body cannot close or reopen the block: its tags are escaped, so the manifest
/// on the last line is the only thing `attached_in` will believe.
fn render(output: &str, root: &Path, fresh: &[(PathBuf, Excerpt)], omitted: &[PathBuf]) -> String {
    let mut text = output.to_owned();
    if !text.ends_with('\n') && !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&format!("\n{OPEN}\n"));
    let mut labels = Vec::new();
    for (path, excerpt) in fresh {
        let label = label(root, path);
        let body = excerpt
            .render(&label)
            .replace(CLOSE, "<\\/context_files>")
            .replace(OPEN, "<\\context_files>");
        text.push_str(&format!("[{label}]\n{body}\n\n"));
        labels.push(label);
    }
    if !omitted.is_empty() {
        let names: Vec<String> = omitted.iter().map(|path| label(root, path)).collect();
        text.push_str(&format!(
            "[{} more context files over the attachment limit, read them with cat: {}]\n\n",
            names.len(),
            names.join(", ")
        ));
    }
    let manifest = serde_json::to_string(&labels).unwrap_or_else(|_| "[]".to_owned());
    text.push_str(&format!("{MANIFEST}{manifest}\n{CLOSE}\n"));
    text
}

fn label(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests;
