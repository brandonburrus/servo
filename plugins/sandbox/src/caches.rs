//! Where package managers keep what they fetch for sandboxed commands.
//!
//! A program that runs outside the sandbox, such as an MCP server started with `npx` or `uvx`,
//! runs what it finds in its cache. So the sandbox does not open the owner's caches. It points
//! each tool at a folder of its own, which every session shares and nothing outside uses.
//!
//! Cargo is the exception. Its home also decides where a build finds its sources, and a
//! project built with two of them is built anew at each change. So a command reads the crates
//! that are there, and fetching another one is asked about.

use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{ExecutorContext, NetworkMode, PACKAGE_CACHE_DIR, ReadScope};

use crate::layout::normalized;

/// Where Cargo keeps what it fetched from a registry, in its home.
const CARGO_REGISTRY: &str = "registry";

/// Where it keeps what it cloned.
const CARGO_CLONES: &str = "git";

/// The file that whoever writes there holds.
const CARGO_LOCK: &str = ".package-cache";

/// What it writes at each build, to take turns and to know what is old. It goes on without.
const CARGO_NOTES: [&str; 6] = [
    CARGO_LOCK,
    ".package-cache-mutate",
    ".global-cache",
    ".global-cache-journal",
    ".global-cache-wal",
    ".global-cache-shm",
];

/// The variable that names the cache of each tool, and the folder it gets.
const TOOLS: [(&str, &str); 7] = [
    ("npm_config_cache", "npm"),
    ("PIP_CACHE_DIR", "pip"),
    ("UV_CACHE_DIR", "uv"),
    ("GOMODCACHE", "go/pkg/mod"),
    ("GOCACHE", "go-build"),
    ("BUN_INSTALL_CACHE_DIR", "bun"),
    ("DENO_DIR", "deno"),
];

/// The caches of one session's commands.
#[derive(Clone, Debug, Default)]
pub(crate) struct Caches {
    /// The folder that holds one for each tool, which they can write.
    pub(crate) own: Option<PathBuf>,
    /// The home of the owner's Cargo.
    pub(crate) cargo: Option<PathBuf>,
}

impl Caches {
    /// Those of a session. The folder is only of use while its network is open.
    pub(crate) fn new(context: &ExecutorContext, servo_home: Option<&Path>) -> Self {
        let fills = context.policy.mode == NetworkMode::Open
            && (!context.read_only || context.read_only_except.is_some())
            && context.reads == ReadScope::Open;
        let home = context.home.as_deref();
        Self {
            own: servo_home
                .filter(|_| fills)
                .map(|home| normalized(home).join(PACKAGE_CACHE_DIR)),
            cargo: home.map(|home| normalized(&home.join(".cargo"))),
        }
    }

    /// Make the folder. Without it the tools ask for their usual caches, which stay closed.
    pub(crate) fn make(&mut self) {
        let made = self.own.as_ref().is_some_and(|own| {
            let mut folder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
            folder.recursive(true).create(own).is_ok() && normalized(own) == *own
        });
        if !made {
            self.own = None;
        }
    }

    /// The files of Cargo whose refusal nobody has to hear of, since the build goes on.
    pub(crate) fn unsaid(&self) -> impl Iterator<Item = PathBuf> {
        let cargo = self.cargo.iter();
        cargo.flat_map(|cargo| CARGO_NOTES.map(|name| cargo.join(name)))
    }

    /// The folders that Cargo marks at each build as not worth a backup. It goes on without.
    pub(crate) fn marked(&self) -> impl Iterator<Item = PathBuf> {
        let cargo = self.cargo.iter();
        cargo.flat_map(|cargo| [CARGO_REGISTRY, CARGO_CLONES].map(|name| cargo.join(name)))
    }

    /// What a command that was refused a write to `path` needs, when it fetches a crate: all of
    /// it at once, so that it is asked about once. Never the rest of Cargo's home, which holds
    /// programs. `Some(None)` is for one that comes from a git repository, whose configuration
    /// no grant opens.
    pub(crate) fn for_a_crate(&self, path: &Path) -> Option<Option<[PathBuf; 2]>> {
        let cargo = self.cargo.as_ref()?;
        if path.starts_with(cargo.join(CARGO_CLONES)) {
            return Some(None);
        }
        let fetches = path.starts_with(cargo.join(CARGO_REGISTRY));
        fetches.then(|| Some([CARGO_REGISTRY, CARGO_LOCK].map(|name| cargo.join(name))))
    }

    /// Point the tools at their folders.
    pub(crate) fn name_in(&self, env: &mut Vec<(String, String)>) {
        let Some(own) = &self.own else {
            return;
        };
        for (name, folder) in TOOLS {
            env.retain(|(key, _)| !key.eq_ignore_ascii_case(name));
            env.push((name.to_owned(), own.join(folder).display().to_string()));
        }
    }
}

#[cfg(test)]
mod tests;
