//! `servo sandbox status`: what would confine a session, without starting one.

use servo_agent_plugin_sdk::json::sorted;
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Value, json};
use servo_agent_core::{
    ConfigOverride, LoadedConfig, PluginSet, SandboxConfig, SandboxSetup, Sources,
};
use servo_agent_plugin_sdk::{Confinement, PriceTable, SESSION_TMP_DIR, SandboxPosture};

use crate::args::Fail;
use crate::out::Out;
use crate::plugins;
use crate::verbs::Verb;

const SCHEMA_VERSION: u32 = 1;

pub(crate) fn status(
    json_output: bool,
    verb: &Verb,
    overrides: &[ConfigOverride],
) -> Result<u8, Fail> {
    let sources = crate::app::sources_for(verb.needs, overrides)?;
    let report = report_for(verb, &sources)?;
    let mut out = Out::stdout();
    if json_output {
        let value = sorted(report.json());
        out.line(serde_json::to_string_pretty(&value).map_err(|error| {
            Fail::new(
                format!("the sandbox report could not be serialized: {error}"),
                "this is a bug in servo",
            )
        })?)?;
    } else {
        out.text(crate::style::paths(&report.human()))?;
    }
    Ok(0)
}

fn report_for(verb: &Verb, sources: &Sources) -> Result<Report, Fail> {
    // The source stays in the line: a problem in a file, `$SERVO_*`, or `-c`
    // has to say which, or the reader cannot find what to fix.
    let loaded = LoadedConfig::read(sources).map_err(crate::app::fail_from)?;
    let setup = loaded.sandbox_setup();
    // No prices: a posture report costs nothing, and this read resolves no model.
    let set = plugins::register(
        &setup.plugins,
        &PriceTable::default(),
        loaded.sources(),
        verb.needs.plugin_set()?,
    )
    .map_err(|error| Fail::new(error.problem().to_owned(), error.hint().to_owned()))?;
    let mode = setup.sandbox.mode.clone();
    let paths = SandboxPaths::of(sources)?;
    Ok(describe(&mode, &setup, &set, &paths))
}

/// The paths a sandbox is built around when no session is open.
#[derive(Clone, Debug)]
pub(crate) struct SandboxPaths {
    pub(crate) servo_home: Option<PathBuf>,
    pub(crate) user_home: Option<PathBuf>,
    pub(crate) user_config: Option<PathBuf>,
    pub(crate) cwd: PathBuf,
}

impl SandboxPaths {
    pub(crate) fn of(sources: &Sources) -> Result<Self, Fail> {
        let servo_home = sources
            .servo_home()
            .map(|home| crate::sessions::absolute_home(&home))
            .transpose()
            .map_err(|error| {
                Fail::new(
                    format!("the servo home directory could not be resolved: {error}"),
                    "set SERVO_HOME to a directory servo may write to",
                )
            })?;
        let user_config = sources
            .user_config
            .as_ref()
            .map(|path| crate::sessions::absolute_home(path))
            .transpose()
            .map_err(|error| {
                Fail::new(
                    format!("the user config path could not be resolved: {error}"),
                    "set SERVO_CONFIG to a path servo may read",
                )
            })?;
        Ok(Self {
            servo_home,
            user_home: crate::app::user_home(&sources.env),
            user_config,
            cwd: sources.cwd.clone(),
        })
    }
}

struct Report {
    configured_mode: String,
    unavailable_reason: Option<String>,
    posture: Option<SandboxPosture>,
    available_executors: Vec<String>,
    network: servo_agent_plugin_sdk::NetworkPolicy,
}

