//! `servo trust`: inspect, grant, and revoke trust for the current project root.
//!
//! Trust lives outside project config in `$SERVO_HOME/trust.json`, so this
//! command needs neither a user config nor a model provider.

use servo_agent_sdk::json::sorted;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;

use servo_agent_core::{
    LoadedConfig, PendingSearch, ProjectConfigPolicy, ProjectContent, ProjectRoot,
    ProjectTrustGate, ProjectWalk, Sources, Standing, TrustDenyBehavior, TrustError, TrustStore,
    are_default_dirs, in_repository, load_prompt_config_report, project_config_files,
};
use servo_agent_plugin_skills::COMMANDS_FOLDER;
use servo_agent_plugin_worktree::git::include::INCLUDE_FILE;
use servo_agent_sdk::protocol::rpc::TrustNeed;
use servo_agent_sdk::{CURSOR_MCP_FILE, PROJECT_MCP_FILE, StartupQuestion, Warning};

use crate::app;
use crate::args::{Fail, TrustArgs};
use crate::style;
use crate::table::{Gives, column};

/// What a surface does after its startup question is answered.
#[derive(Debug)]
pub(crate) enum Decision {
    /// Stop without opening the surface, and say this once the terminal is given back.
    Quit(String),
    /// Open the surface on this config, and show `warning` when one is set.
    Continue {
        loaded: Box<LoadedConfig>,
        warning: Option<Warning>,
    },
}

/// An untrusted workspace a surface must ask about before opening a session.
#[derive(Debug)]
pub(crate) struct Question {
    /// Holds no trust review: the answer can come minutes later, and is given about the
    /// project as it then is.
    sources: Sources,
    content: ProjectContent,
    /// Why it is not trusted, when that is not plain.
    why: Option<String>,
    /// The keys of its config that need trust.
    keys: Vec<String>,
    ask: StartupQuestion,
    deny: TrustDenyBehavior,
}

impl Question {
    /// What the question is about, for an app that asks it in its own words.
    pub(crate) fn need(&self) -> TrustNeed {
        let root = self.content.root().as_path();
        let mut files: Vec<String> = self
            .content
            .files()
            .into_iter()
            .map(str::to_owned)
            .collect();
        // Trust doesn't cover what is in these. The owner approves each server and sends each
        // command, but without trust there are none of them.
        let servers = server_files(&self.sources.cwd);
        files.extend(servers.filter_map(|file| {
            let file = file.strip_prefix(root).ok()?;
            Some(file.to_string_lossy().into_owned())
        }));
        files.extend(unlocked(root).map(str::to_owned));
        TrustNeed::new(root.to_path_buf(), self.content.digest().as_str())
            .with_why(self.why.clone())
            .with_files(files)
            .with_keys(self.keys.clone())
            .with_opens_without(self.deny == TrustDenyBehavior::NoConfig)
    }

    /// The question the surface shows.
    pub(crate) fn question(&self) -> StartupQuestion {
        self.ask.clone()
    }

