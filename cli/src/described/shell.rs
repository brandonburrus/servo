//! The shell of an agent, held to what its program opened.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use servo_agent_core::{DEFAULT_SANDBOX_MODE, LINUX_SANDBOX_MODE, MACOS_SANDBOX_MODE};
use servo_agent_sdk::protocol::rpc::{DescribedAgent, DescribedShell};
use servo_agent_sdk::{ExecutorContext, HostPort, ReadScope, SERVO_HOME_DIR};

use super::refused;
use crate::args::Fail;
use crate::widgets::SYSTEM;

/// Where programs look up which servers to trust. The keys of this computer's own servers are
/// beside them on some systems, so none of these is a whole folder of the system's settings.
const CERTIFICATES: [&str; 8] = [
    "/etc/ssl/certs",
    "/etc/ssl/cert.pem",
    "/etc/ssl/openssl.cnf",
    "/etc/pki/tls/certs",
    "/etc/pki/ca-trust/extracted",
    "/private/etc/ssl/certs",
    "/private/etc/ssl/cert.pem",
    "/private/etc/ssl/openssl.cnf",
];

/// The sandbox of this system, if Servo has one for it.
fn sandbox() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some(MACOS_SANDBOX_MODE)
    } else if cfg!(target_os = "linux") {
        Some(LINUX_SANDBOX_MODE)
    } else {
        None
    }
}

/// Whether `shell` can be opened.
pub(super) fn check(shell: &DescribedShell) -> Result<(), Fail> {
    if let Some(folder) = &shell.workspace
        && !(folder.is_absolute() && folder.is_dir())
    {
        let problem = format!("there is no folder {} to work in", folder.display());
        return Err(refused(problem));
    }
    if shell.unsandboxed {
        if shell.read_only || !shell.allow_hosts.is_empty() {
            return Err(refused(
                "a shell without a sandbox can write every file and reach every host, so it \
                 cannot be read-only or have a list of hosts",
            ));
        }
        return Ok(());
    }
    check_hosts(&shell.allow_hosts)?;
    match sandbox() {
        Some(_) => Ok(()),
        None => Err(Fail::new(
            "this system has no sandbox for the shell of the agent",
            "give the agent no shell, or open one without a sandbox if something else holds \
             this program",
        )),
    }
}

/// Whether each of `hosts` is one that a rule can be about.
pub(super) fn check_hosts(hosts: &[String]) -> Result<(), Fail> {
    match hosts.iter().find(|host| HostPort::parse(host).is_none()) {
        None => Ok(()),
        Some(host) => Err(Fail::new(
            format!("{host} is not a host"),
            "write example.com, example.com:443, or *.example.com",
        )),
    }
}

/// What the config says of `shell`, after everything that the program sets. Without one nothing
/// is started that a sandbox could hold.
pub(super) fn settings(shell: Option<&DescribedShell>) -> [(&'static str, Value); 2] {
    let hosts = shell.map(|shell| shell.allow_hosts.as_slice());
    let hosts = hosts.unwrap_or_default();
    let held = shell.filter(|shell| !shell.unsandboxed);
    let mode = held.and_then(|_| sandbox()).unwrap_or(DEFAULT_SANDBOX_MODE);
    let network = match (
        shell.is_some_and(|shell| shell.unsandboxed),
        hosts.is_empty(),
    ) {
        (true, _) => "open",
        (false, true) => "off",
        (false, false) => "allowlist",
    };
    [
        ("mode", json!(mode)),
        ("network", json!({"mode": network, "allow": hosts})),
    ]
}

/// `context` for the commands of `agent`, which see its workspace and nothing else of anybody's.
pub(crate) fn held(mut context: ExecutorContext, agent: &DescribedAgent) -> ExecutorContext {
    let Some(shell) = agent.shell.as_ref().filter(|shell| !shell.unsandboxed) else {
        return context;
    };
    // What a person keeps stays closed too when the workspace is a folder above it.
    if let Some(home) = &shell.home {
        context.read_deny.push(home.join(SERVO_HOME_DIR));
    }
    let system = SYSTEM.iter().chain(&CERTIFICATES).map(PathBuf::from);
    // The commands of the session are links to the program that it runs in.
    let own = servo_agent_sdk::paths::this_program().ok();
    let reads = system.chain(own).chain(agent.skills.iter().cloned());
    let read_only = context.read_only || shell.read_only;
    context
        .with_read_only(read_only)
        .with_reads(ReadScope::Workspace(reads.collect()))
}

/// Whether a session in `folder` is where `agent` works. One that is gone on with was perhaps
/// begun by an agent that had another folder open.
pub(crate) fn fits(agent: &DescribedAgent, home: &Path, folder: &Path) -> bool {
    let Some(shell) = agent.shell.as_ref().filter(|shell| !shell.unsandboxed) else {
        return true;
    };
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    match &shell.workspace {
        Some(workspace) => real(workspace) == real(folder),
        None => servo_agent_core::is_in_chats(home, folder),
    }
}