fn describe(
    mode: &str,
    setup: &SandboxSetup,
    set: &servo_agent_core::PluginSet,
    paths: &SandboxPaths,
) -> Report {
    let available_executors: Vec<String> = set
        .contributions()
        .executors()
        .iter()
        .filter(|registered| registered.item().availability().is_ok())
        .map(|registered| registered.item().id().to_owned())
        .collect();
    let Some(registered) = set.executor(mode) else {
        return Report {
            configured_mode: mode.to_owned(),
            unavailable_reason: Some(format!("this build has no executor for {mode}")),
            posture: None,
            available_executors,
            network: setup.sandbox.network.clone(),
        };
    };
    if let Err(reason) = registered.item().availability() {
        return Report {
            configured_mode: mode.to_owned(),
            unavailable_reason: Some(reason.to_string()),
            posture: None,
            available_executors,
            network: setup.sandbox.network.clone(),
        };
    }
    let context = context(&setup.sandbox, paths);
    let (posture, reason) = match registered.item().posture(&context) {
        Ok(posture) => (Some(posture), None),
        Err(error) => (
            None,
            Some(format!("the executor could not be created: {error}")),
        ),
    };
    let network = posture.as_ref().map_or_else(
        || setup.sandbox.network.clone(),
        |posture| posture.network.clone(),
    );
    Report {
        configured_mode: mode.to_owned(),
        unavailable_reason: reason,
        posture,
        available_executors,
        network,
    }
}

/// Whether the sandbox `setup` configures would confine a command in
/// `sources`' folder, and what it would let one write, with no session open.
pub(crate) fn containment(
    sources: &Sources,
    setup: &SandboxSetup,
    set: &servo_agent_core::PluginSet,
) -> Result<(bool, Vec<PathBuf>), Fail> {
    let paths = SandboxPaths::of(sources)?;
    Ok(describe(&setup.sandbox.mode, setup, set, &paths)
        .posture
        .map_or((false, Vec::new()), |posture| {
            (posture.sandboxed, posture.writable_paths)
        }))
}

/// What the programs of a project run in where no session is open: what the model's commands
/// would, in a folder for temporary files that goes with this.
pub(crate) struct Bare {
    pub(crate) confinement: Confinement,
    _scratch: tempfile::TempDir,
}

impl Bare {
    /// For a project whose folder is `paths.cwd`. `env` is what Servo was started with, and
    /// none of `sensitive` is handed on.
    pub(crate) fn new(
        plugins: &PluginSet,
        sandbox: &SandboxConfig,
        paths: &SandboxPaths,
        env: &BTreeMap<String, String>,
        sensitive: &[String],
    ) -> Result<Self, Fail> {
        let failed = |error: std::io::Error| {
            Fail::new(
                format!("no temporary directory could be made: {error}"),
                "check that the system's temporary directory is writable",
            )
        };
        let scratch = tempfile::Builder::new()
            .prefix("servo-project-")
            .tempdir()
            .map_err(failed)?;
        // Laid out as a session's directory, the only place a sandbox lets commands write
        // temporary files.
        let dir = scratch.path().canonicalize().map_err(failed)?;
        let tmp = dir.join(SESSION_TMP_DIR);
        std::fs::create_dir(&tmp).map_err(failed)?;
        let context = context(sandbox, paths)
            .with_session_dir(Some(dir))
            .with_reads_denials(false);
        let executor = crate::app::create_executor(plugins, &sandbox.mode, &context)?;
        let env = env
            .iter()
            .filter(|(_, value)| !sensitive.contains(value))
            .map(|(name, value)| (name.clone(), value.clone()));
        let own = [("TMPDIR".to_owned(), tmp.display().to_string())];
        let env = servo_agent_core::command_env(env, &sandbox.env_allow, &[], &own);
        Ok(Self {
            confinement: Confinement::new(executor, env),
            _scratch: scratch,
        })
    }

    /// One that holds nothing back.
    #[cfg(test)]
    pub(crate) fn unconfined() -> Self {
        let info = servo_agent_plugin_sdk::ExecutorInfo::new(false, "none");
        let executor = servo_agent_plugin_sdk::ProcessExecutor::new("none", info);
        let env = crate::app::process_env()
            .into_iter()
            .filter(|(name, _)| name == "PATH");
        Self {
            confinement: Confinement::new(std::sync::Arc::new(executor), env.collect()),
            _scratch: tempfile::tempdir().expect("a folder"),
        }
    }
}