    /// The same question about one session among others: declining opens nothing, and the
    /// surface stays.
    pub(crate) fn about_a_session(mut self) -> Self {
        if let (TrustDenyBehavior::Quit, Some(last)) = (self.deny, self.ask.choices.last_mut()) {
            *last = "Decline and do not open it".to_owned();
        }
        self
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
            // Searched in full by this read, not taken for what was just granted: a config
            // written since that walk is not the one that was accepted.
            let loaded = read_answered(&self.sources, ProjectConfigPolicy::RequireTrust)?;
            return Ok(Decision::Continue {
                loaded: Box::new(loaded),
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
    /// The workspace config the surface opens with. While a question waits for its
    /// answer an untrusted project's is ignored, so a session opened before then has none
    /// of it.
    pub loaded: LoadedConfig,
}

#[cfg(test)]
fn inspect_with(sources: &Sources) -> Result<Option<Question>, Fail> {
    Ok(inspect(sources)?.question)
}

/// The files of other tools with MCP servers that the project at `cwd` has.
fn server_files(cwd: &Path) -> impl Iterator<Item = PathBuf> {
    let files = [PROJECT_MCP_FILE, CURSOR_MCP_FILE].map(|name| cwd.join(name));
    files.into_iter().filter(|file| file.is_file())
}

/// What only does something in a trusted project at `root`, beside its servers and what trust
/// covers.
fn unlocked(root: &Path) -> impl Iterator<Item = &'static str> {
    let names = [COMMANDS_FOLDER, INCLUDE_FILE];
    names
        .into_iter()
        .filter(move |name| root.join(name).exists())
}

/// Whether trust in the project at `root` does something that its content does not show.
pub(crate) fn has_uncovered(root: &Path) -> bool {
    server_files(root).next().is_some() || unlocked(root).next().is_some()
}

/// Whether the project at `cwd` has anything that needs the owner's trust.
pub(crate) fn asks_about(cwd: &Path) -> bool {
    in_repository(cwd) || !project_config_files(cwd).is_empty() || has_uncovered(cwd)
}

pub(crate) fn inspect(sources: &Sources) -> Result<Inspection, Fail> {
    let mut reviewed = sources.clone();
    match LoadedConfig::read_reviewed(&mut reviewed) {
        Ok(loaded) => {
            let setup = loaded.prompt_setup();
            if sources.in_chats() || !asks_about(&sources.cwd) {
                return Ok(Inspection {
                    question: None,
                    loaded,
                });
            }
            let review = reviewed.review().map_err(trust_fail)?;
            let root = review.content().root();
            let Standing::Untrusted(why) = review.standing() else {
                return Ok(Inspection {
                    question: None,
                    loaded,
                });
            };
            let reason = why.as_deref().map(briefly);
            let why = because(reason.as_deref());
            let copies = copies(root);
            Ok(Inspection {
                question: Some(Question {
                    sources: sources.clone(),
                    content: review.content().clone(),
                    why: reason,
                    keys: Vec::new(),
                    ask: StartupQuestion::new(
                        format!("Project {root} is not trusted{why}.{copies}"),
                        "Trust this project?",
                        choices(setup.trust.deny_behavior),
                    ),
                    deny: setup.trust.deny_behavior,
                }),
                loaded: read_under(&reviewed, ProjectConfigPolicy::IgnoreUntrusted)?,
            })
        }
        Err(error) => {
            let Some(gate) = error.trust_gate() else {
                return Err(app::fail_from(error));
            };
            let root = gate.root().clone();
            let copies = copies(&root);
            let review = reviewed.review().map_err(trust_fail)?;
            let keys = gate.named_keys();
            let reason = gate.why().map(briefly);
            let why = because(reason.as_deref());
            // More than a look at `deny_behavior`: this read has the project's other keys, and
            // a mistake in those is refused here, before anybody is asked to trust it.
            let skipped_sources = reviewed
                .clone()
                .with_project_config(ProjectConfigPolicy::SkipUntrusted);
            let (setup, _) = load_prompt_config_report(&skipped_sources).map_err(app::fail_from)?;
            Ok(Inspection {
                question: Some(Question {
                    sources: sources.clone(),
                    content: review.content().clone(),
                    why: reason,
                    keys: gate.keys().to_vec(),
                    ask: StartupQuestion::new(
                        // The keys come first: the box cuts from the end, and the reason
                        // can run long with what the repository called its files.
                        format!(
                            "This config sets {keys}. Project {root} is not trusted{why}.{copies}"
                        ),
                        "Trust this project and load its config?",
                        choices(setup.trust.deny_behavior),
                    ),
                    deny: setup.trust.deny_behavior,
                }),
                loaded: read_under(&reviewed, ProjectConfigPolicy::IgnoreUntrusted)?,
            })
        }
    }
}

/// What the question says of a project that has files copied that can be secrets.
fn copies(root: &ProjectRoot) -> &'static str {
    match root.as_path().join(INCLUDE_FILE).is_file() {
        true => " Its .worktreeinclude copies files that git ignores to new worktrees.",
        false => "",
    }
}

/// What the review that `config` was read under found in the project.
///
/// Nothing when a plugin is told to look in directories of the project that it does not look
/// in by default: a start opens files there too, and is told of one that is new only by a walk
/// of its own.
pub(crate) fn walk_of(config: &LoadedConfig) -> ProjectWalk {
    let plugins = config.sandbox_setup().plugins;
    let looks_elsewhere = |plugin: &String| {
        let dirs = plugins[plugin].get("project_dirs");
        dirs.is_some_and(|dirs| !are_default_dirs(plugin, dirs))
    };
    if plugins.keys().any(looks_elsewhere) {
        return ProjectWalk::default();
    }
    config.sources().walk()
}

/// Make the search that a start left, now that its session is ready.
///
/// On a thread of its own, because leaving servo waits for the ones of the runtime. A search
/// that is cut short has the next start make it.
pub(crate) fn finish_apart(search: PendingSearch) {
    let thread = thread::Builder::new().name("servo-trust-search".to_owned());
    let _ = thread.spawn(move || search.finish());
}

/// The question's choices. Declining does as the user has set it, so its choice says what.
fn choices(behavior: TrustDenyBehavior) -> Vec<String> {
    let decline = match behavior {
        TrustDenyBehavior::Quit => "Decline and quit",
        TrustDenyBehavior::NoConfig => "Decline and open without its config",
    };
    vec!["Trust".to_owned(), decline.to_owned()]
}

fn read_under(sources: &Sources, policy: ProjectConfigPolicy) -> Result<LoadedConfig, Fail> {
    LoadedConfig::read(&sources.clone().with_project_config(policy)).map_err(app::fail_from)
}

/// Read what an answer decided on, holding the review it was read under whether or not the
/// config needed one: the first session may be opened in another process, which is given it.
fn read_answered(sources: &Sources, policy: ProjectConfigPolicy) -> Result<LoadedConfig, Fail> {
    let sources = sources.clone().with_project_config(policy);
    LoadedConfig::read_reviewed(&mut sources.searched_in_full()).map_err(app::fail_from)
}

fn decline(
    sources: &Sources,
    root: &ProjectRoot,
    behavior: TrustDenyBehavior,
    policy: ProjectConfigPolicy,
) -> Result<Decision, Fail> {
    match behavior {
        TrustDenyBehavior::Quit => Ok(Decision::Quit(format!(
            "servo quit because project {root} is not trusted; run servo trust grant there to \
             trust it"
        ))),
        TrustDenyBehavior::NoConfig => {
            let loaded = read_answered(sources, policy)?;
            let mut listed = ProjectTrustGate::new(root.clone(), Vec::new());
            for gate in loaded.skipped() {
                listed.add(gate);
            }
            let warning = if listed.keys().is_empty() {
                format!("project {root} is not trusted")
            } else {
                format!(
                    "project {root} is not trusted: skipped config keys {}",
                    listed.named_keys()
                )
            };
            Ok(Decision::Continue {
                loaded: Box::new(loaded),
                warning: Some(Warning::new(
                    warning,
                    "run servo trust grant in the project directory to trust it, then restart servo",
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
    let store = TrustStore::for_env(env).map_err(trust_fail)?;
    // Neither is about the project the command is run in, which may be unreadable.
    match &args {
        TrustArgs::Ls { json } => return list(&store, *json, out),
        TrustArgs::Revoke { path: Some(path) } => {
            return revoke_other(&store, &cwd.join(path), out);
        }
        _ => {}
    }
    let content = ProjectContent::resolve(cwd).map_err(trust_fail)?;
    let root = content.root().clone();
    match args {
        TrustArgs::Status { json } => {
            let standing = store.standing(&content).map_err(trust_fail)?;
            if json {
                let line = sorted(serde_json::json!({
                    "root": root.as_path().to_string_lossy(),
                    "trusted": !matches!(standing, Standing::Untrusted(_)),
                }));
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
        TrustArgs::Revoke { .. } => {
            let changed = store.revoke(&root).map_err(trust_fail)?;
            let standing = store.standing(&content).map_err(trust_fail)?;
            let line = revoked(&root, changed, standing);
            writeln!(out, "{}", style::stdout(&line)).map_err(write_error)?;
        }
        TrustArgs::Ls { .. } => unreachable!("listed above"),
    }
    out.flush().map_err(write_error)?;
    Ok(0)
}

/// What a revoke says, given where the project stands after it.
fn revoked(root: &ProjectRoot, changed: bool, standing: Standing) -> String {
    match standing {
        // Saying it is revoked would be wrong: the project is still trusted.
        Standing::Inherited(main) => format!(
            "{root} is still trusted: it inherits that from {main}. Run servo trust revoke there to end it."
        ),
        _ if changed => format!("Revoked trust for {root}."),
        _ => format!("{root} was not trusted."),
    }
}

/// `servo trust ls`: every grant, and whether it still holds.
fn list(store: &TrustStore, json: bool, out: &mut dyn Write) -> Result<u8, Fail> {
    let mut rows = Vec::new();
    for (root, approvals) in store.grants().map_err(trust_fail)? {
        let status = if !root.as_path().is_dir() {
            "missing"
        } else {
            // One that cannot be read, or whose root has moved, is not what was
            // trusted, and does not stop the list.
            match ProjectContent::resolve(root.as_path()) {
                Ok(content) if content.root() == &root => {
                    match store.standing(&content).map_err(trust_fail)? {
                        Standing::Untrusted(_) => "changed",
                        _ => "trusted",
                    }
                }
                _ => "changed",
            }
        };
        rows.push((root, status, approvals));
    }
    let text = if json {
        let rows: Vec<_> = rows
            .iter()
            .map(|(root, status, approvals)| {
                serde_json::json!({
                    "root": root.as_path().to_string_lossy(),
                    "status": status,
                    "approvals": approvals,
                })
            })
            .collect();
        format!("{}\n", sorted(serde_json::Value::Array(rows)))
    } else if rows.is_empty() {
        "No project is trusted.\n".to_owned()
    } else {
        let headers = vec![
            column("STATUS", Gives::Nothing),
            column("ROOT", Gives::Wraps),
        ];
        let rows = rows
            .into_iter()
            .map(|(root, status, _)| vec![status.to_owned(), root.to_string()])
            .collect();
        crate::table::render(headers, rows)
    };
    write!(out, "{text}").map_err(write_error)?;
    out.flush().map_err(write_error)?;
    Ok(0)
}

/// `servo trust revoke <path>`: the project `path` is in, or the stored root that
/// is gone.
fn revoke_other(store: &TrustStore, path: &Path, out: &mut dyn Write) -> Result<u8, Fail> {
    let content = match path.exists() {
        true => Some(ProjectContent::resolve(path).map_err(trust_fail)?),
        false => None,
    };
    let wanted = content
        .as_ref()
        .map_or(path, |content| content.root().as_path());
    let grants = store.grants().map_err(trust_fail)?;
    let Some((root, _)) = grants
        .into_iter()
        .find(|(root, _)| root.as_path() == wanted)
    else {
        let inherited = match &content {
            Some(content) => match store.standing(content).map_err(trust_fail)? {
                Standing::Inherited(main) => {
                    format!(" of its own: it inherits trust from {main}")
                }
                _ => String::new(),
            },
            None => String::new(),
        };
        return Err(Fail::new(
            format!("{} has no grant{inherited}", wanted.display()),
            "servo trust ls shows what is trusted",
        ));
    };
    let changed = store.revoke(&root).map_err(trust_fail)?;
    let standing = match &content {
        Some(content) => store.standing(content).map_err(trust_fail)?,
        None => Standing::Untrusted(None),
    };
    let line = revoked(&root, changed, standing);
    writeln!(out, "{}", style::stdout(&line)).map_err(write_error)?;
    out.flush().map_err(write_error)?;
    Ok(0)
}

/// The longest reason the question carries.
const WHY_CHARS: usize = 200;

/// `why` as the question carries it: on one line, and cut in the middle when it is long.
fn briefly(why: &str) -> String {
    let why = why.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = why.chars().count();
    if count <= WHY_CHARS {
        return why;
    }
    let head: String = why.chars().take(WHY_CHARS / 2).collect();
    let tail: String = why.chars().skip(count - WHY_CHARS / 2 + 1).collect();
    format!("{head}\u{2026}{tail}")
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
