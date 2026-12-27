//! What `agent <subcommand> --help` prints.

/// The options `start` and `run` share, as every page that lists them does.
pub(crate) const OPTIONS: &str = "  --agent <name>            use an agent definition
  --name <label>            what lists call it; the definition's name by default
  --model <provider/model>  the model it asks
  --effort <level>          its reasoning effort
  --worktree                work in a git worktree of its own, on its own branch
  --read-only               no write access to the project
  --fork                    start with a copy of this conversation; not with --agent,
                            --model, or --effort
  --max-requests <n>        how many model requests it may make
  --max-tokens <n>          how many input and output tokens it may use
  --max-cost <usd>          how much it may cost, in US dollars
Each limit covers the agent and every agent below it.";

const START: &str = "usage: agent start [options] \"<task>\"

Start an agent on one task and print its id at once. The answer reaches this session by
itself when the agent ends, so you can safely end your turn. The task is one argument, or
standard input when there is no argument. After `--`, it may be one word that begins with
a dash.";

const RUN: &str = "usage: agent run [options] \"<task>\"

Start an agent on one task, wait for it, and print its answer. The shell's timeout does
not run while it waits. Use it to pipe the answer into another command, and prefer
`agent start` for most other uses. The task is one argument, or standard input when there
is no argument. After `--`, it may be one word that begins with a dash.";

const WHERE_IT_WORKS: &str = "An agent without --worktree works in the directory of this \
     session and can change the
same files as everyone else there.";

const LIST: &str = "usage: agent list [--all] [--json]

List this session's agents, one line each. Agent 3's own agent 1 is called 3.1.

Options:
  --all   also list the agents below them
  --json  print one JSON object per agent and line

Do not run it in a loop to wait. End the turn instead: each answer starts a new one.

Exit codes: 0 on success, 2 for bad usage, 1 for any other failure.";

const SEND: &str = "usage: agent send <id> \"<message>\"

Send an agent a message. One that is running reads it at its next model request, one that
is queued gets it added to its task, and one that has ended starts a new turn with it.

Exit codes: 0 on success, 2 for bad usage, an unknown id, or a refusal, 1 for any other
failure.";

const STOP: &str = "usage: agent stop <id>...

Stop agents and everything they started, and print how each of them stands. When one of
the ids is unknown, nothing is stopped.

Exit codes: 0 on success, 2 for bad usage or an unknown id, 1 for any other failure.";

const TRANSCRIPT: &str = "usage: agent transcript <id> [--tail N] [--full]

Print an agent's messages, its commands with their output shortened, and the agents it
started.

Options:
  --tail N  print only the last N of those
  --full    shorten nothing

Exit codes: 0 on success, 2 for bad usage or an unknown id, 1 for any other failure.";

/// Each subcommand and its page.
pub(crate) fn pages() -> [(&'static str, String); 6] {
    let start = format!(
        "{START}\n\nOptions:\n{OPTIONS}\n\n{WHERE_IT_WORKS}\n\n\
         Exit codes: 0 once the agent is started or queued, 2 when the command cannot be read or \
         is\nrefused, 1 for any other failure."
    );
    let run = format!(
        "{RUN}\n\nOptions:\n{OPTIONS}\n\n{WHERE_IT_WORKS}\n\n\
         Exit codes: 0 on success, 2 when the command cannot be read or is refused, 4 when a \
         limit\nended the agent, 1 when it failed or was stopped, or for any other failure."
    );
    [
        ("start", start),
        ("run", run),
        ("list", LIST.to_owned()),
        ("send", SEND.to_owned()),
        ("stop", STOP.to_owned()),
        ("transcript", TRANSCRIPT.to_owned()),
    ]
}
