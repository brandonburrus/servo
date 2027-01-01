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
use serde_json::{Value, json};
use servo_agent_plugin_sdk::FOLDER_MOVED_NOTE;
use servo_agent_plugin_sdk::protocol::{CallId, Message, OutputAnnotation};
use servo_agent_plugin_sdk::{
    Error, FaultPolicy, ModelRequestAnswer, ModelRequestHook, ModelRequestInput, Result,
    SessionCtx, ToolAfterAnswer, ToolAfterHook, ToolAfterInput, ToolAfterPatch, ToolBeforeAnswer,
    ToolBeforeHook, ToolBeforeInput,
};

use crate::Config;
use crate::files::{self, Excerpt, Shown};
use crate::gate::Target;
use crate::imports;
use crate::paths;
use crate::prompt::load_all;
use crate::rules::{Mode, Rule};

/// What one command's attachments may add up to, in per-file limits. One path can
/// match many rule files and one command can name many directories, and the
/// per-file cap alone would let their sum fill the context window.
const ATTACHMENT_BUDGET_FILES: usize = 4;

const OPEN: &str = "<context_files>";
const CLOSE: &str = "</context_files>";
/// The kind of the annotation naming what a result carried:
/// `{"paths": [..]}`, relative to the workspace.
const ATTACHED: &str = "attached";
/// The kind of the annotation naming what a command printed by itself, in the same shape.
const READ: &str = "read";

/// What one session has seen: paths awaiting their call's output, what the model
/// has been sent, and the glob rules (read once per configuration).
#[derive(Default)]
struct Seen {
    pending: HashMap<CallId, Vec<PathBuf>>,
    attached: HashSet<PathBuf>,
    /// Recorded paths already checked against the workspace, so a model request
    /// does not stat every one of them again.
    known_files: HashMap<PathBuf, bool>,
    /// The rules and the configuration they were read under: a reload registers a
    /// new configuration, and rules read under the old one are not trusted.
    rules: Option<(Arc<Config>, Arc<Vec<Rule>>)>,
}

/// Rebuilds what has been attached from the requests the model is sent, by the
/// annotations on their tool results. The output's own text is never read for
/// this: a command can print anything, and only the host can name an annotation
/// with this plugin.
///
/// The request, not this process's memory, is the record of what the model has
/// been shown: a resumed session starts with an empty `Seen` and a full history,
/// and a tool output that the context policy dropped is no longer in front of the
/// model, so its files are attached again the next time they are touched.
#[derive(Debug)]
pub(crate) struct Resync;

#[async_trait]
impl ModelRequestHook for Resync {
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: ModelRequestInput, ctx: &SessionCtx) -> Result<ModelRequestAnswer> {
        let root = ctx.cwd().to_path_buf();
        ctx.with_state(|seen: &mut Seen| {
            // Every call before this request is over, and one that was refused has no output.
            seen.pending.clear();
            seen.attached =
                attached_in_cached(&input.request.messages, &root, &mut seen.known_files);
        });
        Ok(ModelRequestAnswer::unchanged())
    }
}

/// The files the tool results in `messages` are recorded as showing, by absolute
/// path. A recorded path is believed only when it names a file that exists.
#[cfg(test)]
fn attached_in(messages: &[Message], root: &Path) -> HashSet<PathBuf> {
    let mut known = HashMap::new();
    attached_in_cached(messages, root, &mut known)
}

