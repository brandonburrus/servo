//! What `job <subcommand> --help` prints.

const START: &str =
    "usage: job start [--name NAME] [--wake | --exclude] [--port N]... -- <command...>

Start a command as a background job of this session and print the job's id as soon as the
process is started. It takes an exact argv after `--`; nothing is run through a shell
unless you invoke one yourself. When the session ends, its jobs are stopped.

Options:
  --name NAME    a label for `job list`
  --wake         also arm a wake for this job, as `wake <id>` does; you can then safely
                 end your turn
  --exclude      leave this job out of `wake all` and `wake any`; for one that runs until
                 it is stopped, such as a development server; not with --wake
  --port N       let this job listen on port N of this computer; up to 4 times. You are
                 asked the first time unless the port is in sandbox.network.listen

Without --wake, a job that ends does not wake you. To wait until a server is ready, use
`wake <id> --on-output TEXT`.

Exit codes: 0 once the job is started, 2 for bad usage, 1 for any other failure.";

const LIST: &str = "usage: job list [--only agents|commands]

List this session's jobs, agents included: id, name, status, kind, age, and log size, and
whether a job is excluded or has a wake armed.

Options:
  --only agents|commands  list one kind

A job's status is `running`, `exited N`, or `killed`. An agent's is `queued`, `running`,
`finished`, `failed`, `limited`, `stopped`, or `interrupted`.

Exit codes: 0 on success, 2 for bad usage, 1 for any other failure.";

const LOGS: &str = "usage: job logs <id> [--tail LINES] [--from BYTE]

Print a job's log, which holds its standard output and error together. Without an option
it prints the last 200 lines.

Options, of which only one can be given:
  --tail LINES  print the last LINES lines
  --from BYTE   print from that byte offset onwards; one beyond the end is refused

An agent has a conversation and not a log: read it with `agent transcript <id>`.

Exit codes: 0 on success, 2 for bad usage, 1 for an unknown id, a refusal, or any other
failure.";

const KILL: &str = "usage: job kill <id>

Stop a job: send TERM to its process group, wait two seconds, then send KILL. A job that
already ended is left alone. On an agent it is the same as `agent stop`.

Exit codes: 0 on success, 2 for bad usage, 1 for an unknown id or any other failure.";

/// Each subcommand and its page.
pub(crate) const PAGES: [(&str, &str); 4] = [
    ("start", START),
    ("list", LIST),
    ("logs", LOGS),
    ("kill", KILL),
];
