# AGENTS.md

`servo-agent-plugin-agents` (plugin id `agents`) is the front of subagents: the
`agent` command, `/agents`, and agent definition files. The contract is
`spec/tech/subagents.md`; a change to a flag, key, or file field goes to the owner
first.

## How it fits

- Core does the work (`core/src/agents.rs`): IDs, the queue, the session, delivery,
  and the log. This crate turns input into one `ChildSpec` and prints what core
  reports. It keeps no state, so nothing here can be out of step with the log.
- `start.rs` is the one path to a start. `agent start`, `agent run`, and
  `/agents start` all go through `Agents::start`, so they obey the same limits.
- `definition(config, name, model)` at the crate root gives `servo run --agent` a
  definition as a `ChildSpec` with an empty task.
- `/agents` is the text form. The terminal frontend draws its own screen for the
  bare command, so keep the name.

## Gotchas

- **Precedence is option, then definition, then `agents.limits`**, joined in
  `Agents::spec`. `definition()` leaves `agents.limits` out: that is for agents only.
- **The ID is all `agent start` prints on stdout**, and the answer is all `agent run`
  does. Cautions, notes, and reasons go to stderr, so `$(...)` stays usable. The model
  reads both.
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
- `definition.rs` takes each field it reads out of the frontmatter map, and what is
  left is reported as not used. Read a new field with `remove`, or it is reported.
- The command summary, help, and prompt block say what agents do and never when to
  use one. That is a decision of the spec, not an omission.
