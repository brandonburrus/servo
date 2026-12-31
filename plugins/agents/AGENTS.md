# AGENTS.md

`servo-agent-plugin-agents` (plugin id `agents`) is the front of subagents: the
`agent` command, `/agents`, and agent definition files. The contract is
`spec/tech/subagents.md`.

## How it fits

- Core does the work (`core/src/agents.rs`): IDs, the queue, the session, delivery,
  and the log. This crate turns input into one `ChildSpec` and prints what core
  reports. It keeps no state, so nothing here can be out of step with the log.
- `start.rs` is the one path to a start. `agent start` and
  `/agents start` both go through `Agents::start`, so they obey the same limits.
- `definition(config, name, model)` at the crate root gives `servo run --agent` a
  definition as a `ChildSpec` with an empty task.
- `mention.rs` is `@reviewer` in a message (`NameSource`). It starts nothing: the session's model does
  the delegating, from the note that goes with the message. The contract is `spec/tech/agent-mentions.md`. Its note is read with developer authority, so it
  holds definition names, IDs, and fixed words only. The help of `agent start` goes with it as
  `NameNote::manual`, which core sends only when the conversation no longer has it.
- `critic.rs` is `/critic`: `choice.rs` asks for its model, and `material.rs` gathers what it reads. It is the one built-in
  definition, in no list the model sees. The contract is `spec/tech/critic.md`, and the owner approved its texts word for word.
- `/agents` is the text form. The terminal frontend draws its own screen for the
  bare command, so keep the name.

## Gotchas

- **Precedence is option, then definition, then `agents.limits`**, joined in
  `Agents::spec`. `definition()` leaves `agents.limits` out: that is for agents only.
- **The ID is all `agent start` prints on stdout.** Cautions, notes, and reasons go to
  stderr, so `$(...)` stays usable. The model reads both.
- **`Error::Invalid` and `Error::Locked` exit 2, every other error 1.** Core has to
  use `Invalid` for a refusal, or the exit code lies.
- An agent just started is still queued for a moment, so the caution counts queued
  agents too. Counting only running ones makes it depend on timing.
- A fresh agent at the depth limit loses `agent` through its command filter. A fork
  keeps it, because its prompt is a copy that lists it, and is refused when it calls.
- A model name with no `/` in a definition is only ever looked up in `agents.models`.
  Never guess one: another model would be asked and paid for.
- **`agents.global_dirs` is user-only, and `agents.project_dirs` takes only folders that
  trust covers** (`settings.rs`). A definition is instructions, so a project may not
  name a place where one could change without ending its trust.
- **A file that is no definition and a field Servo does not have are no news**, by the
  owner's decision: these folders are shared with other tools. `Catalog::ignored` keeps why,
  for `--agent` with that name. Only a file that cannot be read is a warning.
- The CLI loads a definition's `skills` (`cli/src/agent.rs`), through the `skill` command of
  the agent's own session, so this crate never depends on the skills plugin.
- The command summary opens with what agents are for, "Use to delegate work", and neither it
  nor the help or the prompt block says when work is worth an agent. That is a decision of
  the spec, not an omission. The hints to prefer `wake` over `sleep` and `start` over `run`
  are about waiting, and the one exception.
- **A wake on agents sends nothing.** Answers start turns already, so core's `wake` command
  holds them until the agents it covers have ended (`core/src/agents/mail.rs`). A wake event
  beside them would start a second turn for the same news.