fn attached_in_cached(
    messages: &[Message],
    root: &Path,
    known: &mut HashMap<PathBuf, bool>,
) -> HashSet<PathBuf> {
    let mut shown = HashSet::new();
    for message in messages {
        // What was shown before the folder changed is shown again, since the
        // same relative path now names a file of another folder.
        if let Message::Developer { content } = message
            && content.starts_with(FOLDER_MOVED_NOTE)
        {
            shown.clear();
        }
        let Message::Tool { annotations, .. } = message else {
            continue;
        };
        let labels = annotations
            .iter()
            .filter(|annotation| {
                annotation.plugin == crate::PLUGIN_ID
                    && [ATTACHED, READ].contains(&annotation.kind.as_str())
            })
            .filter_map(|annotation| annotation.data.get("paths").and_then(Value::as_array))
            .flatten()
            .filter_map(Value::as_str);
        for label in labels {
            let path = root.join(label);
            let exists = *known.entry(path.clone()).or_insert_with(|| path.is_file());
            if exists {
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
impl ToolBeforeHook for Track {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Last
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }

    async fn call(&self, input: ToolBeforeInput, ctx: &SessionCtx) -> Result<ToolBeforeAnswer> {
        {
            let call = input.call;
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
        Ok(ToolBeforeAnswer::unchanged())
    }
}

#[derive(Debug)]
pub(crate) struct Attach(pub(crate) Arc<Config>);

#[async_trait]
impl ToolAfterHook for Attach {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Early
    }

    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        let mut output = input.output;
        let root = ctx.cwd();
        let Some(touched) = ctx.with_state(|seen: &mut Seen| seen.pending.remove(&output.call_id))
        else {
            return Ok(ToolAfterAnswer::unchanged());
        };
        let rules = self.rules(root, ctx).await?;
        let candidates = self.candidates(root, &touched, &rules);
        let unread = ctx.with_state(|seen: &mut Seen| {
            candidates
                .into_iter()
                .filter(|candidate| !seen.attached.contains(candidate.path()))
                .collect::<Vec<_>>()
        });
        if unread.is_empty() {
            return Ok(ToolAfterAnswer::unchanged());
        }
        // Git is asked about them, and files are read.
        let (attach, at) = (Self(Arc::clone(&self.0)), root.to_path_buf());
        let read = tokio::task::spawn_blocking(move || attach.read(&at, unread, &rules));
        let found = read
            .await
            .map_err(|error| Error::Other(error.to_string()))?;
        let (fresh, copies, omitted, printed) = ctx.with_state(|seen: &mut Seen| {
            let budget = self.0.limits.bytes.saturating_mul(ATTACHMENT_BUDGET_FILES);
            let mut spent = 0;
            let mut fresh: Vec<Shown> = Vec::new();
            let mut omitted: Vec<PathBuf> = Vec::new();
            let mut printed: Vec<PathBuf> = Vec::new();
            for file in found.shown {
                if seen.attached.contains(&file.path) {
                    continue;
                }
                // Reading the file itself already put its text in the output.
                if touched.contains(&file.path) && output_has(&output.text, &file.excerpt) {
                    seen.attached.insert(file.path.clone());
                    printed.push(file.path);
                    continue;
                }
                if spent + file.excerpt.text.len() > budget {
                    omitted.push(file.path);
                    continue;
                }
                spent += file.excerpt.text.len();
                seen.attached.insert(file.path.clone());
                fresh.push(file);
            }
            (fresh, found.copies, omitted, printed)
        });
        if fresh.is_empty() && omitted.is_empty() && printed.is_empty() {
            return Ok(ToolAfterAnswer::unchanged());
        }
        if !fresh.is_empty() || !omitted.is_empty() {
            let text = render(&output.text, root, &fresh, &omitted);
            output.set_text(text);
        }
        let mut patch = ToolAfterPatch::new(output.text);
        if !fresh.is_empty() {
            // A copy of a file that is shown was shown with it.
            let paths = fresh.iter().map(|file| &file.path).chain(&copies);
            let paths: Vec<String> = paths.map(|path| label(root, path)).collect();
            let data = json!({ "paths": paths });
            patch = patch.with_annotation(OutputAnnotation::new(ATTACHED, data));
        }
        if !printed.is_empty() {
            let paths: Vec<String> = printed.iter().map(|path| label(root, path)).collect();
            let data = json!({ "paths": paths });
            patch = patch.with_annotation(OutputAnnotation::new(READ, data));
        }
        Ok(ToolAfterAnswer::Continue { patch: Some(patch) })
    }
}

/// What one command brings, read.
struct Found {
    /// In the order the model reads it, each file before what it imports.
    shown: Vec<Shown>,
    /// Files that have the text of another one here, or lead to it.
    copies: Vec<PathBuf>,
}

impl Attach {
    /// The rules for some files, read once for a configuration.
    async fn rules(&self, root: &Path, ctx: &SessionCtx) -> Result<Arc<Vec<Rule>>> {
        let known = ctx.with_state(|seen: &mut Seen| match &seen.rules {
            Some((config, rules)) if Arc::ptr_eq(config, &self.0) => Some(Arc::clone(rules)),
            _ => None,
        });
        if let Some(rules) = known {
            return Ok(rules);
        }
        let (config, root) = (Arc::clone(&self.0), root.to_path_buf());
        let read = tokio::task::spawn_blocking(move || {
            let loaded = load_all(&root, &config);
            let rules = loaded.rules.iter();
            let rules = rules.filter(|rule| matches!(rule.mode, Mode::Glob(_)));
            Arc::new(rules.cloned().collect::<Vec<Rule>>())
        });
        let rules = read
            .await
            .map_err(|error| Error::Other(error.to_string()))?;
        ctx.with_state(|seen: &mut Seen| {
            seen.rules = Some((Arc::clone(&self.0), Arc::clone(&rules)));
        });
        Ok(rules)
    }

    /// Read `candidates`, some of which are of `rules`, and what they import.
    fn read(&self, root: &Path, candidates: Vec<Candidate>, rules: &[Rule]) -> Found {
        let limits = self.0.limits;
        let mut found = Found {
            shown: Vec::new(),
            copies: Vec::new(),
        };
        let mut own = files::Seen::default();
        let mut files = Vec::new();
        let importer = self.0.importer(root);
        let nested = candidates.iter().filter(|it| it.rule.is_none());
        let nested = nested.map(|it| it.path.clone()).collect();
        let mut allowed: HashMap<PathBuf, Target> = importer
            .gate
            .nested(nested)
            .into_iter()
            .map(|target| (target.path.clone(), target))
            .collect();
        for candidate in candidates {
            let path = candidate.path;
            if let Some(rule) = candidate.rule.and_then(|at| rules.get(at)) {
                let excerpt = files::cap_of(&rule.body, limits, rule.body_total, rule.body_lines);
                files.push(Shown::new(root, path, excerpt));
                continue;
            }
            let Some(target) = allowed.remove(&path) else {
                continue;
            };
            if own.has(&target.real) {
                found.copies.push(path);
                continue;
            }
            let file = importer.gate.open(&target);
            let Some(excerpt) = file.and_then(|file| files::excerpt(file, limits)) else {
                continue;
            };
            let is_empty = excerpt.text.trim().is_empty();
            match own.add(target.real, excerpt) {
                Some(excerpt) => files.push(Shown::new(root, path, excerpt)),
                None if is_empty => {}
                None => found.copies.push(path),
            }
        }
        let imports = |file: &Shown| {
            imports::follows(&file.path) && !imports::named(&file.excerpt.text).is_empty()
        };
        if !files.iter().any(imports) {
            found.shown = files;
            return found;
        }
        // What is in the prompt is not shown again.
        let _ = self.0.root_files(root, &mut own);
        for file in files {
            found.shown.extend(importer.with_imports(file, &mut own));
        }
        found
    }

    /// The paths this call could pull in, without reading any file yet, in the
    /// order they should read: nested context files shallowest first, then
    /// matching rules.
    fn candidates(&self, root: &Path, touched: &[PathBuf], rules: &[Rule]) -> Vec<Candidate> {
        let mut found: Vec<Candidate> = Vec::new();
        let mut queued: HashSet<PathBuf> = HashSet::new();
        if self.0.read_nested {
            for path in touched {
                for nested in files::nested_for(root, path, &self.0.nested_names) {
                    if queued.insert(nested.clone()) {
                        found.push(Candidate {
                            path: nested,
                            rule: None,
                        });
                    }
                }
            }
        }
        for path in touched {
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            let relative = relative.to_string_lossy().replace('\\', "/");
            for (at, rule) in rules.iter().enumerate() {
                if !rule.matches(&relative) {
                    continue;
                }
                let path = root.join(&rule.path);
                if queued.insert(path.clone()) {
                    found.push(Candidate {
                        path,
                        rule: Some(at),
                    });
                }
            }
        }
        found
    }
}

/// One path a command's output might attach, before its text is read.
struct Candidate {
    path: PathBuf,
    /// Which rule it is, when it is one.
    rule: Option<usize>,
}

impl Candidate {
    fn path(&self) -> &Path {
        &self.path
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
/// A body cannot close or reopen the block: its tags are escaped, so the model
/// reads all of it as the file's text.
fn render(output: &str, root: &Path, fresh: &[Shown], omitted: &[PathBuf]) -> String {
    let mut text = output.to_owned();
    if !text.ends_with('\n') && !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&format!("\n{OPEN}\n"));
    for file in fresh {
        let label = &file.label;
        let body = file
            .render()
            .replace(CLOSE, "<\\/context_files>")
            .replace(OPEN, "<\\context_files>");
        text.push_str(&format!("[{label}]\n{body}\n\n"));
    }
    if !omitted.is_empty() {
        let names: Vec<String> = omitted.iter().map(|path| label(root, path)).collect();
        text.push_str(&format!(
            "[{} more context files over the attachment limit, read them with cat: {}]\n\n",
            names.len(),
            names.join(", ")
        ));
    }
    text.push_str(&format!("{CLOSE}\n"));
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