/// The context of an executor for commands in `paths.cwd` that belong to no session.
pub(crate) fn context(
    sandbox: &SandboxConfig,
    paths: &SandboxPaths,
) -> servo_agent_plugin_sdk::ExecutorContext {
    let audit_path = paths
        .servo_home
        .as_ref()
        .map(|home| servo_agent_plugin_sdk::network_denials_path(home));
    servo_agent_plugin_sdk::ExecutorContext::new(
        paths.cwd.clone(),
        paths.user_home.clone(),
        paths.servo_home.clone(),
        paths.user_config.clone(),
        std::env::temp_dir(),
    )
    .with_read_deny(servo_agent_plugin_sdk::resolve_read_deny(
        paths.user_home.as_deref(),
        &sandbox.read_deny,
    ))
    .with_policy(sandbox.network.clone())
    .with_audit_path(audit_path)
}

impl Report {
    fn json(&self) -> Value {
        let posture = self.posture.as_ref();
        json!({
            "schema_version": SCHEMA_VERSION,
            "configured_mode": self.configured_mode,
            "executor": posture.map(|posture| posture.executor.clone()),
            "available": posture.is_some(),
            "unavailable_reason": self.unavailable_reason,
            "sandboxed": posture.map(|posture| posture.sandboxed),
            "summary": posture.map(|posture| posture.summary.clone()),
            "writable_paths": posture.map(|posture| posture.writable_paths.clone()),
            "protected_paths": posture.map(|posture| posture.protected_paths.clone()),
            "network": {
                "mode": self.network.mode.as_str(),
                "allow": self.network.allow.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "deny": self.network.deny.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "listen": self.network.listen.clone(),
                "connect": self.network.connect.clone(),
                "effective_allow": self.network.effective_allow().iter().map(ToString::to_string).collect::<Vec<_>>(),
            },
            "egress_broker": posture.and_then(|posture| posture.egress_broker.clone()),
            "hosted_boundary_outside_containment": posture
                .map(|posture| posture.hosted_boundary_outside_containment),
            "escalation_grants": posture.map(|posture| posture.escalation_grants),
            "available_executors": self.available_executors,
        })
    }

    fn human(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("executor: {}\n", self.configured_mode));
        if let Some(reason) = &self.unavailable_reason {
            out.push_str(&format!("available: no ({reason})\n"));
        } else {
            out.push_str("available: yes\n");
        }
        out.push_str(&format!("network: {}\n", self.network.mode.as_str()));
        let effective = self.network.effective_allow();
        if !effective.is_empty() {
            out.push_str(&format!(
                "  allow: {}\n",
                effective
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.network.deny.is_empty() {
            out.push_str(&format!(
                "  deny:  {}\n",
                self.network
                    .deny
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.network.listen.is_empty() {
            out.push_str(&format!(
                "  jobs may listen on: {}\n",
                self.network
                    .listen
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.network.connect.is_empty() {
            out.push_str(&format!(
                "  commands may connect to: {}\n",
                self.network
                    .connect
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if let Some(posture) = &self.posture {
            out.push_str(&format!(
                "containment: {}\n",
                if posture.sandboxed {
                    "sandboxed"
                } else {
                    "none"
                }
            ));
            out.push_str(&format!("summary: {}\n", posture.summary));
            if !posture.writable_paths.is_empty() {
                out.push_str(&format!(
                    "writable paths: {}\n",
                    posture
                        .writable_paths
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if !posture.protected_paths.is_empty() {
                out.push_str(&format!(
                    "protected paths: {}\n",
                    posture
                        .protected_paths
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if let Some(broker) = &posture.egress_broker {
                out.push_str(&format!("egress broker: {broker}\n"));
            }
            out.push_str(&format!(
                "hosted commands outside containment: {}\n",
                if posture.hosted_boundary_outside_containment {
                    "yes"
                } else {
                    "no"
                }
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests;
