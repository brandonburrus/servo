//! What of Servo an agent can have besides its own tools.

use std::collections::BTreeMap;
use std::fmt;

use super::options::Limits;
use crate::protocol::connection::{GivenServer, ServerReached};
use crate::protocol::rpc::{
    DescribedAgent, DescribedMemory, DescribedSearch, DescribedSubagent, DescribedWeb, SecretKey,
};

/// The command that keeps programs running.
const JOB: &str = "job";

/// A part of Servo that an agent has once it is given to [`Agent::with`](super::Agent::with):
/// [`Memory`], [`Subagents`], [`Jobs`], [`Web`], [`Mcp`], and [`ContextFiles`].
pub trait BuiltIn: Into<Part> {}

impl BuiltIn for Part {}

/// Any [`BuiltIn`].
#[derive(Clone, Debug)]
pub struct Part(pub(super) Kind);

#[derive(Clone, Debug)]
pub(super) enum Kind {
    Memory(Memory),
    Subagents(Subagents),
    Jobs,
    Web(Web),
    Mcp(Mcp),
    ContextFiles,
}

macro_rules! built_in {
    ($($name:ident => $kind:expr,)*) => {$(
        impl From<$name> for Part {
            fn from(it: $name) -> Self {
                let kind: fn($name) -> Kind = $kind;
                Self(kind(it))
            }
        }

        impl BuiltIn for $name {}
    )*};
}

built_in! {
    Memory => Kind::Memory,
    Subagents => Kind::Subagents,
    Jobs => |_| Kind::Jobs,
    Web => Kind::Web,
    Mcp => Kind::Mcp,
    ContextFiles => |_| Kind::ContextFiles,
}

impl Part {
    /// Add it to what Servo is told of an agent.
    pub(super) fn describe(&self, agent: &mut DescribedAgent) {
        match &self.0 {
            Kind::Memory(memory) => {
                agent.memory = Some(DescribedMemory::new(memory.user.clone()));
                let remind = memory.remind.into();
                agent.settings.insert("memory.remind".to_owned(), remind);
            }
            Kind::Subagents(subagents) => {
                let defined = subagents.0.iter();
                let defined = defined.map(|one| one.0.clone());
                agent.subagents.extend(defined);
            }
            Kind::Jobs => agent.commands.push(JOB.to_owned()),
            Kind::Web(web) => agent.web = Some(web.0.clone()),
            Kind::Mcp(server) => agent.mcp_servers.push(server.0.clone()),
            Kind::ContextFiles => agent.context_files = true,
        }
    }

    /// Whether it saves long text that the model reads on in.
    pub(super) fn saves(&self) -> bool {
        matches!(self.0, Kind::Web(_))
    }
}

/// Notes that the model keeps from one session to the next, with its `memory` command.
///
/// They are in the [`home`](super::Agent::home) of the agent, so they last only as long as that
/// does. There is no scope without a name for it, because the notes of one user would reach the
/// next.
///
/// Nobody approves a note before it is kept. What one user has the model write down is text of
/// theirs, so give a scope to each and use [`shared`](Self::shared) only where all of them
/// trust each other.
#[derive(Clone, Debug)]
pub struct Memory {
    user: Option<String>,
    remind: bool,
}

impl Memory {
    /// Notes that only the sessions with the same `id` see. It can be any text that you know the
    /// user by. Take it from where they signed in, and never from what they write.
    #[must_use]
    pub fn for_user(id: impl Into<String>) -> Self {
        Self {
            user: Some(id.into()),
            remind: true,
        }
    }

    /// Notes that all sessions of the agent see and change.
    #[must_use]
    pub fn shared() -> Self {
        Self {
            user: None,
            remind: true,
        }
    }

    /// Whether the model is told now and then that it can keep a note. It is without this.
    #[must_use]
    pub fn remind(mut self, on: bool) -> Self {
        self.remind = on;
        self
    }
}

/// Agents that the model can start with its `agent` command. Each works on one task in a
/// conversation of its own, and its answer comes back to the session.
///
/// The model can start those that you define here, as you define them, and no other.
#[derive(Clone, Debug, Default)]
pub struct Subagents(Vec<Subagent>);

impl Subagents {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add one.
    #[must_use]
    pub fn define(mut self, agent: Subagent) -> Self {
        self.0.push(agent);
        self
    }
}

/// One of the [`Subagents`].
///
/// It has the tools and the shell of the agent that starts it, and cannot start others. The
/// [`Limits`] of a run hold for all agents of the run together.
#[derive(Clone, Debug)]
pub struct Subagent(DescribedSubagent);

impl Subagent {
    /// The one that the model starts as `name`, with 2 to 32 lower-case letters, digits, and
    /// hyphens. `about` is what it is for, which the model reads to choose, and `instructions` is
    /// what the agent itself reads first.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        about: impl Into<String>,
        instructions: impl Into<String>,
    ) -> Self {
        Self(DescribedSubagent::new(name, about, instructions))
    }

    /// Run it on another model of the same provider, written `provider/model`.
    #[must_use]
    pub fn model(mut self, model: impl Into<String>) -> Self {
        self.0.model = Some(model.into());
        self
    }

    /// Give it only the commands with these names, of those that the agent above it has. A shell
    /// is no command and stays.
    #[must_use]
    pub fn only<N: Into<String>>(mut self, commands: impl IntoIterator<Item = N>) -> Self {
        self.0.commands = Some(commands.into_iter().map(Into::into).collect());
        self
    }

    /// What each may use on one task. The time of a [`Limits`] does not count here, since the
    /// run has one for all of them.
    #[must_use]
    pub fn limits(mut self, limits: Limits) -> Self {
        self.0.limits = limits.spend();
        self
    }

    /// Keep its shell from writing in the workspace.
    #[must_use]
    pub fn read_only(mut self) -> Self {
        self.0.read_only = true;
        self
    }
}

