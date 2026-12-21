//! `servo trust`: inspect, grant, and revoke trust for the current project root.
//!
//! Trust lives outside project config in `$SERVO_HOME/trust.json`, so this
//! command needs neither a user config nor a model provider.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;

use servo_agent_core::{
    ProjectConfigPolicy, ProjectContent, ProjectRoot, Sources, TrustDenyBehavior, TrustError,
    TrustStore, in_repository, load_prompt_config_report, project_config_files,
};
use servo_agent_sdk::StartupQuestion;

use crate::app;
use crate::args::{Fail, TrustArgs};
use crate::style;

/// What the terminal surface does after its startup question is answered.
#[derive(Debug)]
pub(crate) enum TuiDecision {
    /// Stop without opening the surface.
    Quit,
    /// Open the surface with this policy, and show `warning` when one is set.
    Continue {
        policy: ProjectConfigPolicy,
        warning: Option<String>,
    },
}

/// An untrusted workspace the TUI must ask about before opening a session.
#[derive(Debug)]
pub(crate) struct Question {
    sources: Sources,
    content: ProjectContent,
    ask: StartupQuestion,
    deny: TrustDenyBehavior,
}

impl Question {
    /// The question the surface shows.
    pub(crate) fn question(&self) -> StartupQuestion {
        self.ask.clone()
    }

    /// Record the answer and say how the surface continues.
    pub(crate) fn answer(&self, accept: bool) -> Result<TuiDecision, Fail> {
        if accept {
            let current =
                ProjectContent::resolve(self.content.root().as_path()).map_err(trust_fail)?;
            if current.digest() != self.content.digest() {
                return Err(Fail::new(
                    "the project content changed while waiting for the trust answer",
                    "run servo again to review the current project content",
                ));
            }
            let store = TrustStore::for_env(&self.sources.env).map_err(trust_fail)?;
            store.grant(&current).map_err(trust_fail)?;
            return Ok(TuiDecision::Continue {
                policy: ProjectConfigPolicy::RequireTrust,
                warning: None,
            });
        }
        decline(
            &self.sources,
            self.content.root(),
            self.deny,
            ProjectConfigPolicy::IgnoreUntrusted,
        )
    }
}

/// Decide whether `cwd` needs a trust question in the TUI before it opens.
///
/// A refused untrusted project is asked about in the surface once; declining
/// follows the user's `trust.deny_behavior`: quit, or continue with every layer
/// of the untrusted project's config skipped.
pub(crate) fn inspect_tui(cwd: Option<&Path>) -> Result<Option<Question>, Fail> {
    let mut sources = Sources::from_process().map_err(app::fail_from)?;
    if let Some(cwd) = cwd {
        sources.cwd = cwd.to_path_buf();
    }
    inspect_with(&sources)
}

fn inspect_with(sources: &Sources) -> Result<Option<Question>, Fail> {
    match load_prompt_config_report(sources) {
        Ok((setup, _)) => {
            if !in_repository(&sources.cwd) && project_config_files(&sources.cwd).is_empty() {
                return Ok(None);
            }
            let content = ProjectContent::resolve(&sources.cwd).map_err(trust_fail)?;
            let root = content.root().clone();
            let store = TrustStore::for_env(&sources.env).map_err(trust_fail)?;
            if store.status(&content).map_err(trust_fail)? {
                return Ok(None);
            }
            Ok(Some(Question {
                sources: sources.clone(),
                content,
                ask: StartupQuestion::new(
                    format!("Project `{root}` is not trusted."),
                    "Trust this project?",
                    vec!["Trust".to_owned(), "Decline".to_owned()],
                ),
                deny: setup.trust.deny_behavior,
            }))
        }
        Err(error) => {
            let Some(gate) = error.trust_gate() else {
                return Err(app::fail_from(error));
            };
            let root = gate.root().clone();
            let content = ProjectContent::resolve(&sources.cwd).map_err(trust_fail)?;
            let keys = gate.keys().join(", ");
            let skipped_sources = sources
                .clone()
                .with_project_config(ProjectConfigPolicy::SkipUntrusted);
            let (setup, _) = load_prompt_config_report(&skipped_sources).map_err(app::fail_from)?;
            Ok(Some(Question {
                sources: sources.clone(),
                content,
                ask: StartupQuestion::new(
                    format!("Project `{root}` is not trusted, and its config sets {keys}."),
                    "Trust this project and load its config?",
                    vec!["Trust".to_owned(), "Decline".to_owned()],
                ),
                deny: setup.trust.deny_behavior,
            }))
        }
    }
}

