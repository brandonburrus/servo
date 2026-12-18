//! Attaching context files to the output of the command that touched them.
//!
//! Two hooks cooperate through per-session state. `Track` runs last at
//! `tool_before`, so it reads the command after every other plugin has rewritten
//! it, and remembers which paths that call named. `Attach` runs at `tool_after`,
//! ahead of the secrets redactor, so what it appends is redacted like the rest of
//! the output.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::protocol::{CallId, HookPoint};
use servo_agent_sdk::{Hook, HookEvent, HookOutcome, Result, SessionCtx};

use crate::files;
use crate::paths;
use crate::prompt::load_all;
use crate::rules::Rule;
use crate::{Config, files::Excerpt};

/// After every plugin that rewrites a command, so the command read is the one that runs.
const TRACK_PRIORITY: i32 = 1000;
/// Before the secrets redactor (100).
const ATTACH_PRIORITY: i32 = 50;

/// What one session has seen: paths awaiting their call's output, what has been
/// attached already, and the glob rules (read once, on first use).
#[derive(Default)]
struct Seen {
    pending: HashMap<CallId, Vec<PathBuf>>,
    attached: HashSet<PathBuf>,
    rules: Option<Arc<Vec<Rule>>>,
}

#[derive(Debug)]
pub(crate) struct Track;

#[async_trait]
impl Hook for Track {
    fn point(&self) -> HookPoint {
        HookPoint::ToolBefore
    }

    fn priority(&self) -> i32 {
        TRACK_PRIORITY
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        if let HookEvent::ToolBefore { call } = event {
            let touched = paths::touched(&call.args.command, call.args.dir.as_deref(), ctx.cwd());
            if !touched.is_empty() {
                let id = call.call_id.clone();
                ctx.with_state(|seen: &mut Seen| seen.pending.insert(id, touched));
            }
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
        let rules = ctx.with_state(|seen: &mut Seen| {
            Arc::clone(seen.rules.get_or_insert_with(|| {
                Arc::new(
                    load_all(root, &self.0)
                        .0
                        .into_iter()
                        .filter(is_glob)
                        .collect(),
                )
            }))
        });
        let candidates = self.candidates(root, &touched, &rules);
        let fresh: Vec<(String, Excerpt)> = ctx.with_state(|seen: &mut Seen| {
            candidates
                .into_iter()
                .filter(|(path, _)| !touched.contains(path))
                .filter(|(path, _)| seen.attached.insert(path.clone()))
                .filter_map(|(path, body)| body.map(|body| (label(root, &path), body)))
                .collect()
        });
        if fresh.is_empty() {
            return Ok(HookOutcome::Continue);
        }
        let mut text = output.text.clone();
        if !text.ends_with('\n') && !text.is_empty() {
            text.push('\n');
        }
        text.push_str("\n<context_files>\n");
        for (label, excerpt) in &fresh {
            text.push_str(&format!("[{label}]\n{}\n\n", excerpt.render(label)));
        }
        text.push_str("</context_files>\n");
        output.set_text(text);
        Ok(HookOutcome::Continue)
    }
}

impl Attach {
    /// The files this call's paths pull in, in the order they should read: nested
    /// context files shallowest first, then the rules that match.
    fn candidates(
        &self,
        root: &Path,
        touched: &[PathBuf],
        rules: &[Rule],
    ) -> Vec<(PathBuf, Option<Excerpt>)> {
        let mut found: Vec<(PathBuf, Option<Excerpt>)> = Vec::new();
        let mut push = |path: PathBuf, body: Option<Excerpt>| {
            if !found.iter().any(|(known, _)| *known == path) {
                found.push((path, body));
            }
        };
        if self.0.read_nested {
            for path in touched {
                for nested in files::nested_for(root, path, &self.0.nested_names) {
                    let body = files::excerpt(&nested);
                    push(nested, body);
                }
            }
        }
        for path in touched {
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            let relative = relative.to_string_lossy().replace('\\', "/");
            for rule in rules.iter().filter(|rule| rule.matches(&relative)) {
                push(root.join(&rule.path), Some(files::cap(&rule.body)));
            }
        }
        found
    }
}

fn is_glob(rule: &Rule) -> bool {
    matches!(rule.mode, crate::rules::Mode::Glob(_))
}

fn label(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;
    use servo_agent_sdk::protocol::{BashArgs, SessionId};
    use servo_agent_sdk::{BashCall, BashOutput, SessionState};
    use std::fs;

    struct Fixture {
        dir: tempfile::TempDir,
        ctx: SessionCtx,
        track: Track,
        attach: Attach,
        next: u32,
    }

    impl Fixture {
        fn new(settings: serde_json::Value) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(dir.path()).unwrap();
            fs::write(root.join("AGENTS.md"), "root").unwrap();
            fs::create_dir_all(root.join("sub/deep")).unwrap();
            fs::write(root.join("sub/AGENTS.md"), "sub rules").unwrap();
            fs::create_dir_all(root.join(".cursor/rules")).unwrap();
            fs::write(
                root.join(".cursor/rules/rs.mdc"),
                "---\nglobs: **/*.rs\n---\nRust style",
            )
            .unwrap();
            let config = Arc::new(
                Config::resolve(serde_json::from_value::<Settings>(settings).unwrap()).unwrap(),
            );
            let ctx = SessionState::new().ctx(&SessionId::from("sess_1"), &root, "context_files");
            Self {
                dir,
                ctx,
                track: Track,
                attach: Attach(config),
                next: 0,
            }
        }

        /// Run one bash call through both hooks and return what the model reads.
        async fn run(&mut self, command: &str, output: &str) -> String {
            self.next += 1;
            let call_id = CallId::new(format!("call_{}", self.next));
            let mut call = BashCall {
                args: BashArgs {
                    command: command.to_owned(),
                    description: String::new(),
                    dir: None,
                    timeout: None,
                },
                call_id: call_id.clone(),
            };
            self.track
                .call(&mut HookEvent::ToolBefore { call: &mut call }, &self.ctx)
                .await
                .unwrap();
            let mut result = BashOutput {
                call_id,
                exit_code: Some(0),
                signal: None,
                timed_out: false,
                interrupted: false,
                duration_ms: 1,
                text: output.to_owned(),
                truncated: false,
                output_path: None,
                output_bytes: output.len() as u64,
                output_lines: 1,
                binary: false,
            };
            let outcome = self
                .attach
                .call(
                    &mut HookEvent::ToolAfter {
                        output: &mut result,
                    },
                    &self.ctx,
                )
                .await
                .unwrap();
            assert_eq!(outcome, HookOutcome::Continue);
            result.text
        }
    }

