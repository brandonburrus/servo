//! The narrowest grant that gets past a set of refusals without lifting a
//! protection.

use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{
    CURSOR_MCP_FILE, Capabilities, Denial, EDITOR_SETTINGS_FILE, HostPort, NetworkGrant,
    NetworkPolicy, PROJECT_FILES,
};

/// The files of a project that no command writes and that are in a folder of their own.
const NESTED: [&str; 2] = [EDITOR_SETTINGS_FILE, CURSOR_MCP_FILE];

use crate::caches::Caches;
use crate::layout::{Layout, is_shared_temp};

/// The operation of a refusal the egress broker made, whose target is
/// `host:port`. The kernel has no such operation.
pub(crate) const PROXY_REFUSAL: &str = "network-proxy";

/// The operation of a destination the broker will refuse whatever is granted: a
/// deny rule covers it, or what it resolves to.
pub(crate) const PROXY_DENIED: &str = "proxy-denied";

/// The DNS socket, which the open profile allows: it is all the kernel names
/// when a command looks a host up with the network off.
pub(crate) const DNS_SOCKET: &str = "/private/var/run/mDNSResponder";

/// What the profile enforces, as far as choosing a grant needs it.
pub(crate) struct Rules<'a> {
    pub writable: &'a [PathBuf],
    pub protected: &'a [PathBuf],
    pub write_denied: &'a [PathBuf],
    pub write_denied_entries: &'a [PathBuf],
    pub read_deny: &'a [PathBuf],
    pub home: Option<&'a Path>,
    pub caches: &'a Caches,
    pub policy: &'a NetworkPolicy,
}

impl<'a> Rules<'a> {
    pub(crate) fn new(
        layout: &'a Layout,
        home: Option<&'a Path>,
        policy: &'a NetworkPolicy,
    ) -> Self {
        Self {
            writable: &layout.writable,
            protected: &layout.protected,
            write_denied: &layout.write_denied,
            write_denied_entries: &layout.write_denied_entries,
            read_deny: &layout.read_deny,
            home,
            caches: &layout.caches,
            policy,
        }
    }
}

/// The grant that answers every one of `denials`, or `None` when any of them
/// cannot be answered without lifting a protection or a deny rule.
///
/// The profile emits granted paths before its protections, so this decides only
/// what is worth offering: the kernel still enforces them.
pub(crate) fn narrow_grant(rules: &Rules<'_>, denials: &[Denial]) -> Option<Capabilities> {
    let mut grant = Capabilities::default();
    let mut hosts = Vec::new();
    for denial in denials {
        let operation = denial.operation.as_str();
        if denial.target == "/dev/tty" {
            // The terminal is never a narrow grant: a command must not be
            // handed the approval surface or clipboard back on a rerun.
            continue;
        }
        if operation == PROXY_DENIED {
            return None;
        }
        if operation == PROXY_REFUSAL {
            hosts.push(host(rules.policy, &denial.target)?);
        } else if operation.starts_with("file-write") {
            let target = Path::new(&denial.target);
            if touches_unreadable(rules, operation, target) {
                return None;
            }
            let paths = match rules.caches.for_a_crate(target) {
                Some(of_crate) => {
                    let paths = of_crate?.map(|path| path.to_str().map(str::to_owned));
                    paths.into_iter().collect::<Option<Vec<_>>>()?
                }
                None => vec![writable_folder(rules, target)?],
            };
            for path in paths {
                if !grant.write.contains(&path) {
                    grant.write.push(path);
                }
            }
        } else if operation.starts_with("network-") {
            // An open network is never auto-granted: the kernel cannot narrow
            // it to the configured hosts, so a refusal stays a refusal.
            return None;
        } else {
            // A read, or a clone that would copy what may not be read.
            return None;
        }
    }
    if !hosts.is_empty() {
        hosts.dedup();
        grant.network = Some(NetworkGrant::Hosts(hosts));
    }
    (!grant.is_empty()).then_some(grant)
}

/// Whether a write reaches what may not be read. Nothing there can be moved or
/// removed whatever is granted, nor can a folder above it, so a tool given the
/// folder would fail halfway and leave its lock or temporary file behind.
fn touches_unreadable(rules: &Rules<'_>, operation: &str, path: &Path) -> bool {
    rules.read_deny.iter().any(|denied| {
        path.starts_with(denied) || (operation == "file-write-unlink" && denied.starts_with(path))
    })
}

fn writable_folder(rules: &Rules<'_>, path: &Path) -> Option<String> {
    // Shared temporary directories are never a writable root, and the fallback
    // dispatcher socket directory lives in one: no grant is offered there.
    if is_shared_temp(path) {
        return None;
    }
    let roots = || {
        rules
            .writable
            .iter()
            .chain(rules.protected)
            .chain(rules.write_denied)
    };
    // Write access to a folder is also the right to rename it, and what it holds
    // goes along to a name no rule matches.
    let holds = |folder: &Path| {
        roots().any(|root| root.starts_with(folder))
            || rules.home.is_some_and(|home| home.starts_with(folder))
    };
    // A write refused inside a writable root was refused by a protection.
    // Git decides what to run from its own directories, wherever a repository
    // keeps them, and rules here name only the ones it knows of.
    let git_internal = path.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(|name| name == ".git" || name.ends_with(".git"))
    });
    let project_file = path
        .components()
        .any(|part| PROJECT_FILES.iter().any(|name| part.as_os_str() == *name))
        || NESTED.iter().any(|file| path.ends_with(file));
    let guarded = git_internal
        || project_file
        || !path.is_absolute()
        || roots().any(|root| path.starts_with(root))
        || rules.write_denied_entries.iter().any(|entry| entry == path)
        || holds(path);
    if guarded {
        return None;
    }
    // The folder, so that the lock and temporary files written beside a path are
    // covered too, unless it holds something. A folder holding `.git` or the
    // project file is never granted whole: the rerun may only write the exact
    // path that was refused.
    let folder = path.parent().filter(|folder| !holds(folder));
    let folder = folder.filter(|folder| !holds_git_or_project(folder));
    folder.unwrap_or(path).to_str().map(str::to_owned)
}

fn holds_git_or_project(folder: &Path) -> bool {
    let mut nested = NESTED.iter().filter_map(|file| Path::new(file).parent());
    nested.any(|dir| folder.ends_with(dir))
        || [".git"]
            .iter()
            .chain(&PROJECT_FILES)
            .any(|name| std::fs::symlink_metadata(folder.join(name)).is_ok())
}

fn host(policy: &NetworkPolicy, target: &str) -> Option<String> {
    let rule = HostPort::parse(target)?;
    let port = rule.port?;
    // A tunnel request names what it likes, a pattern included.
    let refused_anyway = rule.host.starts_with("*.")
        || policy.has_hostname_deny()
        || policy
            .deny
            .iter()
            .any(|deny| deny.matches(&rule.host, port));
    (!refused_anyway).then(|| rule.to_string())
}

#[cfg(test)]
mod tests;
