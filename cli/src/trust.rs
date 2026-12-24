//! `servo trust`: inspect, grant, and revoke trust for the current project root.
//!
//! Trust lives outside project config in `$SERVO_HOME/trust.json`, so this
//! command needs neither a user config nor a model provider.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;

use servo_agent_core::{
    ConfigOverride, LoadedConfig, ProjectConfigPolicy, ProjectContent, ProjectRoot, Sources,
    Standing, TrustDenyBehavior, TrustError, TrustStore, in_repository, load_prompt_config_report,
    project_config_files,
};
use servo_agent_sdk::{StartupQuestion, Warning};

use crate::app;
use crate::args::{Fail, TrustArgs};
use crate::style;

/// What a surface does after its startup question is answered.
#[derive(Debug)]
pub(crate) enum Decision {
    /// Stop without opening the surface.
    Quit,
    /// Open the surface with this policy, and show `warning` when one is set.
    Continue {
        policy: ProjectConfigPolicy,
        warning: Option<Warning>,
    },
}

/// An untrusted workspace a surface must ask about before opening a session.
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
    pub(crate) fn answer(&self, accept: bool) -> Result<Decision, Fail> {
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
            return Ok(Decision::Continue {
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

/// Decide whether `cwd` needs a trust question in a surface before it opens.
///
/// A refused untrusted project is asked about in the surface once; declining
/// follows the user's `trust.deny_behavior`: quit, or continue with every layer
/// of the untrusted project's config skipped.
pub(crate) struct Inspection {
    pub question: Option<Question>,
    /// The workspace config already loaded when no trust question is needed,
    /// so startup can register plugins and read TUI settings without reading
    /// the layers again.
    pub loaded: Option<LoadedConfig>,
}

pub(crate) fn inspect(
    cwd: Option<&Path>,
    overrides: &[ConfigOverride],
) -> Result<Inspection, Fail> {
    let mut sources = Sources::from_process()
        .map_err(app::fail_from)?
        .with_overrides(overrides);
    if let Some(cwd) = cwd {
        sources.cwd = cwd.to_path_buf();
    }
    inspect_with_loaded(&sources)
}

#[cfg(test)]
fn inspect_with(sources: &Sources) -> Result<Option<Question>, Fail> {
    Ok(inspect_with_loaded(sources)?.question)
}

fn inspect_with_loaded(sources: &Sources) -> Result<Inspection, Fail> {
    match LoadedConfig::read(sources) {
        Ok(loaded) => {
            let setup = loaded.prompt_setup();
            if !in_repository(&sources.cwd) && project_config_files(&sources.cwd).is_empty() {
                return Ok(Inspection {
                    question: None,
                    loaded: Some(loaded),
                });
            }
            let content = ProjectContent::resolve(&sources.cwd).map_err(trust_fail)?;
            let root = content.root().clone();
            let store = TrustStore::for_env(&sources.env).map_err(trust_fail)?;
            let Standing::Untrusted(why) = store.standing(&content).map_err(trust_fail)? else {
                return Ok(Inspection {
                    question: None,
                    loaded: Some(loaded),
                });
            };
            let why = because(why.as_deref());
            Ok(Inspection {
                question: Some(Question {
                    sources: sources.clone(),
                    content,
                    ask: StartupQuestion::new(
                        format!("Project {root} is not trusted{why}."),
                        "Trust this project?",
                        vec!["Trust".to_owned(), "Decline".to_owned()],
                    ),
                    deny: setup.trust.deny_behavior,
                }),
                loaded: None,
            })
        }
        Err(error) => {
            let Some(gate) = error.trust_gate() else {
                return Err(app::fail_from(error));
            };
            let root = gate.root().clone();
            let content = ProjectContent::resolve(&sources.cwd).map_err(trust_fail)?;
            let keys = gate.keys().join(", ");
            let why = because(gate.why());
            let skipped_sources = sources
                .clone()
                .with_project_config(ProjectConfigPolicy::SkipUntrusted);
            let (setup, _) = load_prompt_config_report(&skipped_sources).map_err(app::fail_from)?;
            Ok(Inspection {
                question: Some(Question {
                    sources: sources.clone(),
                    content,
                    ask: StartupQuestion::new(
                        format!("Project {root} is not trusted{why}, and its config sets {keys}."),
                        "Trust this project and load its config?",
                        vec!["Trust".to_owned(), "Decline".to_owned()],
                    ),
                    deny: setup.trust.deny_behavior,
                }),
                loaded: None,
            })
        }
    }
}

fn decline(
    sources: &Sources,
    root: &ProjectRoot,
    behavior: TrustDenyBehavior,
    policy: ProjectConfigPolicy,
) -> Result<Decision, Fail> {
    match behavior {
        TrustDenyBehavior::Quit => Ok(Decision::Quit),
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
                format!("project {root} is not trusted")
            } else {
                format!(
                    "project {root} is not trusted: skipped config keys {}",
                    listed.join(", ")
                )
            };
            Ok(Decision::Continue {
                policy,
                warning: Some(Warning::new(
                    warning,
                    "run servo trust in the project directory to trust it, then restart servo",
                )),
            })
        }
    }
}

pub(crate) fn run(args: TrustArgs) -> Result<u8, Fail> {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let cwd = std::env::current_dir().map_err(|error| {
        Fail::new(
            format!("the current directory could not be read: {error}"),
            "run servo trust from an existing project directory",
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
            let standing = store.standing(&content).map_err(trust_fail)?;
            if json {
                let line = serde_json::json!({
                    "root": root.as_path().to_string_lossy(),
                    "trusted": !matches!(standing, Standing::Untrusted(_)),
                });
                writeln!(out, "{line}").map_err(write_error)?;
            } else {
                writeln!(out, "{}", style::stdout(format_args!("Project: {root}")))
                    .map_err(write_error)?;
                let trusted = match standing {
                    Standing::Granted => "yes".to_owned(),
                    Standing::Inherited(main) => format!("yes, inherited from {main}"),
                    Standing::Untrusted(why) => format!("no{}", because(why.as_deref())),
                    _ => "no".to_owned(),
                };
                writeln!(out, "{}", style::stdout(format_args!("Trusted: {trusted}")))
                    .map_err(write_error)?;
            }
        }
        TrustArgs::Grant => {
            let changed = store.grant(&content).map_err(trust_fail)?;
            let line = if changed {
                format!("Trusted {root}.")
            } else {
                format!("{root} was already trusted.")
            };
            writeln!(out, "{}", style::stdout(&line)).map_err(write_error)?;
        }
        TrustArgs::Revoke => {
            let changed = store.revoke(&root).map_err(trust_fail)?;
            let line = match store.standing(&content).map_err(trust_fail)? {
                // Saying it is revoked would be wrong: the project is still trusted.
                Standing::Inherited(main) => format!(
                    "{root} is still trusted: it inherits that from {main}. Run servo trust revoke there to end it."
                ),
                _ if changed => format!("Revoked trust for {root}."),
                _ => format!("{root} was not trusted."),
            };
            writeln!(out, "{}", style::stdout(&line)).map_err(write_error)?;
        }
    }
    out.flush().map_err(write_error)?;
    Ok(0)
}

/// `why` as it follows "not trusted" in a sentence.
fn because(why: Option<&str>) -> String {
    why.map_or_else(String::new, |why| format!(" ({why})"))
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
mod tests;