    #[tokio::test]
    async fn touching_a_directory_attaches_its_context_file_once() {
        let mut fixture = Fixture::new(serde_json::json!({}));
        let first = fixture.run("ls sub/deep", "out").await;
        assert!(first.starts_with("out\n"));
        assert!(first.contains("<context_files>\n[sub/AGENTS.md]\nsub rules"));
        let second = fixture.run("ls sub/deep", "out").await;
        assert_eq!(second, "out", "already attached this session");
    }

    #[tokio::test]
    async fn a_matching_glob_rule_attaches_and_a_non_matching_path_does_not() {
        let mut fixture = Fixture::new(serde_json::json!({ "read_nested": false }));
        let hit = fixture.run("cat src/new.rs", "").await;
        assert!(hit.contains("[.cursor/rules/rs.mdc]\nRust style"));
        let miss = fixture.run("cat notes.txt", "x").await;
        assert_eq!(miss, "x");
    }

    #[tokio::test]
    async fn a_command_naming_no_path_is_untouched() {
        let mut fixture = Fixture::new(serde_json::json!({}));
        assert_eq!(fixture.run("pwd", "/work").await, "/work");
    }

    #[tokio::test]
    async fn reading_the_context_file_itself_does_not_echo_it_twice() {
        let mut fixture = Fixture::new(serde_json::json!({}));
        let text = fixture.run("cat sub/AGENTS.md", "sub rules").await;
        assert_eq!(text, "sub rules");
    }

    #[tokio::test]
    async fn read_nested_off_attaches_no_context_files() {
        let mut fixture = Fixture::new(serde_json::json!({ "read_nested": false }));
        assert_eq!(fixture.run("ls sub/deep", "out").await, "out");
    }

    #[tokio::test]
    async fn a_path_outside_the_workspace_attaches_nothing() {
        let mut fixture = Fixture::new(serde_json::json!({}));
        let outside = fixture.dir.path().parent().unwrap().join("other/AGENTS.md");
        let command = format!("cat {}", outside.display());
        assert_eq!(fixture.run(&command, "x").await, "x");
    }

    #[tokio::test]
    async fn a_call_that_never_reached_tool_before_is_ignored() {
        let fixture = Fixture::new(serde_json::json!({}));
        let mut result = BashOutput {
            call_id: CallId::new("stray"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 1,
            text: "x".to_owned(),
            truncated: false,
            output_path: None,
            output_bytes: 1,
            output_lines: 1,
            binary: false,
        };
        fixture
            .attach
            .call(
                &mut HookEvent::ToolAfter {
                    output: &mut result,
                },
                &fixture.ctx,
            )
            .await
            .unwrap();
        assert_eq!(result.text, "x");
    }
}
