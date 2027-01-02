---
type: Technical Spec
title: Building agents in code
description: "servo-agent-sdk, with which developers build their own agents, in Rust, TypeScript, and Python: Agent and AgentLoop, what bash can reach in each, opt-in memory and jobs, the developer's own tools, agents of agents, hooks, and what servo rpc gains for it."
tags: [spec, tech, sdk, protocol, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# Building agents in code

**Status**: Built for Rust (`F226`, `F237`), TypeScript (`F227`), and Python (`F228`) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F226`, `F227`, `F228`, `F237`) · **Decisions**: [ADR-0170](../adr/0170-agents-in-code-run-servo-over-rpc.md)

A developer builds an agent of their own as a part of their program: a support agent, a report writer, a bot. It has the developer's
instructions and tools, and Servo's loop, providers, and sandbox. Its users never see Servo, and **may be strangers to the developer**.

```
the developer's program  <-- servo rpc on stdin and stdout -->  servo  <-->  a host for each session
   its tools run here                                                         the loop and bash
```

- **The SDK starts the `servo` program** and speaks [`servo rpc`](rpc.md) to it. The loop is in
  `servo-agent-core`, which is FSL, so the MIT crate does not contain it.
- **In Rust it is the crate `servo-agent-sdk`**, which has nothing else in it. What a plugin is written against is `servo-agent-plugin-sdk` ([ADR-0179](../adr/0179-three-crates-where-the-sdk-was-one.md)).
- **The packages for TypeScript and Python bring the program with them** (how: [npm](distribution.md#the-npm-package), [PyPI](distribution.md#the-sdk-on-pypi)), and both are called
  `servo-agent-sdk` too. The Rust crate looks for an installed `servo`. Each takes a path instead.
- **The order was Rust, TypeScript, Python.**

The guides for developers are [Programmatic Agents](https://getservo.dev/reference/programmatic-agents/) and
the same [in TypeScript](https://getservo.dev/reference/programmatic-agents-typescript/) and [in Python](https://getservo.dev/reference/programmatic-agents-python/). The Rust types are in `sdk/src/`, those for TypeScript in `sdk/typescript/src/`, and those for Python in `sdk/python/src/`. What Servo does with a
description is in `cli/src/described.rs`.

## Two types

| | `Agent` | `AgentLoop` |
|---|---|---|
| For | Most agents | A developer who wants to decide everything |
| The model's one tool | `bash` | `bash` |
| Commands of Servo in it | `skill`, for the folders that the developer names, `ask-user`, when the program has a handler for questions | None |
| [Built-ins](#built-ins) | Each one opt-in | Each one opt-in |
| Compaction of a long conversation | On | On |
| What `bash` reaches with nothing set | [A scratch folder](#what-bash-can-reach) | [A scratch folder](#what-bash-can-reach) |

Neither has memory, jobs, other agents, web access, MCP servers, or context files until the developer adds them. A command of Servo is offered because it is on the agent's list,
and never because this version of Servo has it.

```rust
let agent = Agent::new("support")
    .model("anthropic/claude-sonnet-5-6")
    .instructions("You help the customers of a bike shop with their orders.")
    .skills("./skills")
    .tool(Tool::new("find-order", "Find one order by its number.", |args: FindOrder| async move {
        orders::find(&args.id).await
    }));

let session = agent.session().await?;
let result = session.run("Where is order A-1001?").await?;
println!("{}", result.output);
```

- **An agent is a description** with a name, and a session is one conversation of it. Up to 64 can be open at once in one `servo`, and the next is refused
  with `ErrorCode::TooMany`.
- **`run` gives the final answer**, once the agents and jobs that the model waits for are done. `stream` gives the events on the way. Both are on the agent too, for a conversation of one message.
- **`run_as::<T>`** gives an answer in the shape of a type, held to its JSON Schema.
- **A `RunResult`** has the `output`, the `usage` (requests, tokens, and the cost where prices are known, with the agents below), and the ID of the session. The usage is what `spending` of the session grew by since its last run ended.
- **Nothing begins before it is awaited.** `run`, `run_as`, `stream`, `session`, and `resume` of an agent give a `Start`, which takes a `.context(value)` before that.
- **`interrupt`** ends the run: its turn, the tool that runs, and the subagents and jobs that it started, also while only those are at work. A report of a subagent that the model has not read waits for the next message.
- **What a type says about a number**, such as a range, goes into its description, and nothing checks it. Some providers refuse such a rule in a schema.

### In TypeScript

It is the same API in the manner of the language. What is said below with the Rust names holds for both, and this is what differs.

- **One object has it all**: `new Agent({ name, model, instructions, tools, agents, hooks, shell, limits, ... })`. `agent.with({ ... })` gives a changed copy in the same `servo`, as a clone does in Rust. Lists are added to, and the rest is replaced.
- **A schema comes from a library**, by [Standard JSON Schema](https://standardschema.dev), such as Zod, or is a JSON Schema. It gives the function and the answer their types. A schema of a library also checks what a provider does not, such as a range.
- **`run(text, { output: schema })`** is what `run_as` is in Rust.
- **Only the message of a `ToolError` reaches the model.** JavaScript throws for every bug, so any other error goes to the console and the model reads that the tool failed.
- **`run` begins at once**, since a promise does. Leaving the loop over a `stream` interrupts the run.
- **It ends by itself.** An idle `servo` does not keep the program alive, and it ends when the agent is collected. `close()` does it sooner. A shell around `servo` removes a temporary home, also when the program is killed.
- **It has no dependency**, and needs Node 22. Windows gets an error that says so.

### In Python

This is what differs from the two above.

- **The arguments have names**: `Agent("support", model=..., tools=[...])`. `agent.clone(...)` gives a changed copy in the same `servo`, where lists are added to.
- **A schema comes from the types**: text, numbers, `bool`, `list`, `dict`, `Literal`, enums, dataclasses, and `TypedDict`. `Annotated[str, "..."]` describes one. A model of Pydantic is written and read by Pydantic, which the package does not need otherwise.
- **`run(text, output=Triage)`** is what `run_as` is in Rust, for a type or a JSON Schema.
- **What a call is given comes by type.** The parameter of the type `Call[T]` gets the context of the session, and the model does not see it.
- **It is `asyncio`, with `run_sync` for a script.** Threads hold the connection, so one `servo` serves several event loops, and a session belongs to the one it was opened in.
- **A function that is not `async` runs in a thread of its own**, also a hook and a handler. An interrupt cancels an `async` one, and sets `stopped` for the other, which has two seconds.
- **Canceling a `run` interrupts it**, as `asyncio.timeout` does.
- **Only the message of a `ToolError` reaches the model**, and any other error goes to the logger `servo_agent_sdk`. What a dataclass or a model says is wrong with the arguments reaches it too. An interrupted run is a `RunInterruptedError`, because Python has an `InterruptedError` of its own.
- **It has no dependency**, and needs Python 3.10.

## The developer's own tools

A tool is a function in the developer's program. The model sees a [command](plugin-system.md) in `bash`, as with everything else in Servo:

```
find-order --id A-1001
orders refund --id A-1001 --reason "arrived broken"
```

A tool can have subtools, which are the subcommands of its command, with one line in the model's list for all of them.

```python
@tool
def find_order(id: str) -> Order:
    """Find one order by its number."""

@tool
class Orders:
    """Look up and change orders."""

    @subtool
    def refund(self, id: str, reason: str) -> Refund:
        """Pay an order back."""
```

| | A tool | With subtools |
|---|---|---|
| Rust | `Tool::new(name, about, handler)` | `Tool::group(name, about).subtool(name, about, handler)` |
| TypeScript | `tool({ name, about, input, run })` | `tool({ name, about, subtools: { refund: subtool({ about, input, run }) } })` |
| Python | `@tool` on a function | `@tool` on a class, `@subtool` on its methods |

- **The name** follows the rule for [commands](plugin-system.md), `^[a-z][a-z0-9-]{1,31}$`. In Python `find_order` becomes `find-order`. A name of one letter or over 32, or that is taken twice, or is one of the commands of Servo that the agent has
  is an error when its first session opens. So is a name that a shell answers itself, such as `test`.
- **The schema comes from the types**: `Deserialize` and `JsonSchema` in Rust, the annotations in Python, the `input` in TypeScript. It becomes flags and `--help` by the same rules as
  a tool of an [MCP server](mcp.md), and `--json` takes what no flag can say. A parameter named `json` is refused.
- **Servo checks the arguments against the schema** before the program is called. The model gets a mistake as an error it can correct.
- **What the function returns is printed**: text as it is, the rest as JSON. An error exits with `1`, and its text goes to the model, so it should not hold what the user may not read.
- **It runs in the developer's program, outside any sandbox**, with everything that program can do. Two calls can run at once.
- **Calling one needs no permission question.** The developer offered it. `.ask()` on a tool sends each call to the permission handler first, and on a group it holds for every subtool. A
  [rule](permissions.md) that denies the call still refuses it without a question.
- **The user's identity belongs to the session, not to an argument.** `agent.session().context(value)`, and the same on a `run`, keeps a value that each tool, hook, and handler receives and the model does not see. An `--id` of a customer that the model
  fills in is chosen by whoever writes to it.

## What bash can reach

**The developer's tools are commands in a real shell**, as every command of Servo is, so the model can pipe, loop, and script them. With nothing set, that is a sandboxed shell in an empty folder, for both types
([ADR-0177](../adr/0177-an-agent-in-code-has-a-shell.md)).

The table is what `bash` itself reaches. The developer's tools run in their program, and `Web` and `Mcp` in Servo or beside it, so each has [a reach of its own](#built-ins).

| The developer writes | Programs | Files | Network |
|---|---|---|---|
| Nothing, or `.shell(Shell::scratch())` | A real shell with the programs of the system | An empty folder of the session, deleted with it. The system's own programs and libraries can be read, and nothing else | None |
| `.shell(Shell::workspace(path))` | A real shell with the programs of the system | That folder, to read and write, or to read with `.read_only()`. The scratch folder too. Nothing else but the system's programs and libraries | None, or the hosts named with `.allow_hosts([...])` |

**`scratch` and `workspace` need a working sandbox.** Where there is none, the session does not start, and the error names the fix. There is no mode without a shell. `.unsandboxed()` keeps the shell without a sandbox, for a program
whose container is the boundary. Then `bash` can do all that the program's user can, which includes reading the memory and environment of the developer's program, with its keys, and starting `servo rpc`. The documentation says so.

- **The reads are a list** (`ReadScope::Only`), not everything apart from what is closed, as in a coding session. That scope lets a command write to its scratch folder only, so a writable workspace needs an
  addition to the executors. It also shows the folder of the session, with its log and notes. For an agent only its `outputs/` is shown, since the rest has instructions and what tools returned.
- **What the agent writes in a workspace opens nothing for the next session.** The skill folders in it cannot be written, moved, or replaced, and one that is reached through a link in the workspace is refused. A
  `.git` file that names a repository elsewhere is not followed, so a linked worktree has no history there.
- **In a workspace, the project's own files are data.** Its `AGENTS.md`, `.servo.json`, skills, hooks, and MCP servers are not read. `ContextFiles` reads the first.
- **The agent's commands run without a question anywhere in a line**, apart from `job start`, which runs another program, and a tool that asks. The name has to be certain to be that command: not on a line that sets a variable, for one. When a script
  calls one, the same holds for that call. A redirect to a file is the line's own doing.
- **In a sandboxed scratch shell every line runs**: its [permission mode](permissions.md) is `all`, because nothing in it is anybody's. A workspace and an unsandboxed shell have `manual`. The developer can set another. A question goes to `.on_permission(handler)`. Without a handler it is refused.
- **A subagent and a job have the reach of their session**, never more.

## Built-ins

Each is a value that the developer adds with `.tool(...)`, as a tool of their own, to either type. Its options have types, and the settings of its plugin in [config](config.md) can be given with `.setting(key, value)`.

| Built-in | Adds | To know |
|---|---|---|
| `Memory` | `memory` | Needs a scope: `Memory::for_user(id)` or `Memory::shared()`. There is no default, because one user's notes would reach the next. A scope is a store of its own in the agent's home, and there is no `--everywhere`. Nobody approves a note before it is kept |
| `Jobs` | `job`, `wake` | `job start` runs any program of its shell. A run waits for a job that the model waits for, and stops the others when it ends. Its command line is checked as one of `bash` |
| `Web` | `fetch`, and `search` with a service | Only public addresses, [as in Servo](web-pages.md). It has a network rule of its own, `.allow_hosts([...])`, and leaves that of `bash` closed. Anybody who can write to the agent can have it open any address, and carry what the conversation holds away in one |
| `Mcp` | `mcp-<server>` | The servers that the developer lists. They run outside the sandbox, with the few variables that every program needs and those that the developer sets. A file of the workspace has no say in which are used |
| `ContextFiles` | Nothing | The `AGENTS.md` at the top of the workspace, and no other file. Its text can steer the model |

A developer who wants another kind of memory writes a tool named `memory`. That is allowed while the built-in is not added.

## Agents of an agent

`.agent(other)` gives an agent another one, which its model starts with the `agent` command (and `wake`). It is an ordinary `Agent` with a name, `.about(...)` for the model to choose by, and instructions. The model can start only those, and none is read from a folder.

- **It has its own tools and no others.** A tool that only it has is in the description of the session, and named in `only_below`. Then the agent above is not offered it, cannot run it, and can lend it. Two agents have the same tool when one has a clone of the other's. Two different tools of one name are an error.
- **It works in the session of the one above it**, so it can have that one's shell, or the same without writing, and a model of the same provider. What holds for the whole session belongs to the agent above: handlers, hooks, keys, settings, skills, memory, a home, a limit of time, and further agents. One that has such a thing of its own, other than an equal one, is an error when a session opens. It is never left out in silence.
- **Its limits hold for each task**, and the limits of a run for all together. `--worktree`, `--fork`, `--read-only`, `--model`, and `--effort` of `agent start` are refused, and a limit on the command line can only lower the defined one.

```rust
let researcher = Agent::new("researcher")
    .about("Finds facts in the documentation.")
    .instructions("Answer from the documentation only.")
    .tool(Web::new())
    .limits(Limits::new().requests(10));
let agent = agent.agent(researcher);
```

## Hooks

`.hooks(Hooks::new()...)` runs functions of the program at fixed points. Three of them are [hooks](plugin-system.md) of the plugin `described`, which asks the program over the connection, for the session and the agents below it alike. The last is the SDK's own.

| Hook | When | Can |
|---|---|---|
| `tool_before` | Before a line of `bash` is decided on | Change or deny it. What comes of it still goes through the permissions |
| `tool_after` | Before the model reads what a line printed | Put another text in its place |
| `model_before` | Before a request | End the run |
| `run_end` | When the run is over, before its result is given | Nothing |

- **A hook that fails lets nothing through**: one that panics, that takes over a minute, or whose program is gone. The line is denied, the output left out, and the run ended. The one at the end of a run can stop nothing, and after a minute nobody waits for it.
- **`tool_before` is no boundary.** One effect can be written as many lines. What an agent may not do is kept from it by its tools and its shell.

## What is kept apart from the owner's Servo

The developer often has Servo installed too. An agent shares nothing with it.

- **A home of its own.** By default it is a temporary folder that goes with the program, and a session is deleted once it ends. `.home(path)` keeps sessions, so that `agent.resume(id)` can go on with one, and memory. A
  session is open in one place at a time. Nothing is read from `~/.servo`, `~/.agents`, or `~/.claude`.
- **Keys** come from the environment variable that is usual for the provider, one that the developer names, or `.api_key(...)`. The SDK reads the variable itself, starts `servo` without it, and sends the key over the connection. So no program that Servo starts inherits it, `git` included. It is not written to disk and needs no keychain.
- **The system prompt** starts with the developer's instructions in place of Servo's introduction. What stays is how to use `bash` and the list of commands.
- **No updates, no telemetry, and no questions about trust** in such a process.

## Limits

A stranger can spend the developer's money. One run ends after 50 model requests unless `.limits(...)` says otherwise, and a session can have limits for tokens, cost, and time. 50 is a guess, to be checked with real agents.

**Sessions end with the program.** When the connection is lost, each host stops its commands and jobs and ends. A host whose program was killed is gone within 5 seconds.

## What servo rpc gains

| Method | Direction | What it does |
|---|---|---|
| `sessions.open` with `agent` | To Servo | Opens a session from a description (`DescribedAgent`): `model`, `instructions`, `key?`, `tools` with their schemas, the `commands` of Servo by name, `skills`, `settings`, `memory?`, `subagents`, `only_below`, `hooks`, `web?`, `mcp_servers`, `context_files`, and `shell?`. With it, nothing of the owner's config is read, and the session ends when the program is gone. The home is `SERVO_HOME` of the process |
| `session.commands.offer` | To Servo | This client runs the tools of the description, for as long as it is connected |
| `session.command.run` | To the program | One call of a tool: `call`, `command`, `subcommand?`, `arguments`. Answered with `text` and `is_error` |
| `session.hook.run` | To the program | One question to a hook: `call`, `subagent`, and `at`, which is `tool_before`, `tool_after`, or `model_before`. Answered with `continue`, `change`, or `refuse` |
| `session.command.cancel` | To the program | The turn was interrupted, or the call took too long. It goes for a hook too, whose calls are numbered with those of the tools |
| `session.interrupt` with `run` | To Servo | Ends the run that a message with `terms` began, with its subagents and jobs. Without it only the turn stops |
| `sessions.close` with `delete` | To Servo | Deletes the session once it has ended |
| `session.send` with `terms` | To Servo | The limits of one run, whether somebody answers its questions, and `output_schema` for a typed answer |

- A call goes only to the connection that offered to run them. The host waits for it as `browser.run` does for the app.
- **These methods are for the SDK, and are no public protocol.** An SDK works with the Servo of the same minor version until 1.0, and says so when it finds another. The packages for TypeScript and Python bring theirs, so it concerns Rust, and a program that names a `servo` of its own.
- `servo rpc` refuses to start from a command of the agent (`SERVO_BASH`). A command can unset that variable, so the sandbox is what holds. A session cannot be reached through a new `servo rpc`, because its home is not visible in the sandbox.

## License

The SDK is MIT, in all three languages, and so is what a developer writes with it theirs. The `servo` program that the packages carry stays under FSL-1.1-MIT
([ADR-0010](../adr/0010-publishable-crates.md)). The owner decided on 2026-12-30 that building agents in code is free. The sentence in the guide that says how this fits the FSL's
"Competing Use" is the owner's, who approved its words and that it is published. It is not changed without them.

## Security

- **Whoever writes to the agent is untrusted**, and so is every text that a tool returns. The model can be talked into any call that it could make. What holds is what it can reach: its commands, the shell, which by default has nothing of anybody's in it, and the identity in the session.
- **The tools are the open side.** They run with the rights of the developer's program. The documentation leads with an example that takes the customer from the session.
- **Sessions do not see each other**: a home for each agent, a scratch folder for each session, memory by its scope. Two sessions in one workspace share its files.
- **The program is the owner of its sessions.** It holds the connection, as an app does, and nothing opens a port.
- **The rules of Servo that hold everywhere hold here**: [commands that are always refused](permissions.md#commands-servo-always-refuses), redaction, and what the sandbox protects.

## Failure modes

| What happens | What the program sees |
|---|---|
| No `servo` is found, or one of another version | An error at the first session, with both versions and the command to install |
| The host crashes | The run ends with an error. A session with a kept home can be resumed |
| A tool panics or throws | The model reads that the command failed. The details go to the program's log |
| A tool does not answer | The call ends after the time limit of a `bash` call. The function is told to stop |
| The sandbox cannot run and the shell needs it, which the default one does | The session does not start |
| A hook panics or takes too long | What it was asked about does not happen |
| A limit is reached | The run ends and says which |

## Testing

| Area | Cases |
|---|---|
| Built-ins | An agent that is not defined; each refused flag of `agent start`; `--everywhere`; a page on a host that is not allowed |
| Shells | A file next to the workspace, the session's log, a symbolic link out of it, `~/.ssh`, the environment of the program, the network, on macOS and Linux; a missing sandbox; a tool in a pipe, a loop, a redirect, and a script, also one that asks |
| Types | The commands that each type offers, held to a list, so that a new command of Servo cannot appear in an agent |
| Agents and hooks | A tool, a page, and an MCP server that only the agent below has, run by both; each thing that it cannot have of its own; a hook that changes, denies, panics, and ends the run, above and below |
| Tools | Each type of argument, a wrong one, an error, a panic, two at once, an interrupt, a name that is taken |
| Apart | A home of the owner with skills, hooks, memory, and config, none of which is seen. Two users' memory |
| The end | The program killed in the middle of a turn, with a job and a tool running |
| Languages | One set of cases that each SDK beside the Rust one runs against a scripted model (`testing/e2e/tests/agents_in_languages.rs`), and each example of its guide (`guides_in_languages.rs`) |

## What was tried

A program outside this repository used the released 0.29.0 on Linux over `servo rpc`, with a scripted model, on 2026-12-30.

- A function in the calling program was called through an MCP server on loopback. The whole turn took 206 ms. So the shape works. That way needs a keychain for the server, or the `secrets` plugin turned off, which is why tools get `command.run`.
- Eleven of Servo's commands were offered, the introduction could not be replaced, and `output_schema` was refused in an open session.
- After the program was killed, its host stayed, with about 50 MB.

## Out of scope

- **Plugins for Servo in TypeScript or Python** ([plugins that are programs](plugin-system.md#plugins-that-are-programs)). They extend the owner's Servo. This builds other programs.
- **A service that hosts agents**, a visual builder, and chains or graphs in the manner of LangChain. A program has its own language for control flow.
- **Windows**, until Servo runs there.
- **The loop as a library** in the developer's process. See [ADR-0170](../adr/0170-agents-in-code-run-servo-over-rpc.md).