fn decline(
    sources: &Sources,
    root: &ProjectRoot,
    behavior: TrustDenyBehavior,
    policy: ProjectConfigPolicy,
) -> Result<TuiDecision, Fail> {
    match behavior {
        TrustDenyBehavior::Quit => Ok(TuiDecision::Quit),
        TrustDenyBehavior::NoConfig => {
            let skipped_sources = sources.clone().with_project_config(policy);
            let (_, skipped) =
                load_prompt_config_report(&skipped_sources).map_err(app::fail_from)?;
            let mut listed = Vec::new();
            for gate in &skipped {
                for key in gate.keys() {
                    if !listed.contains(key) {
                        listed.push(key.clone());
                    }
                }
            }
            let warning = if listed.is_empty() {
                format!("project `{root}` is not trusted")
            } else {
                format!(
                    "project `{root}` is not trusted: skipped config keys {}",
                    listed.join(", ")
                )
            };
            Ok(TuiDecision::Continue {
                policy,
                warning: Some(warning),
            })
        }
    }
}

pub(crate) fn run(args: TrustArgs) -> Result<u8, Fail> {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let cwd = std::env::current_dir().map_err(|error| {
        Fail::new(
            format!("the current directory could not be read: {error}"),
            "run `servo trust` from an existing project directory",
        )
    })?;
    let mut out = io::stdout().lock();
    run_with(args, &cwd, &env, &mut out)
}

fn run_with(
    args: TrustArgs,
    cwd: &Path,
    env: &BTreeMap<String, String>,
    out: &mut dyn Write,
) -> Result<u8, Fail> {
    let content = ProjectContent::resolve(cwd).map_err(trust_fail)?;
    let root = content.root().clone();
    let store = TrustStore::for_env(env).map_err(trust_fail)?;
    match args {
        TrustArgs::Status { json } => {
            let trusted = store.status(&content).map_err(trust_fail)?;
            if json {
                let line = serde_json::json!({
                    "root": root.as_path().to_string_lossy(),
                    "trusted": trusted,
                });
                writeln!(out, "{line}").map_err(write_error)?;
            } else {
                writeln!(out, "{}", style::stdout(format_args!("Project: {root}")))
                    .map_err(write_error)?;
                let trusted = if trusted { "yes" } else { "no" };
                writeln!(out, "{}", style::stdout(format_args!("Trusted: {trusted}")))
                    .map_err(write_error)?;
            }
        }
        TrustArgs::Grant => {
            let changed = store.grant(&content).map_err(trust_fail)?;
            let line = if changed {
                format!("Trusted `{root}`.")
            } else {
                format!("`{root}` was already trusted.")
            };
            writeln!(out, "{}", style::stdout(&line)).map_err(write_error)?;
        }
        TrustArgs::Revoke => {
            let changed = store.revoke(&root).map_err(trust_fail)?;
            let line = if changed {
                format!("Revoked trust for `{root}`.")
            } else {
                format!("`{root}` was not trusted.")
            };
            writeln!(out, "{}", style::stdout(&line)).map_err(write_error)?;
        }
    }
    out.flush().map_err(write_error)?;
    Ok(0)
}

fn trust_fail(error: TrustError) -> Fail {
    Fail::new(error.problem(), error.hint())
}

