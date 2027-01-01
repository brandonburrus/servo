//! What of Servo an agent can have besides its own tools.

use std::collections::BTreeMap;
use std::fmt;

use super::tool::Tool;
use servo_agent_protocol::connection::{GivenServer, ServerReached};
use servo_agent_protocol::rpc::{
    DescribedAgent, DescribedMemory, DescribedSearch, DescribedWeb, SecretKey,
};

/// The command that keeps programs running.
pub(super) const JOB: &str = "job";

/// What [`tool`](super::Agent::tool) takes: a [`Tool`] of your own, or one that is part of Servo,
/// which are [`Web`], [`Memory`], [`Jobs`], [`Mcp`], and [`ContextFiles`].
#[derive(Clone, Debug)]
pub struct AnyTool(pub(super) Either);

#[derive(Clone, Debug)]
pub(super) enum Either {
    Own(Tool),
    BuiltIn(Part),
}

/// One that is part of Servo.
#[derive(Clone, Debug)]
pub(super) struct Part(pub(super) Kind);

#[derive(Clone, Debug)]
pub(super) enum Kind {
    Memory(Memory),
    Jobs,
    Web(Web),
    Mcp(Mcp),
    ContextFiles,
}

impl From<Tool> for AnyTool {
    fn from(it: Tool) -> Self {
        Self(Either::Own(it))
    }
}

macro_rules! built_in {
    ($($name:ident => $kind:expr,)*) => {$(
        impl From<$name> for AnyTool {
            fn from(it: $name) -> Self {
                let kind: fn($name) -> Kind = $kind;
                Self(Either::BuiltIn(Part(kind(it))))
            }
        }
    )*};
}

built_in! {
    Memory => Kind::Memory,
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
            Kind::Jobs => agent.commands.push(JOB.to_owned()),
            Kind::Web(web) => agent.web = Some(web.0.clone()),
            Kind::Mcp(server) => agent.mcp_servers.push(server.0.clone()),
            Kind::ContextFiles => agent.context_files = true,
        }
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
#[derive(Clone, Debug, PartialEq, Eq)]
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
pub struct Web(pub(super) DescribedWeb);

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
pub struct Mcp(pub(super) GivenServer);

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