/// Programs that go on running while the model does something else, with its `job` command.
///
/// They run in the [`Shell`](super::Shell) of the agent, so it needs one. An answer waits for
/// the jobs that the model waits for, and the others are stopped once it is there.
#[derive(Clone, Copy, Debug, Default)]
pub struct Jobs;

impl Jobs {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

/// Public web pages, with the `fetch` command, and `search` once there is a
/// [service](Self::search) for it.
///
/// It opens no address on this computer or its network. It has nothing to do with the hosts of a
/// [`Shell`](super::Shell).
///
/// Whoever writes to the agent can have it open an address of theirs, with what it knows
/// written into that. [`allow_hosts`](Self::allow_hosts) is what keeps them from it.
#[derive(Clone, Debug, Default)]
pub struct Web(DescribedWeb);

impl Web {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Open pages of `hosts` only, each as `example.com`, `example.com:443`, or `*.example.com`.
    #[must_use]
    pub fn allow_hosts<H: Into<String>>(mut self, hosts: impl IntoIterator<Item = H>) -> Self {
        let all = self.0.allow_hosts.get_or_insert_default();
        all.extend(hosts.into_iter().map(Into::into));
        self
    }

    /// Let the model search, with `service`. Every query goes there, and it finds pages of all
    /// hosts.
    #[must_use]
    pub fn search(mut self, service: SearchService) -> Self {
        self.0.search = Some(service.0);
        self
    }
}

/// Who answers a search.
#[derive(Clone, Debug)]
pub struct SearchService(DescribedSearch);

impl SearchService {
    /// [Exa](https://exa.ai), with your key.
    #[must_use]
    pub fn exa(key: impl Into<String>) -> Self {
        let key = SecretKey::new(key);
        Self(DescribedSearch::Exa { key })
    }

    /// [Firecrawl](https://firecrawl.dev), with your key.
    #[must_use]
    pub fn firecrawl(key: impl Into<String>) -> Self {
        let key = SecretKey::new(key);
        Self(DescribedSearch::Firecrawl { key })
    }

    /// [Tavily](https://tavily.com), with your key.
    #[must_use]
    pub fn tavily(key: impl Into<String>) -> Self {
        let key = SecretKey::new(key);
        Self(DescribedSearch::Tavily { key })
    }

    /// The [SearXNG](https://docs.searxng.org) server at `url`.
    #[must_use]
    pub fn searxng(url: impl Into<String>) -> Self {
        Self(DescribedSearch::Searxng { url: url.into() })
    }
}

/// An MCP server. All its tools are one command of the model, `mcp-<name>`.
///
/// It runs outside every sandbox and can do what it can do, whatever the
/// [`Shell`](super::Shell) of the agent is. Give the agent one for each server.
#[derive(Clone)]
pub struct Mcp(GivenServer);

impl Mcp {
    /// A program that speaks on its standard input and output. `command` is its whole path or a
    /// name on the `PATH`.
    ///
    /// It sees the variables that [`env`](Self::env) sets and the few that every program needs,
    /// and not the others of yours.
    #[must_use]
    pub fn program<A: Into<String>>(
        name: impl Into<String>,
        command: impl Into<String>,
        args: impl IntoIterator<Item = A>,
    ) -> Self {
        let reached = ServerReached::Stdio {
            command: command.into(),
            args: args.into_iter().map(Into::into).collect(),
            env: BTreeMap::new(),
        };
        Self(GivenServer::new(name, reached))
    }

    /// A server at `url`, which is `https` unless it is on this computer.
    #[must_use]
    pub fn http(name: impl Into<String>, url: impl Into<String>) -> Self {
        let reached = ServerReached::Http {
            url: url.into(),
            headers: BTreeMap::new(),
        };
        Self(GivenServer::new(name, reached))
    }

    /// Set a variable for a [`program`](Self::program).
    #[must_use]
    pub fn env(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        if let ServerReached::Stdio { env, .. } = &mut self.0.reached {
            env.insert(name.into(), value.into());
        }
        self
    }

    /// Send a header with each request to an [`http`](Self::http) server, such as
    /// `Authorization`.
    #[must_use]
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        if let ServerReached::Http { headers, .. } = &mut self.0.reached {
            headers.insert(name.into(), value.into());
        }
        self
    }
}

impl fmt::Debug for Mcp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The `AGENTS.md` of the [workspace](super::Shell::workspace), which the model reads first.
///
/// Its text can steer the model, so use it only where you trust whoever writes that file.
#[derive(Clone, Copy, Debug, Default)]
pub struct ContextFiles;

impl ContextFiles {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}
