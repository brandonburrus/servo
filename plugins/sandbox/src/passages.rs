//! The sockets outside the sandbox that a command can connect to: the owner's SSH agent, and
//! what the session brings.
//!
//! An agent signs with a key and never gives it away. So a command can fetch, push, and sign as
//! the owner, and cannot copy the key.

use std::path::{Path, PathBuf};
use std::time::Instant;

use servo_agent_plugin_sdk::{Denial, ExecutorContext, NetworkMode, Passage, ReadScope, SSH_DIR};

use crate::layout::normalized;

/// The variable with which programs find an agent.
const SSH_AGENT: &str = "SSH_AUTH_SOCK";

/// Where the agent of 1Password listens, on macOS and on Linux. Its program for signing goes
/// there whatever the config of `ssh` says.
const ONE_PASSWORD: [&str; 2] = [
    "Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock",
    ".1password/agent.sock",
];

/// The sockets that a session's commands can connect to while they have a network.
#[derive(Clone, Debug, Default)]
pub(crate) struct Passages(Vec<Passage>);

impl Passages {
    /// Those of a session, without the ones that the owner closed or that a command could put
    /// something else in place of.
    pub(crate) fn new(context: &ExecutorContext, writable: &[PathBuf], closed: &[PathBuf]) -> Self {
        if context.policy.mode != NetworkMode::Open || context.reads != ReadScope::Open {
            return Self::default();
        }
        // A session that changes nothing has nothing to push or to sign.
        let agents = match context.read_only {
            true => Vec::new(),
            false => agents(context),
        };
        let agents = agents.into_iter().filter(|agent| {
            let is_below = |folder: &PathBuf| agent.socket.starts_with(folder);
            !writable.iter().chain(closed).any(is_below)
        });
        Self(
            agents
                .chain(context.passages.iter().map(at_its_place))
                .collect(),
        )
    }

    pub(crate) fn sockets(&self) -> impl Iterator<Item = &Path> {
        self.0.iter().map(|passage| passage.socket.as_path())
    }

    /// What those at the other ends refused since then.
    pub(crate) fn refused_since(&self, since: Instant) -> Vec<Denial> {
        let ends = self.0.iter();
        ends.flat_map(|passage| passage.refused_since(since))
            .collect()
    }

    /// Tell a command how to find them.
    pub(crate) fn name_in(&self, env: &mut Vec<(String, String)>) {
        for passage in &self.0 {
            passage.name_in(env);
        }
    }
}

fn at_its_place(passage: &Passage) -> Passage {
    let mut passage = passage.clone();
    passage.socket = normalized(&passage.socket);
    passage
}

/// The agents that the owner's own `ssh` and git use.
fn agents(context: &ExecutorContext) -> Vec<Passage> {
    let mut agents = Vec::new();
    let named = context.ssh_agent.as_deref().filter(|it| it.is_absolute());
    if let Some(agent) = named {
        let value = agent.display().to_string();
        agents.push(
            Passage::new(normalized(agent))
                .with_env(vec![(SSH_AGENT.to_owned(), value)])
                .with_unless(vec![SSH_AGENT.to_owned()]),
        );
    }
    if let Some(home) = &context.home {
        // No command can write it.
        let config = std::fs::read_to_string(home.join(SSH_DIR).join("config"));
        let of_config = agents_in(&config.unwrap_or_default(), home);
        let known = ONE_PASSWORD.map(|socket| home.join(socket));
        for socket in of_config.into_iter().chain(known) {
            let socket = normalized(&socket);
            if !agents.iter().any(|agent| agent.socket == socket) {
                agents.push(Passage::new(socket));
            }
        }
    }
    agents
}

/// The sockets that `IdentityAgent` names in `config`, for whatever host.
fn agents_in(config: &str, home: &Path) -> Vec<PathBuf> {
    config
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (key, value) = line.split_once(|c: char| c.is_whitespace() || c == '=')?;
            if !key.eq_ignore_ascii_case("IdentityAgent") {
                return None;
            }
            let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
            let value = match value.strip_prefix('"') {
                Some(quoted) => quoted.split('"').next()?,
                None => value.split_whitespace().next()?,
            };
            let below = ["~/", "%d/", "${HOME}/"]
                .iter()
                .find_map(|start| value.strip_prefix(start));
            let socket = match below {
                Some(below) => home.join(below),
                None => PathBuf::from(value),
            };
            // `none`, or the name of a variable.
            socket.is_absolute().then_some(socket)
        })
        .collect()
}

#[cfg(test)]
mod tests;
