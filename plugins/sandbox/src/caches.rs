//! Where package managers keep what they fetch for sandboxed commands.
//!
//! A program that runs outside the sandbox, such as an MCP server started with `npx` or `uvx`,
//! runs what it finds in its cache. So the sandbox does not open the owner's caches. It points
//! each tool at a folder of its own, which every session shares and nothing outside uses.
//!
//! Cargo is the exception. Its home also decides where a build finds its sources, and a
//! project built with two of them is built anew at each change.

use std::path::{Path, PathBuf};

use servo_agent_sdk::{ExecutorContext, NetworkMode, PACKAGE_CACHE_DIR, ReadScope};

use crate::layout::normalized;

/// The folders of Cargo that a build with new dependencies fills.
const CARGO_FOLDERS: [&str; 2] = ["registry", "git"];

/// The files that Cargo writes beside them, to take turns and to know what is old.
const CARGO_FILES: [&str; 6] = [
    ".package-cache",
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

/// The caches that one session's commands can write.
#[derive(Clone, Debug, Default)]
pub(crate) struct Caches {
    /// The folder that holds one for each tool.
    pub(crate) own: Option<PathBuf>,
    /// Folders and files of the owner's Cargo.
    pub(crate) cargo: Vec<PathBuf>,
}

impl Caches {
    /// Those of a session, which are only of use while its network is open.
    pub(crate) fn new(context: &ExecutorContext, servo_home: Option<&Path>) -> Self {
        if context.policy.mode != NetworkMode::Open
            || context.read_only
            || context.reads != ReadScope::Open
        {
            return Self::default();
        }
        let cargo = context.home.as_deref().map(|home| {
            let cargo = normalized(home).join(".cargo");
            if !cargo.is_dir() {
                return Vec::new();
            }
            let names = CARGO_FOLDERS.iter().chain(&CARGO_FILES);
            // A command could leave a link there, and the next session would open what it
            // leads to.
            let own = names
                .map(|name| cargo.join(name))
                .filter(|path| normalized(path) == *path && !path.is_symlink());
            own.collect()
        });
        Self {
            own: servo_home.map(|home| normalized(home).join(PACKAGE_CACHE_DIR)),
            cargo: cargo.unwrap_or_default(),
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

    /// The folders among them, for whoever wants to know what can be written.
    pub(crate) fn folders(&self) -> impl Iterator<Item = &PathBuf> {
        let folder = |path: &&PathBuf| CARGO_FOLDERS.iter().any(|name| path.ends_with(name));
        let cargo = self.cargo.iter().filter(folder);
        self.own.iter().chain(cargo)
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