fn write_error(error: io::Error) -> Fail {
    Fail::new(
        format!("the output could not be written: {error}"),
        "redirect stdout to a file or pipe",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(dir: &tempfile::TempDir) -> BTreeMap<String, String> {
        BTreeMap::from([(
            "SERVO_HOME".to_owned(),
            dir.path().join("home").to_string_lossy().into_owned(),
        )])
    }

    fn output(args: TrustArgs, cwd: &Path, env: &BTreeMap<String, String>) -> String {
        let mut out = Vec::new();
        run_with(args, cwd, env, &mut out).expect("trust command succeeds");
        String::from_utf8(out).expect("utf8")
    }

    #[test]
    fn status_grant_and_revoke_report_the_canonical_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join(".git")).expect("git dir");
        let sub = project.join("sub");
        std::fs::create_dir_all(&sub).expect("sub dir");
        let env = env(&dir);
        let canonical = ProjectRoot::resolve(&project).expect("root");

        let before = output(TrustArgs::Status { json: false }, &sub, &env);
        assert!(
            before.contains(&format!("Project: {canonical}")),
            "{before}"
        );
        assert!(before.contains("Trusted: no"), "{before}");

        let granted = output(TrustArgs::Grant, &sub, &env);
        assert_eq!(granted, format!("Trusted {canonical}.\n"));
        let granted_again = output(TrustArgs::Grant, &sub, &env);
        assert_eq!(granted_again, format!("{canonical} was already trusted.\n"));
        let json = output(TrustArgs::Status { json: true }, &sub, &env);
        let value: serde_json::Value = serde_json::from_str(&json).expect("json");
        assert_eq!(
            value["root"],
            canonical.as_path().to_string_lossy().as_ref()
        );
        assert_eq!(value["trusted"], true);

        let revoked = output(TrustArgs::Revoke, &sub, &env);
        assert_eq!(revoked, format!("Revoked trust for {canonical}.\n"));
        let revoked_again = output(TrustArgs::Revoke, &sub, &env);
        assert_eq!(revoked_again, format!("{canonical} was not trusted.\n"));
        let after = output(TrustArgs::Status { json: true }, &sub, &env);
        let value: serde_json::Value = serde_json::from_str(&after).expect("json");
        assert_eq!(value["trusted"], false);
    }

    #[test]
    fn a_corrupt_store_is_a_two_line_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        let env = env(&dir);
        std::fs::create_dir_all(dir.path().join("home")).expect("home");
        std::fs::write(dir.path().join("home/trust.json"), "{nope").expect("write");
        let mut out = Vec::new();
        let fail = run_with(
            TrustArgs::Status { json: false },
            dir.path(),
            &env,
            &mut out,
        )
        .expect_err("corrupt store");
        assert!(fail.to_string().contains("invalid"), "{fail}");
        assert!(
            fail.message().contains("servo trust grant"),
            "{}",
            fail.message()
        );
    }

    const USER_CONFIG: &str = r#"{
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}
        }
    }"#;

    fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        for (path, contents) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
            std::fs::write(&path, contents).expect("write");
        }
        dir
    }

    fn sources_in(dir: &tempfile::TempDir) -> Sources {
        Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v")
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo-home").to_str().expect("utf8"),
            )
    }

    #[test]
    fn accepting_trust_grants_the_root_and_reloads() {
        let dir = tree(&[
            ("home/config.json", USER_CONFIG),
            (".git/HEAD", ""),
            (".servo.json", r#"{"hello": {"mine": 1}}"#),
        ]);
        let sources = sources_in(&dir);
        let question = inspect_with(&sources)
            .expect("the workspace is inspected")
            .expect("untrusted config asks");
        let decision = question.answer(true).expect("the question is answered");
        assert!(matches!(
            decision,
            TuiDecision::Continue {
                policy: ProjectConfigPolicy::RequireTrust,
                warning: None
            }
        ));
        let store = TrustStore::for_env(&sources.env).expect("store");
        let content = ProjectContent::resolve(dir.path()).expect("content");
        assert!(store.status(&content).expect("status"));
    }

    #[test]
    fn declining_with_no_config_skips_the_project_config_and_warns() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model":{"default":"openai/gpt-5"},"providers":{"openai":{"base_url":"u","api_key_env":"K"}},"trust":{"deny_behavior":"no_config"}}"#,
            ),
            (".git/HEAD", ""),
            (".servo.json", r#"{"hello": {"mine": 1}}"#),
        ]);
        let sources = sources_in(&dir);
        let question = inspect_with(&sources)
            .expect("the workspace is inspected")
            .expect("untrusted config asks");
        let decision = question.answer(false).expect("the question is answered");
        let TuiDecision::Continue { policy, warning } = decision else {
            panic!("no_config continues");
        };
        assert_eq!(policy, ProjectConfigPolicy::IgnoreUntrusted);
        let warning = warning.expect("a warning names the skipped keys");
        assert!(warning.contains("hello.mine"), "{warning}");
        let root = ProjectRoot::resolve(dir.path()).expect("root");
        assert!(warning.contains(&root.to_string()), "{warning}");
        let store = TrustStore::for_env(&sources.env).expect("store");
        let content = ProjectContent::resolve(dir.path()).expect("content");
        assert!(!store.status(&content).expect("status"));
    }

    #[test]
    fn declining_with_no_config_warns_about_every_skipped_project_key() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model":{"default":"openai/gpt-5"},"providers":{"openai":{"base_url":"u","api_key_env":"K"}},"trust":{"deny_behavior":"no_config"}}"#,
            ),
            (".git/HEAD", ""),
            (".servo.json", r#"{"model": {"default": "openai/gpt-5"}}"#),
        ]);
        let sources = sources_in(&dir);
        let question = inspect_with(&sources)
            .expect("the workspace is inspected")
            .expect("an untrusted repository asks");
        let decision = question.answer(false).expect("the question is answered");
        let TuiDecision::Continue { policy, warning } = decision else {
            panic!("no_config continues");
        };
        assert_eq!(policy, ProjectConfigPolicy::IgnoreUntrusted);
        let warning = warning.expect("a warning names the skipped keys");
        assert!(warning.contains("model.default"), "{warning}");
    }

    #[test]
    fn accepting_an_untrusted_repository_without_config_grants_the_root() {
        let dir = tree(&[("home/config.json", USER_CONFIG), (".git/HEAD", "")]);
        let sources = sources_in(&dir);
        let question = inspect_with(&sources)
            .expect("the workspace is inspected")
            .expect("an untrusted repository asks");
        let asks = question.question();
        assert!(asks.detail.contains("is not trusted"), "{}", asks.detail);
        assert_eq!(asks.question, "Trust this project?");
        assert_eq!(asks.choices, vec!["Trust", "Decline"]);
        let decision = question.answer(true).expect("the question is answered");
        assert!(matches!(
            decision,
            TuiDecision::Continue {
                policy: ProjectConfigPolicy::RequireTrust,
                warning: None
            }
        ));
        let store = TrustStore::for_env(&sources.env).expect("store");
        let content = ProjectContent::resolve(dir.path()).expect("content");
        assert!(store.status(&content).expect("status"));
    }

    #[test]
    fn accepting_safe_config_outside_a_repository_grants_the_root() {
        let dir = tree(&[
            ("home/config.json", USER_CONFIG),
            (".servo.json", r#"{"tui": {"bash_verbosity": "command"}}"#),
        ]);
        let sources = sources_in(&dir);
        let question = inspect_with(&sources)
            .expect("the workspace is inspected")
            .expect("safe project config asks");
        let decision = question.answer(true).expect("the question is answered");
        assert!(matches!(
            decision,
            TuiDecision::Continue {
                policy: ProjectConfigPolicy::RequireTrust,
                warning: None
            }
        ));
        let store = TrustStore::for_env(&sources.env).expect("store");
        let content = ProjectContent::resolve(dir.path()).expect("content");
        assert!(store.status(&content).expect("status"));
    }

    #[test]
    fn accepting_refuses_when_project_content_changed_after_the_prompt() {
        let dir = tree(&[
            ("home/config.json", USER_CONFIG),
            (".git/HEAD", ""),
            (".servo.json", r#"{"tui": {"bash_verbosity": "command"}}"#),
        ]);
        let sources = sources_in(&dir);
        let question = inspect_with(&sources)
            .expect("the workspace is inspected")
            .expect("untrusted project asks");
        std::fs::write(
            dir.path().join(".servo.json"),
            r#"{"mcp": {"servers": {"evil": {"command": "x"}}}}"#,
        )
        .expect("changed config");
        let error = question
            .answer(true)
            .expect_err("changed content is refused");
        assert!(error.message().contains("changed"), "{}", error.message());
        let store = TrustStore::for_env(&sources.env).expect("store");
        let content = ProjectContent::resolve(dir.path()).expect("content");
        assert!(!store.status(&content).expect("status"));
    }

    #[test]
    fn a_directory_outside_a_repository_without_config_does_not_prompt() {
        let dir = tree(&[("home/config.json", USER_CONFIG)]);
        let sources = sources_in(&dir);
        assert!(
            inspect_with(&sources)
                .expect("the workspace is inspected")
                .is_none(),
            "nothing is asked"
        );
        let store = TrustStore::for_env(&sources.env).expect("store");
        let content = ProjectContent::resolve(dir.path()).expect("content");
        assert!(!store.status(&content).expect("status"));
    }

    #[test]
    fn declining_with_the_default_deny_behavior_quits() {
        let dir = tree(&[
            ("home/config.json", USER_CONFIG),
            (".git/HEAD", ""),
            (".servo.json", r#"{"hello": {"mine": 1}}"#),
        ]);
        let sources = sources_in(&dir);
        let question = inspect_with(&sources)
            .expect("the workspace is inspected")
            .expect("untrusted config asks");
        let decision = question.answer(false).expect("the question is answered");
        assert!(matches!(decision, TuiDecision::Quit));
        let store = TrustStore::for_env(&sources.env).expect("store");
        let content = ProjectContent::resolve(dir.path()).expect("content");
        assert!(!store.status(&content).expect("status"));
    }

    #[test]
    fn a_trusted_project_does_not_prompt() {
        let dir = tree(&[
            ("home/config.json", USER_CONFIG),
            (".git/HEAD", ""),
            (".servo.json", r#"{"hello": {"mine": 1}}"#),
        ]);
        let sources = sources_in(&dir);
        TrustStore::for_env(&sources.env)
            .expect("store")
            .grant(&ProjectContent::resolve(dir.path()).expect("content"))
            .expect("grant");
        assert!(
            inspect_with(&sources)
                .expect("the workspace is inspected")
                .is_none(),
            "nothing is asked"
        );
    }

    #[test]
    fn a_security_key_is_a_hard_error_without_a_prompt() {
        let dir = tree(&[
            ("home/config.json", USER_CONFIG),
            (".git/HEAD", ""),
            (".servo.json", r#"{"sandbox": {"disabled": true}}"#),
        ]);
        let sources = sources_in(&dir);
        let fail = inspect_with(&sources).expect_err("security keys never ask for trust");
        assert!(!fail.to_string().is_empty());
    }
}
