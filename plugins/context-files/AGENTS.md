# AGENTS.md

`servo-agent-plugin-context-files` (plugin id `context_files`) puts a
repository's own instructions in front of the model: `AGENTS.md` and relatives,
the user's own `AGENTS.md` and `CONTEXT.md` in the Servo home, Cursor `*.mdc` rules, and Copilot `*.instructions.md` files. User-facing
behavior is documented in `docs/content/latest/reference/built-in-plugins/context-files.mdx`;
the slices are `S132`, `S441`, `S442`, and `S469` in `spec/roadmap/`.

## How it fits

- Two prompt blocks (`prompt.rs`): `files` (order 200) and `rules` (order 210),
  after the command index (100). Root files and always-on rules ride here.
- Two hooks (`hooks.rs`) cooperate through per-session `Seen` state. `Track`
  (`tool_before`, priority 1000) records the workspace paths a bash command names
  into `pending`, keyed by `call_id`. `Attach` (`tool_after`, priority 50) removes
  that entry by the output's `call_id` and appends new context files and matching
  glob rules in a `<context_files>` block.
- `gate.rs` says which files may be shown; `files.rs` reads and caps files and finds nested ones; `rules.rs` parses rule
  front matter by hand (three keys do not justify a YAML dependency); `paths.rs`
  guesses paths from command text.
- Registration is conditional: `rules` only when a rule directory is enabled, the
  hooks only when `read_nested` or a rule directory is on.

## Gotchas

- **Hook priorities are load-bearing.** `Attach` must run before the secrets
  redactor (priority 100) so attached text is redacted like all other output.
  `Track` must run after every plugin that rewrites a command so it sees the
  command that actually runs. Change a priority and you change what leaks or what
  is tracked.
- `Track` stores per `call_id` because `Attach` runs in a different hook call;
  an output with no pending entry is ignored. `Attach` removes the entry, and `Resync` those of
  calls that got no output, so nothing accumulates.
- Nothing may read outside the workspace root (`ctx.cwd()`), except `user_files`, which
  reads the two fixed names in the Servo home. `paths::touched`
  drops paths that resolve outside it, `nearest_dir` and `nested_for` never climb
  above it, and config entries are validated as relative with no `..`
  (`check_relative`). A context file is text the model is told to trust.
- The per-file cap is `Limits`: `max_context_read_tokens` (default 3500, at the
  spec's `bytes / 4`, so 14 KB) and `max_context_read_lines` (default 200),
  whichever is hit first. A cut lands on a line boundary and the footer names the
  lines shown (`shown 200 of 412 lines`); a single line longer than the whole byte
  cap is clipped instead and keeps the byte footer. Naming the total lines costs
  one chunked pass over the file with no bound on reads, only on memory. Every
  path that shows file text goes through `Limits`.
- Prompt blocks render once per session, so `render` must be deterministic for a
  given workspace: no clocks, no hash-order iteration (rules are sorted by path).
  The `attached` set is session state, rebuilt on every `model_request` from the
  messages actually sent, after the context policy (`Resync`), so resume and
  dropped outputs both work without state of their own. What a result showed is
  read only from the `attached` annotation `Attach` puts on it, and the `read` one for a
  file that the command printed by itself, under this
  plugin's id (which the host sets), never from the output's text: a command can
  print anything. The `data` shape (`{"paths": [..]}`) is read back from stored
  logs, so change it compatibly. Bodies still have the block's tags escaped so
  the model reads a whole file as one. `Attach` caps one command's attachments at
  four per-file limits and names the rest.
- **Every file of the workspace goes through `gate.rs`**, whatever leads to it: a root file, a
  nested file, a rule, an import, or `sources.rs`. Nothing outside the workspace and nothing that
  the owner closed (`ClosedFiles`) is shown by any name. Where a link leads is held to what an
  import is: not in `.git`, not ignored by git. A nested file is not shown from `node_modules`,
  `site-packages`, or a folder that git ignores. `Gate::open` opens the path that was checked and
  follows no link on it. The user's own files follow links
  anywhere, because only the user writes the Servo home. `files` never names them:
  a trusted project may set it. Rule files are read only up to
  `RULE_READ_LIMIT`, and the rule cache is keyed by the registered `Config`, so a
  reload invalidates it.
- Path detection (`paths.rs`) is a guess from the command string: its own small
  lexer (comments, quotes, operators, heredocs), `cd`/`pushd`/`popd`, compound
  command keywords and subshell tracking, directory flags, and glob expansion.
  An unresolvable `cd` marks the directory unknown instead of reusing a stale
  one. `GLOB_WALK_LIMIT` (2,000 entries) is one budget for every glob in a
  command. Keep failures benign: a wrong guess may miss or add an attachment,
  never alter the command. A path that does not exist counts only when its parent
  does, which is what keeps commit messages and search phrases out.
- Scans are bounded (`SCAN_LIMIT` 20,000 entries for nested files, `WALK_LIMIT`
  5,000 per rule directory). Past a bound the answer degrades to "none".
- Context files load regardless of project trust; trust gates config, not
  repository content the model can already read.

## Relations

- Depends only on `servo-agent-plugin-sdk`; `task deps:rule` enforces it. Do not import
  core or another plugin.
- Sibling `secrets` owns redaction and the priority-100 `tool_after` hook this
  plugin is ordered against. It is otherwise independent of `secrets`,
  `sandbox`, and `jobs`.
- Published crate (ADR-0022); a change to its published surface follows the
  `release` skill.
