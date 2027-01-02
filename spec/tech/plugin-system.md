---
type: Technical Spec
title: Plugin system
description: "The servo-agent-plugin-sdk plugin contract: plugin lifecycle, contributions, hook points and ordering, and how the built-in plugins use it."
tags: [spec, tech, plugins]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# Plugin system

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) · **Decisions**: [ADR-0002](../adr/0002-compile-time-plugins-then-jsonrpc.md), [ADR-0003](../adr/0003-fixed-loop-drivable-sessions.md)

These are Servo's **harness plugins**: they extend the harness itself, are written against the SDK, and are compiled in, or
one day [run as programs of their own](protocols.md#external-plugin-protocol). In the spec and the code "plugin" alone means one of these.
[Agent Plugins](agent-plugins.md) are something else: folders of skills, MCP servers, and hooks in Claude Code's plugin format or the
[Agent Plugins specification](https://github.com/agentplugins/agent-plugins-spec).

This document defines the plugin half of `servo-agent-plugin-sdk`: the traits a plugin implements, what it can contribute, the order things run in, and how the built-in plugins use the API. Signatures are normative in shape. Exact generics and error types are settled in code.

## Lifecycle

```mermaid
sequenceDiagram
  participant CLI as servo-agent (composition root)
  participant R as Registry
  participant P as Plugin
  participant S as Session
  CLI->>CLI: load config structurally, compute enabled set
  loop each enabled plugin (static list order)
    CLI->>P: manifest()
    CLI->>P: register(&mut Registry, &PluginConfig)
    P->>R: add commands / hooks / prompts / frontends / providers / executors / policies / external commands
  end
  CLI->>R: validate (names, duplicate ids, selected provider/executor ids)
  CLI->>H: fill the HostContext SecretsHandle with the build's secret store
  R-->>CLI: frozen Registry (Arc)
  CLI->>S: create/resume session with Registry
  S->>P: hooks.session_start(...)
  Note over S,P: hooks, commands, policies invoked during turns
  S->>S: /reload: rebuild fresh PluginSet and call register again
  S->>P: hooks.session_end(removed), hooks.session_start(added)
  S->>P: hooks.session_end(...)
```

- The registry is **frozen** per `PluginSet`: at startup and again on an explicit session reload (`S131`). `Plugin::register` must therefore tolerate being called again; a reload registers a session's plugins anew and swaps the set only after the whole refresh succeeds. Within a session it registers the same plugin instances again, so a plugin can hand what is worth keeping from one registration to the next, as `mcp` does with the servers that a change left alone. `HostContext::registering()` says what a registration is for: `Anew` for a start and a reload that somebody asked for, `Changed` when the session goes on by a config that changed. A reload can still fail after its plugins are registered, so what stops or replaces something of the session waits for `Registry::on_used`, which the host calls once the session goes by the registration. A session's first one is used without a call. The start of a surface registers more than once: from the user's own config, for the frontend and what it shows before the project is known, then for what the project may bring, and again after an answer to the trust question. Sessions use the last of these. Plugins cannot add contributions between turns. Dynamic sets, such as the tools an MCP server reports after it connects, live *inside* one command (`mcp-<server>`), not as new commands: the `mcp` plugin registers one command per configured server, and a reload registers them again. For what the person types, a [slash command source](#other-contribution-traits) can come and go.
- Plugin state lives in the plugin struct (shared across sessions in the process) or in per-session state obtained through `SessionCtx::with_state`. That is a type map keyed by plugin id, created lazily.

### What the host enforces at startup

`servo-agent-core` loads the composition root's static list (`PluginSet::load`); it does not know which plugins a surface links. In order, and stopping at the first failure with an `error:` plus `hint:` pair:

1. **Manifests, before anything registers.** The id matches the rule above (underscore-joined words, because it is a top-level config key; command names, slash names, and frontend ids stay hyphenated because they are typed, per [ADR-0021](../adr/0021-underscore-config-keys-and-plugin-ids.md)), no two plugins share an id, and `api_version` is within the host's supported range (`MIN_API_VERSION..=API_VERSION`, negotiated by the SDK). This is checked for the whole list first so a broken build reports the problem rather than a registration side effect.
2. **Top-level `<id>` names an installed plugin.** A top-level config entry for an id this build does not have is an error, not a no-op: silently ignoring it would make `jobs.disabled` look applied in a build without `jobs`, and the setting would seem to take effect the moment the plugin was linked in. Core roots are not plugin ids and collide rather than shadowing core settings.
3. **Manifest-declared narrowing, for every installed plugin including a disabled one.** After duplicate checks, core applies each manifest's `narrow` rules over that plugin's parsed config layers (`$layers`) before deciding the enabled set. User layers establish the effective base unchecked, except that a `ProjectOnly` key may not be set there; each project layer is compared against the effective value so far, with object keys merged recursively and scalars or arrays replacing, so a nearer project file can only tighten what a farther one left. `Limit` lets a project layer add a numeric cap where the effective value is unset or non-numeric, or set one no greater than the effective number; it refuses raising a numeric cap, replacing a non-empty parent object with a non-object, or erasing a numeric cap with `null` or any non-number. `ProjectOnly` is the mirror of `UserOnly`: a user layer that sets the key is refused when the user file is read, whether or not the project is trusted. `DefaultOn` treats unset, `null`, or non-boolean as on and refuses a project layer setting it to `false` while it is on. A failure is a config error whose source names the layer's file and whose message names the plugin id and key: a project layer's hint is to remove it from the project file or set it in `~/.servo/config.json`, and a `ProjectOnly` user layer's to remove it from `~/.servo/config.json` and set it in the project's `.servo.json`. `-c` is the person's own command line and is exempt from every check. Manually built `PluginConfig` settings without layers have no layered scope to check.
4. **The enabled set.** `<id>.disabled: true` drops the plugin before it is asked to register for a session. The loads that administer a config (`servo plugin ls|disable`, `/plugin ls|disable`) ask a disabled one to register into a registry that is thrown away, only to learn whether it owns a frontend and so takes a new surface to change. Plugin entries in project config require a project trust grant (`F37`, [ADR-0017](../adr/0017-project-trust-store.md), amended by [ADR-0043](../adr/0043-content-bound-trust-and-host-enforced-narrowing.md)); TUI presentation keys are the exception and extract to the core TUI config rather than the plugin. Host-owned `disabled` and `hook_timeout_s` remain user-only even for a trusted project. Every build marks a required set, and disabling one of those is an error rather than a silent no-op: without `core`, a session cannot start.
5. **Registration, in static list order.** An `Err` from `register` names the plugin and its settings key, and startup stops: a plugin that cannot configure itself is a plugin that would misbehave quietly.

The enabled ids and versions, in load order, are recorded in `session.created` so a stored session names the build it ran on. `Manifest::priority` orders prompt blocks at equal `order()` and the command index; hooks order by `HookPhase`, then plugin id, and context policies compose explicitly with `ContextPolicy::wraps`, so neither lets a plugin outbid another. It never reorders the static list.

## Core traits

`Manifest`, `NarrowRule`, `NarrowCheck`, `PluginPriority`, `CommandSpec`,
`ChildSpec`, `ContextInfo`, `ContextEntry`, and `SessionSnapshot` own their
strings and serialize, so a host can read them from another process.
`ContextInfo`, `ContextEntry`, `PickItem`, `ModelRef`, and `SessionView` are
wire types in `servo_agent_protocol`, beside the
[plugin-to-host operations](protocols.md#external-plugin-protocol), and are
re-exported at the crate root.

```rust
pub struct Manifest {
    pub id: Cow<'static, str>,         // ^[a-z][a-z0-9]*(_[a-z0-9]+)*$, 2-32 chars, unique
    pub version: Cow<'static, str>,    // semver of the plugin
    pub api_version: u32,              // servo-agent-plugin-sdk major it targets
    pub description: Cow<'static, str>,
    pub priority: PluginPriority,      // default 0; lower runs first for prompts and commands
    pub hook_timeout_s: Option<u64>,   // this plugin's hook timeout when the host default is too short
    pub narrow: Cow<'static, [NarrowRule]>, // keys narrowed between layers, by a project layer or by a user layer (ProjectOnly)
    pub extras: Vec<Extra>,            // files of a session that the host may remove (storage.md)
}

pub struct NarrowRule {
    pub key: Cow<'static, str>,        // relative to the plugin block, e.g. "limits.turns"
    pub check: NarrowCheck,
    pub default: Option<u64>,          // for Limit: the cap that holds when no layer sets one
}
pub enum NarrowCheck { Limit, DefaultOn, UserOnly, ProjectOnly }
impl NarrowRule {
    pub const fn limit(key: &'static str) -> Self;
    pub const fn limit_from(key: &'static str, default: u64) -> Self;
    pub const fn user_only(key: &'static str) -> Self;
    pub const fn project_only(key: &'static str) -> Self;
    pub const fn default_on(key: &'static str) -> Self;
}

`ProjectOnly` ([GitHub references](github.md)) is the mirror of `UserOnly`: it
refuses a user layer that sets the key, for a setting only a project's file can make.

#[async_trait]
pub trait Plugin: Send + Sync + 'static {
    fn manifest(&self) -> Manifest;
    // Called one plugin at a time, in list order. A host may run it on a runtime
    // that ends with the load.
    async fn register(&self, reg: &mut Registry, cfg: &PluginConfig) -> Result<()>;
    // The JSON Schema of this plugin's config block, without the host's `disabled`
    // and `hook_timeout_s`. `None` takes any key.
    fn config_schema(&self) -> Option<serde_json::Value> { None }
}

/// Top-level `<id>` object, deserializable into the plugin's own config type, with
/// where the set is being built and typed host metadata.
pub struct PluginConfig { /* serde_json::Map, HostContext, type-keyed extensions */ }
impl PluginConfig {
    pub fn parse<T: DeserializeOwned + Default>(&self) -> Result<T>;
    /// Host metadata of type `T`, when the host attached one.
    pub fn extension<T: Any>(&self) -> Option<&T>;
    pub fn host(&self) -> &HostContext;
}

pub enum ConfigScope { User, Project }
pub struct SettingsLayer {
    pub scope: ConfigScope,
    pub file: PathBuf,                          // the file that supplied it
    pub settings: Map<String, Value>,           // the plugin's block in that file, host-reserved keys removed
}

/// The session's workspace: cwd, project root and whether it is trusted, the
/// user's home, and Servo's home (every part optional), the host build
/// description (`build_info()`: a `BuildInfo` with the exact version line and
/// the changelog of every release up to it, when supplied), the build's secret store
/// (`secrets()`), and typed host extensions (`extension::<T>()`).
pub struct HostContext { /* opaque */ }

pub struct Registry { /* opaque */ }
impl Registry {
    pub fn command(&mut self, c: Arc<dyn Command>);
    pub fn external_command(&mut self, spec: CommandSpec, path: PathBuf);
    pub fn hook_session_start(&mut self, h: Arc<dyn SessionStartHook>);
    pub fn hook_session_end(&mut self, h: Arc<dyn SessionEndHook>);
    pub fn hook_turn_start(&mut self, h: Arc<dyn TurnStartHook>);
    pub fn hook_turn_end(&mut self, h: Arc<dyn TurnEndHook>);
    pub fn hook_user_message(&mut self, h: Arc<dyn UserMessageHook>);
    pub fn hook_model_request(&mut self, h: Arc<dyn ModelRequestHook>);
    pub fn hook_model_response(&mut self, h: Arc<dyn ModelResponseHook>);
    pub fn hook_tool_before(&mut self, h: Arc<dyn ToolBeforeHook>);
    pub fn hook_tool_after(&mut self, h: Arc<dyn ToolAfterHook>);
    pub fn in_children(&mut self, register: impl FnOnce(&mut Self)); // hooks only a session another one started runs
    pub fn limit_spending(&mut self, cap: SpendCap);                 // "I keep sessions to their limits", and the config's
    pub fn slash_command(&mut self, s: Arc<dyn SlashCommand>);
    pub fn slash_command_with(&mut self, s: Arc<dyn SlashCommand>, options: SlashCommandOptions);
    pub fn prompt(&mut self, p: Arc<dyn PromptContribution>);
    pub fn provider(&mut self, p: Arc<dyn ProviderFactory>);
    pub fn decision_provider(&mut self, f: Arc<dyn DecisionFactory>); // an `api` for models that only answer questions
    pub fn reviewer(&mut self, r: Arc<dyn Reviewer>);                 // one at a time (auto-permissions.md)
    pub fn undo_check(&mut self, c: Arc<dyn UndoCheck>);              // whether an edit could be taken back
    pub fn executor(&mut self, e: Arc<dyn ExecutorFactory>);
    pub fn context_policy(&mut self, c: Arc<dyn ContextPolicy>);
    pub fn frontend(&mut self, f: Arc<dyn Frontend>);
    pub fn prompt_adornment(&mut self, a: Arc<dyn PromptAdornment>);
    pub fn service<T: Service + ?Sized>(&mut self, s: Arc<T>);       // a secret store, a redactor, …
    pub fn status(&mut self, s: Arc<dyn StatusContribution>);
    pub fn change_source(&mut self, s: Arc<dyn ChangeSource>);        // visibility.md
    pub fn warning(&mut self, message: impl Into<String>, hint: impl Into<String>);
    // Called once a session goes by this registration in place of an earlier one.
    pub fn on_used(&mut self, used: impl Fn() + Send + Sync + 'static);
}
```

**Built now:** the commands, typed hook methods, `hook_configured`, `slash_command`/`slash_command_with`, prompts, providers, executors, context policies, frontends, prompt adornments, `service`, `status`, `change_source`, and `warning`, plus `prioritized`, `plugin_id`, `register(RegisteredHook)`, and `into_contributions`. Provider factories are keyed by `api`, executor factories by `sandbox.mode`, context policies by id, and external commands by command name; duplicate ids and duplicate names are rejected at startup naming both plugins. A status id must have the command-name shape and be unique within its plugin; two plugins may use the same status id, and the first non-empty status by plugin priority wins. A configured `providers.*.api` or `sandbox.mode` is validated against the enabled registrations after structural config loading, and the error names the configured key and the registered ids. Context-policy selection stays host code, composes through explicit [`ContextPolicy::wraps`](#other-contribution-traits) declarations, and rejects an ambiguous set at load; there is no `context.policy` config key ([ADR-0019](../adr/0019-model-managed-context-by-edits-and-priority-selection.md)).

**Names are checked once, at startup.** A slash command's name and every one of its aliases share one namespace across the whole build, because that is what a person types; a name, an alias, and another command's spelling collide as one error naming both plugins. Frontend IDs share a separate namespace. Each surface is a command rather than a flag or config key: bare `servo` and `servo session resume` request `tui`, and `servo app` (`F86`) opens the [Mac app](mac-app.md), which is a program of its own. The planned `servo web` (`F71`) runs a second, smaller contract for a server that carries [`servo rpc`](rpc.md) and holds no session ([web interface](web.md#how-it-is-built)). A `--frontend` option and a config key were both rejected, because a surface that does not exist is then a parse error instead of a runtime refusal. Frontend IDs reuse the command-name shape, because a surface is named on a command line and one vocabulary for what can be named is easier to hold. Slash spellings are not held to it: a spelling is only ever typed after a `/` and never resolved on `PATH`, so it has no reason to be shaped like a program. Its shape is the character set a person can type — lower case letters, digits, and hyphens, 1-32 characters, starting with a letter — which is why `q` is not a command name but `/q` is a spelling `/quit` carries. Each of these refuses startup with a problem and a how-to-fix line, the way two commands with one name already do.

**In a chat (`HostContext::is_chat`) `worktree` and `checkpoints` register nothing, and `context-files` reads only the owner's own files**, since its folder holds nothing to load and no repository.

**A plugin reads the workspace through `PluginConfig::host()`, never the process's.** A set is built for one session's workspace, which for a resumed or child session is not the directory the process started in, so the host builds a `HostContext` from the same config sources the session is built from and every plugin registers with it: the working directory, the project root and whether the project is trusted (the store's answer; anything that stops it being read is untrusted), which project it is (`project_identity()`: the main checkout of a worktree that the repository lists, else the project's own folder) and whether the owner declined to trust it (`project_refused()`), so that a plugin can keep something for a project, the project's exact-definition approvals for that trusted current content (`HostContext::approves(plugin, entry, definition_sha256)` and `approvals()`; a different root, untrusted project, or malformed store clears them; one a linked worktree inherits is marked with `ProjectApproval::given_in(checkout)`, and `approves_inherited(plugin, entry, definition_in)` matches it against the definition as it reads in that checkout), the user's home (the `HOME` the session was started with, never the account's), and Servo's home, the host build description (`HostContext::build_info()`: a `BuildInfo` whose `version_line()` is the exact `servo --version` line and whose `changelog()` is the Markdown of the release notes embedded in the build, every release up to its own with the newest first, each absent when the host supplied none), and the prices (`HostContext::extension::<PriceTable>()`: the host attaches a `PriceTable` whose `get(provider, model)` answers with the model's own `pricing`, else its provider's, else the cached models.dev catalog's (`F118`/`S447`), and nothing when none says; a stated price replaces the catalog's entirely, and the cache rates `caching.read_per_mtok` and `write_per_mtok` (`S468`) refine whichever price it answers with. A `Pricing` is a base `Rates` (input, output, and optional cache read and write rates) and context `Tier`s, each a `Rates` that a request whose `input_tokens` is more than the tier's threshold pays for every token, and `rates_for(input_tokens)` picks the one that applies. Rates are fixed-point micro-USD per million tokens so the context stays `Eq`, and `Pricing::cost_usd` multiplies a reply out with every input token at the input rate of the tier its input falls in, leaving the cache split to the budget's own cost math. The catalog is a shared `PriceCatalog`, so cloning the table does not copy the catalog's thousands of models). `PluginSet::load_in` and `load_for_administration_in` take one; `load` and `load_for_administration` attach none, and `plugin_config(settings, id, host)` builds what plugin `id` registers with, for a caller that runs one plugin outside a full set. A plugin that reads project content registers it only when `project_trusted()` holds ([ADR-0017](../adr/0017-project-trust-store.md)).
**Collecting diagnosis does not replace the loaders.** `diagnose_plugins` runs validation and registration over the build's plugins and configured settings without starting a session (`runnable = false`, so external commands are not executed and no frontend, session, or executor starts), collecting every plugin's enabled state and issues, untied errors, warnings, and the available secret store id into a `PluginDiagnosis` for `servo doctor`. The runtime loaders remain fail-fast and stop at the first `Fail`.

**A plugin reports what it skipped with `Registry::warning(message, hint)`.** Every warning carries both what happened and a specific hint for resolving it. The host prints the message with the startup warnings as `<id> plugin: <message>` and renders the hint with the warning wherever the surface shows it; it carries the typed warning, message and hint together, into a reload's report, so a plugin never prints. One line per kind of problem, not per item: detail belongs in the plugin's own listing.

**A slash command whose name comes from the workspace yields.** `SlashCommandOptions::yielding()` marks it at registration with `Registry::slash_command_with` (a plain `Registry::slash_command` command does not yield). The same options carry its listing `kind`, such as `Skill`; both are properties of the registration rather than of the command. When a command that does not yield already holds one of its spellings, the yielding one is dropped with a warning instead of refusing startup, whichever plugin registered first; a file in a repository must not be able to stop the build or take a built-in away. Two commands that both yield, or neither, are still the error above.

**A slash command says which side it is for.** It is for the session unless `SlashCommandOptions::for_surface()` marks it as one that acts on the surface alone, such as `/theme`. A surface reads the mark from `SlashCommandEntry::is_for_surface()`. A terminal whose session is in a [host](detached-sessions.md#slash-commands-move) runs its own commands that are marked, and has the host run every other one. A name that both have is the terminal's.

**A slash command sends a turn with `FrontendServices::submit(text)`.** The turn is queued once the command returns, the way a typed line is: the TUI docks it as the line that ran the command, leaves recall alone (the command's own line is already there), and sends nothing when the command failed. The default refuses, for a surface with no turn to start. `submit_as(text, line)` does the same and shows `line` in place of the line that ran the command, for text that was filled in on a page. When the message is all that follows the command's name, as in `/goal all tests pass`, the conversation shows the line alone.

Each contribution is tagged with the registering plugin's id and with its `Manifest::priority`; `Registry::prioritized` is what the host sets both with, so a plugin never states its own. The prompt budget breakdown uses the id tag, and ordering of prompt blocks and commands uses both; hooks use `HookPhase` and context policies compose through `wraps` instead. `servo plugin ls` reads the same tags, so a contribution is listed under the plugin that registered it. That listing reads the installed list the registry was built from, not the registry, which is why a plugin the settings disabled is named there with nothing under it.

## Commands

```rust
pub struct CommandSpec {
    pub name: String,       // ^[a-z][a-z0-9-]{1,31}$
    pub summary: String,    // index line: when to use it; ≤60 words (warned)
    pub help: String,       // full `--help` text
    pub env_allowlist: Vec<String>, // extra caller variables, beyond SERVO_*; default empty
    pub subcommands: Vec<SubcommandSpec>, // { name, help }; default empty
}

#[async_trait]
pub trait Command: Send + Sync {
    fn spec(&self) -> CommandSpec;
    /// Offered only where an owner can answer; default `false`.
    fn requires_owner(&self) -> bool;
    /// Offered only to the run of an automation; default `false`.
    fn automation_only(&self) -> bool;
    /// Offered only to a session that was opened for this; default `None`.
    fn purpose(&self) -> Option<&str>;
    /// Can be used now; default `true`.
    fn available(&self) -> bool;
    fn starts(&self, argv: &[String]) -> Option<usize>;            // default None
    async fn effect(&self, argv: &[String]) -> CommandEffect;      // default Acts
    async fn invoke(&self, inv: Invocation, io: CommandIo) -> Result<i32>;  // exit code
    /// What the owner reads before a call in a session that has only this command. Default: `Ok(None)`.
    async fn preview(&self, argv: &[String], stdin: &[u8]) -> Result<Option<CommandPreview>>;
    /// Answer a lone `--help`/`-h` from something only known now. Default: `Ok(None)`.
    async fn help(&self, inv: Invocation, io: CommandIo) -> Result<Option<i32>>;
}

pub struct Invocation {
    pub argv: Vec<String>,          // excluding argv[0]
    pub cwd: PathBuf,               // caller's cwd
    pub env: BTreeMap<String,String>, // caller's SERVO_* plus vars listed in spec allowlist
    pub stdin: Option<Vec<u8>>,     // present when caller's stdin was not /dev/null (≤8 MiB)
    pub session: Option<Arc<dyn SessionOps>>, // the session it runs inside, when there is one
    pub cancel: CancellationToken,  // fires when the call, connection, or session goes away
}

pub struct CommandIo { /* stdout(), stderr(): AsyncWrite streaming back over the socket; ask_question() */ }
```

- **`starts` and `effect` tell the [permission check](permissions.md#how-a-command-is-decided) about a command.** `starts` says where the command this one runs begins in its arguments (`job start -- npm install` answers 2), so an entry for the inner command holds for it; it is asked for every line and only reads. `effect` says whether these arguments touch only the session, or notes of the plugin's own that an approval of its own covers (`CommandEffect::Session`), something a read-only session may not do and the command refuses there by itself (`Writes`), or something else outside it (`Acts`, the default); it is asked only in `manual`, when no entry settled the command, and may take a moment. `Invocation::call_id` is the call a command came from, which `BackgroundProcesses::start_for` takes so a job is given what its call was.
- `requires_owner` keeps a command out of every surface without an owner: a headless or child session omits it from the prompt index, `PATH` shims, and dispatcher catalog together, and a direct invocation is refused as unknown. Owner capability is an explicit surface capability, independent of the approval policy. The core `ask-user` command is owner-only.
- `automation_only` keeps a command out of every session that no automation started, and out of the agents of a run, in the same three places. A run that goes on in another session has it there until the run ends, named in a message in place of the prompt. [`notify`](automations.md#when-nobody-is-there) is one.
- `purpose` keeps a command out of every session but those that a plugin opened with the same word (`NewSession::with_purpose`), in the same three places. `session.created` records the word, so a resume keeps the command. A fork and an agent have none. `with_read_only` opens the session without write access to the project where the sandbox can hold it to that, and `with_only_command` one that can run [a single command](permissions.md#a-session-with-one-command). [`reflect`](reflection.md#reviewing-with-a-model) is one.
- `available` is for a command that comes and goes with something outside the session. It is asked before each request to the model and must answer at once. A running session gets the command without a reload, and [a message tells the model](agent-loop.md#a-command-that-comes-and-goes).
- `CommandIo::ask_question(&self, request: &QuestionRequest)` asks the session's owner one question while the hosting model `bash` call is live, through the `QuestionHost` attached with `with_question_host`. `QuestionRequest` carries the question, an optional title, optional choices, and a `multiple` flag: the question must be non-blank, the title and choices are trimmed, non-blank, single-line, and distinct, and `multiple` needs choices. It returns an `Asked`: `Answered` with a `QuestionReply` (`Answered(String)`, `AnsweredChoices { choices, context }`, or `Secret(SecretAnswer)`), `Declined`, `Cancelled`, or `Nobody(why)` when there is no host, no live call, nobody attached, or a surface with no way to ask. It fails only for a question that cannot be put. `Asked::answer` makes an error of every end but an answer, for a command that treats them alike. `with_details` says more of the choice the owner is on, `with_groups` puts choices under headings, and `with_picked` starts a multi-select question with some picked. `with_recommended` marks a choice, `with_previews` shows what each looks like, and `QuestionRequest::of_steps` asks [several](questions.md#contracts), which `AnsweredSteps` answers. `with_secret` asks for a secret in a masked field on one line, `with_one_line` for one line of text, `with_refusal` says on a line in the alert tone why the last answer did not do, and `with_keys` names what `Enter` and `Esc` do. A secret question takes only `Secret`, and no other question does. Core seeds the redactor of the session with the value before the command has it, no event holds it, and only a command can ask for one, so `SessionOps::ask_owner` refuses it. `SessionOps::plugin_settings(plugin)` reads the plugin's block as the config has it now, and `save_plugin_settings(plugin, settings)` sets several of its keys in the user config in one write, under `experimental` where a key is unreleased. The session applies them when its turn ends. `Registry::secret_env(name)` keeps a variable out of the environment of the model's commands and gives its value to the redactor. A free-form question accepts only `Answered(String)` with a non-blank answer; a choice question accepts only `AnsweredChoices`, with exactly one offered choice for single-select or one or more distinct offered choices for multi-select, plus optional non-blank context. Any other shape is refused. `ask-user` prints choices joined with `\n` and, when context is present, appends a blank line, `Additional context:`, and the raw context. An answer is ordinary command information that the command writes to its output, never an approval or permission grant, and question IDs and records are the separate question plane ([ADR-0035](../adr/0035-owner-questions.md)).
- `--help` and `-h` as the **only** argument are answered by the core, and `invoke` never sees them. The core asks the command's `help` first: `Ok(None)`, the default, leaves the answer to `spec().help` printed with exit code 0; `Ok(Some(code))` says the command wrote its own help to `io` and exits with `code`. A command that returns `Ok(None)` must not have written anything. The `mcp-<server>` commands override it, because their help lists the tools the server reports once connected.
- `CommandIo::pictures(Vec<Picture>)` shows the model pictures beside the command's output, through the `PictureHost` attached with `with_picture_host`, and answers each with a `ShownPicture` or a reason. Core [makes them fit](pictures.md#making-a-picture-fit). `picture_refusal` says beforehand why none would be taken. `CommandIo::show(Vec<PictureToShow>, compare)` [shows the owner](pictures.md#showing-the-owner-a-picture) pictures that the model does not see, and answers with their sizes or reasons as `PicturesForUser`. `show_refusal` says beforehand why none could be. `CommandIo::read_file(cwd, path, most)` reads a file through the session's executor, through the `FileHost` attached with `with_file_host`, so a command that is given a path by the model opens only [what a program of the call could](pictures.md#which-files-it-may-open).
- `<subcommand> --help` and `<subcommand> -h`, with nothing after, are answered by the core from `CommandSpec::subcommands` (`with_subcommand(name, help)`) with exit code 0, and neither `invoke` nor `help` sees them. The flag anywhere else, as in `job start -- npm --help`, or after a word the spec does not list, is the command's own argument. `effect` is still asked about such a line. `agent`, `job`, `context`, and `memory` list every subcommand, and `wake` lists `all` and `any`. None of it is in the prompt.
- `name` is checked at startup against `^[a-z][a-z0-9-]{1,31}$`. It is a program name the model types and an index line, so a plugin that installs anything else fails the load rather than putting an unusable shim on `PATH`.
- The host collapses runs of whitespace in a summary before it renders the index, so a summary may be wrapped in the source and still be one line. The word count is taken after collapsing.
- Two plugins may not install one name. Registration order would settle it silently, which reads as "the wrong command ran", so it is a startup error naming both plugins.
- `servo`, `bash`, and the binary's own program name cannot be installed as names. The shim directory is the first `PATH` entry the session's shell sees, so a `servo` shim would replace the harness binary the model is told to call, a shim named after a downstream binary (such as `servo-fixture`) would be read as starting the CLI rather than running the command, and a `bash` shim would replace the shell every tool call runs through. All are startup errors.
- A name `bash` answers itself — `echo`, `printf`, `test`, and the rest of its builtins, or a word it parses as syntax such as `if`, `for`, or `time` — is a startup warning, not an error. The shim is installed and unreachable: the shell answers the name itself, so the command looks hosted and never runs. A command that shadows an ordinary binary (`cat`, `git`) is allowed and does shadow it, which is the point of being able to install one.
- A summary over 60 words is a warning, not a failure: the session starts and says so on stderr. The command still works; only the index line is over its budget. A summary with no words at all also warns, since the index then lists the name with nothing about when to reach for it.
- **Environment forwarding is filtered on the host.** A shim forwards its caller environment in `command.invoke`; the dispatcher keeps only `SERVO_*` names plus the command spec's `env_allowlist`, and the external-command runner applies the same filter again. Allowlist entries must match `^[A-Za-z_][A-Za-z0-9_]*$`, be unique, and may not start with `SERVO_` (those are always present); a list that breaks this stops startup, for in-process and external commands alike. Values never reach a log or an error from the filter. The caller's `SERVO_SESSION_ID`, `SERVO_HOME`, and `SERVO_CONFIG` are always dropped; the host supplies its own session wiring and configuration, and a command cannot redirect either.
- **External executables.** `Registry::external_command(spec, program)` registers an absolute executable path on the same command path as an in-process command. Validation checks the command-name rules, collisions with commands and other external commands (naming both plugins), the reserved names (`servo`, `bash`, and the binary's own program name), the env allowlist, and that the path is an existing executable file. That last check is skipped by the loads that repair a config (`servo plugin ls|disable`, `/plugin ls|disable`), so a plugin whose program is missing can still be listed and turned off; its startup error names `<id>.disabled`, and enabling it stays refused. The host wraps it as a `Command` whose invocation runs directly through the session's selected `Executor::spawn` — exact argv, no shell, caller cwd, the filtered environment, stdin, merged streamed output, exit status, process-group guard, and cancellation/reap semantics. The call ends when the program exits, followed by the same drain window `bash` uses, capped at 1 MiB, so a process it left in the background can neither hold the call open nor grow the session's memory while the program's own tail is kept. `--help`/`-h` interception still happens in the dispatcher before the executable runs. A missing or non-executable file is a clear command error naming the command and path. A spawned child is offered external commands like in-process ones, under its `CommandFilter` and only where its parent hosts them; they run through the child's own executor and guard directory.
- Hosted invocations run on a separate runtime. A command can use `session.spawn(...)`; its handle is a `SessionOps`, which has no call that drives its **own** session while that session's turn is waiting for the command ([ADR-0052](../adr/0052-sdk-contract-shape.md)).
- Each invocation emits a `command.invoked`/`command.finished` event pair nested under the active `tool.started` (or `shell.started`, for a command a person ran). That gives the log and traces a `servo.command` span. The recorded `name` and `argv` are redacted before the event is committed while the command still runs the original arguments.
- A shim holds its connection open until the answer arrives. The invocation is cancelled, and its `command.finished` records exit code 1, when the shim disconnects first (killed, or the pipeline it was in ended), when the call that invoked it is interrupted, and when the session shuts down: the answer has nowhere to go or nobody wants it, so the command must not keep running for a session that is not watching. `Invocation::cancel` fires first and the command has 3 seconds to stop its own child work and return; a future still running after that grace is aborted. An interrupted call does not wait for the shim to die, because one that ignores SIGINT, or was put in the background, never hangs up. A shim still connected is told first with a `-32003` refusal "the call was interrupted", so it prints that instead of a connection closed without an answer. The call an invocation belongs to is the one in progress when it starts: a command left running past its call is stopped by that turn's interrupt and by no later one, and an invocation that starts outside any call has nothing to interrupt it.
- A resume closes an invocation a dead process left open: `command.finished` with exit code 1 is written before the `tool.finished` (or `shell.finished`) of the call that hosted it, so a repaired log never keeps an invocation open. Closing invocations does not depend on repairing the turn: a command started in the background outlives the call that started it, so a turn can be finished while its invocation is not.
- Output is streamed, not collected: each write becomes a `command.output` notification as the command makes it. A command that outruns its reader waits, the way a process writing to a full pipe waits. The wait is bounded in two currencies — payload bytes (4 MiB) and notifications (4096) — because bytes alone do not bound the work: a command writing one byte at a time would otherwise queue four million notifications for the shim to parse.
- A request names the protocol version and the socket checks it. `jsonrpc` defaults to `2.0` in the wire type so a reader that already trusts its peer need not repeat it; a shim that omits it or names another version is refused `Malformed` rather than answered under a contract it never agreed to.
- The socket is served with a cap of `MAX_CONNECTIONS` (64) connections at once and a `FIRST_LINE_TIMEOUT` (5 seconds) for the request line; a connection over the cap is closed immediately, and one that sends nothing has its connection closed when the timeout expires, so an idle or runaway client cannot exhaust the session's tasks or memory. A shim therefore looks whether the session is there, reads all of its standard input for as long as that takes, and only then opens the connection that carries its request. Closing the session aborts the connection tasks still serving accepted connections, after the running invocations have recorded their completions. The socket file is made owner-only (`0600`); if the mode cannot be set the socket is unlinked and startup fails.
- Authorization comes before full decoding: the dispatcher reads a small envelope carrying `id`, `params.token`, and the method/version, and compares the token in constant time before parsing the rest of the request. A wrong token is refused `Unauthorized` even when the rest of the line would not decode, and only an authorized line reaches the full parse of its method: `command.invoke`, or one of the [requests about the session](protocols.md#dispatcher-protocol). Each call, job, and command a person typed has a token of its own, which authorizes any command the session exposes and says what the invocation came from; a process that can read `SERVO_TOKEN` can invoke them, and does so as that caller only when it descends from the process the call started ([permissions](permissions.md#how-a-command-is-decided)). `secret.resolved` is answered only for a `!` command's token ([ADR-0074](../adr/0074-person-commands-and-learned-secrets.md)). A caller-supplied `cwd` must be an existing absolute directory or the invocation is refused before spawning.
- The session's shell gets a `PATH` of the shim directory followed by the parent's. A parent with no `PATH` at all — a daemon started by `launchd` or `systemd` — gets `/usr/bin:/bin` behind it, since the shell is started by name and an empty path is a shell that cannot start.

## Hooks

A hook implements the trait for its one point. Each point has its own owned, serializable `#[non_exhaustive]` input, answer, and optional patch type, so the argument, return, and permission are fixed at compile time and the contract can cross a process boundary later:

```rust
#[async_trait]
pub trait ToolBeforeHook: Send + Sync + 'static {
    fn phase(&self) -> HookPhase { HookPhase::Normal }
    fn fault_policy(&self) -> FaultPolicy { FaultPolicy::FailClosed }
    async fn call(&self, input: ToolBeforeInput, ctx: &SessionCtx) -> Result<ToolBeforeAnswer>;
}

#[non_exhaustive]
pub struct ToolBeforeInput { pub call: BashCall }

#[non_exhaustive]
pub enum ToolBeforeAnswer {
    Continue { patch: Option<ToolBeforePatch> },
    Deny { reason: String, patch: Option<ToolBeforePatch> },
}
```

`HookPhase` is `Early`, `Normal` (default), `Late`, or `Last`; it orders hooks at one point and is distinct from `Manifest::priority`. Every trait has `phase()` and `fault_policy()` defaults, and `call(&self, input: OwnedInput, ctx: &SessionCtx) -> Result<OwnedAnswer>`.

A user-configured handler is the other kind of hook. It is registered with
`Registry::hook_configured`, runs after every plugin hook at its point, sees a
read-only payload, and answers with a `HookOutcome`:

```rust
#[async_trait]
pub trait ConfiguredHook: Send + Sync + 'static {
    fn point(&self) -> HookPoint;
    fn handler_id(&self) -> String;               // `<type>#<index>`
    fn name(&self) -> String;                     // what the model and the owner read; default: the handler id
    fn timeout(&self) -> Duration;                // capped by the plugin's hook timeout
    async fn call(&self, payload: HookPayload, ctx: &HandlerCtx) -> Result<HookOutcome>;
}

impl HandlerCtx {
    pub fn new(cwd: impl Into<PathBuf>) -> Self;
    pub fn with_session(self, session: SessionId) -> Self;
    pub fn with_redactor(self, redactor: RedactFn) -> Self;
    pub fn session_id(&self) -> Option<&SessionId>; // None outside a session
    pub fn cwd(&self) -> &Path;
    pub fn redact(&self, text: &str) -> String;
}

#[non_exhaustive]
pub enum HookOutcome {
    Continue,
    Stop { reason: String },
    Deny { reason: String },
    Allow { reason: String },
    Ask { reason: String },
    Block { reason: String },
    Context { text: String },
}
```

There are **22 hook points**; configure handlers for **19 events**. `turn_start`,
`model_request`, and `model_response` are internal-only plugin seams and are not
configurable. Only the first eight points and `TurnEnd` have a typed plugin trait; the other
thirteen are asked of configured handlers alone.

| Point | Mutable | Decisions allowed | Typical use |
|---|---|---|---|
| `SessionStart` | no | none | Setup, bookkeeping |
| `SessionEnd` | no | none | Teardown, job cleanup |
| `TurnStart` | no | `Stop` | Spend and length limits |
| `UserMessage` | input | `Stop` | Redacting secrets from the input |
| `ModelRequest` | request | `Stop` | Spend and length limits, request params injection, reasoning effort rewrite |
| `ModelResponse` | no | none | Cost tracking |
| `ToolBefore` | call | `Deny` | Policy, approvals, command rewrite |
| `ToolAfter` | output | none | Context meter, output rewriting |
| `Headless` | no | none | Observe a session starting with nobody to ask |
| `InstructionsLoaded` | no | none | Record or inspect loaded instructions |
| `PreTurnEnd` | no | `Block` | Keep the turn going when the work is not done |
| `TurnEnd` | no | none | Record how a turn ended |
| `Interrupt` | no | none | Record that a running turn was interrupted |
| `PreCompaction` | no | `Block` | Veto a compaction (manual reports reason, automatic skips) |
| `PostCompaction` | no | none | Record a committed compaction |
| `PermissionRequest` | no | `Allow`, `Deny`, `Ask` (`Continue` defers to owner) | Answer or route an approval request |
| `WorktreeCreate` | no | `Block` | Veto worktree creation |
| `WorktreeRemove` | no | `Block` | Veto worktree removal |
| `PreModelSwitch` | no | `Block` | Veto a model switch |
| `PostModelSwitch` | no | none | Observe a committed model switch |
| `McpElicitation` | no | `Deny` (`Block` also declines) | Decline an MCP elicitation from a hook |
| `McpElicitationResult` | no | none | Record or inspect the elicitation verdict |

### Configured user handlers (`F51`, [ADR-0040](../adr/0040-user-hooks-and-mcp-elicitation.md))

The `hooks` built-in plugin (`servo-agent-plugin-hooks`) reads `hooks.handlers`
from config and registers one `ConfiguredHook` per entry. Its handler id is
`command#<index>` or `http#<index>`, indexed within the merged handler list.
Handlers receive a redacted, read-only `HookPayload` on stdin (command) or as a
JSON POST body (HTTP); the payload's `hook_event_name` is the point's wire name.
A configured handler can observe or return a decision, but never mutates the
event.

The 19 configurable events, their matcher subject, and the verdict they accept:

| Event | Matcher subject | Accepted verdicts |
|---|---|---|
| `headless` | `approval_policy` | observe only |
| `instructions_loaded` | `path` | observe only |
| `session_start` | `source` | context |
| `session_end` | `reason` | observe only |
| `user_message` | redacted prompt, `source` (`outside`) and `name` for text that [came from somewhere else](detached-sessions.md#sending-from-a-script) | block prompt, or context |
| `pre_turn_end` | `answer` | block, which keeps the turn going |
| `turn_end` | `reason` | observe only |
| `interrupt` | `source` | observe only |
| `tool_before` | tool name | deny |
| `tool_after` | tool name | context |
| `pre_compaction` | `trigger` | block |
| `post_compaction` | `trigger` | observe only |
| `permission_request` | `kind` | allow, deny, ask, or defer |
| `worktree_create` | name, or `"auto"` | block |
| `worktree_remove` | path | block |
| `pre_model_switch` | target `provider/model` | block |
| `post_model_switch` | target `provider/model` | observe only |
| `mcp_elicitation` | server | decline only |
| `mcp_elicitation_result` | server | observe only |

A matcher is a regular expression over the subject; an absent matcher matches
every event of that type. Decision JSON is read from a handler's JSON output:
`decision: "block"` with `reason` (block-capable events), or
`hookSpecificOutput.permissionDecision` (`allow|deny|ask|defer`) with
`permissionDecisionReason` on `permission_request`, `deny` on `tool_before`, and
`permissionDecision: "deny"` on `mcp_elicitation`; `continue: false` with
`stopReason` also blocks block-capable events except `pre_turn_end`. `context` gives
the model text at the events below. `additionalContext`,
`updatedInput`, `systemMessage`, and unknown fields are ignored. A non-object
answer, or an object with no recognized decision field, is a no-op; a recognized
field with an invalid value is a handler error. Observational events ignore
decision fields. A permission `allow` counts only from a handler in the user's config; from a project's it
leaves the question to the owner. On a command question (`kind: "command.permission"`) it lets that line run
once. On a sandbox rerun it grants only the exact offered
`Capabilities` once (`AllowOnce`) and never grants unsandboxed access; with no
offer it falls through. `deny` refuses, while `ask`, `defer`, and handler errors
fall through to the owner, or to the headless policy when there is no owner.
Failure never allows.

- **Hooks that steer the model** (`F184`, [ADR-0102](../adr/0102-hooks-that-steer-the-model.md)).
  - **`context`**, a string in the reply of a `session_start`, `user_message`, or `tool_after` handler, is text for the model:
    `{"context": "Use the staging database for this branch."}`. It is redacted and cut to 16 KiB with a note that it was. A handler
    answers `HookOutcome::Context { text }`, which lets the event go on. At any other event it is ignored.
  - **The model reads it as a named hook's**, between two lines with a random token, and not as the owner's or Servo's
    ([`hook.context`](protocols.md#event-schema)). A command is named by the file it runs, or by the script it gives to an
    interpreter, and an HTTP handler by its host. The text of `session_start` stands before the first message, that of
    `user_message` after the message, and that of `tool_after` after the results of all calls of the reply.
  - **A `UserMessageHook` of a plugin has two more ways**, in its `UserMessagePatch`. `note` is Servo's own words, recorded as a quiet
    `developer.message` after the message, as for `/undo`. `reminder` is the same, but only when the conversation does not still hold it word
    for word, for what the model has to keep in mind, as for a [goal](goals.md). Neither holds words of a person, a model, or a file.
    A message can still be refused after the hook answered. So a plugin that says something once forgets it in `when_told`, which
    runs once the model has it in the conversation.
  - **A plugin adds text at the start of a conversation** with `Registry::opening_text(Arc<dyn OpeningText>)`, as
    [memory](memory.md#what-a-new-session-gets) does. `name()` is what the log and the model know it by, and `text(session)` is asked
    before the first message is recorded, and again at the next turn after the conversation lost it, to a compaction for example.
    Neither a resume nor a text that changed meanwhile adds it twice. The plugin decides for which sessions there is one.
    It has the same record, role, and limit as a handler's text, and no surface shows it. The lines around it are those of
    [text from somewhere else](detached-sessions.md#sending-from-a-script), which name the plugin and say that it is not from the user.
  - **The same text from the same handler is not added again** while the conversation still holds it, so a resume or a reload
    repeats nothing. Text for a prompt that is blocked is dropped.
  - **`pre_turn_end`** is a block-capable event with a matcher over `answer`. It fires in the main session when a reply without
    tool calls has ended normally and no message waits to be read, before `turn.finished`. It does not fire after an interrupt, an
    error, a stop, or a reply that was refused, filtered, or cut off by its length.
  - **Its payload has `answer`**, the text of the reply, **and `continued`**, how often a hook already kept this turn going.
  - **A block, by `decision: "block"` with a `reason` or by exit 2, keeps the turn going.** The reason reaches the model as
    `context` does. `continue: false` is ignored at this event, where it would read as the opposite.
  - **Five times in a turn at most.** The sixth block ends the turn as `completed`, with the warning `hook_continue_limit`, which
    names the hook and its reason.
  - **The owner goes first.** A message that arrives while the handlers run is read in the same turn, the block is dropped, and the
    event fires again after the next answer. An interrupt ends the turn. A handler that fails lets it end.
  - **`tool_after` has `tool_input`**, the call as it ran, in the form that `tool_before` has it.
  - **The terminal shows one [feedback message](../DESIGN.md)** for each, with the hook's name and the first line of its text.
    `/inspect` has the whole text.
- **Transport contract.** Command handlers run the configured absolute
  `command` directly with `args` and no shell, receive the payload as JSON on
  stdin, and get the allowlisted environment (`PATH`, `HOME`, `TMPDIR`, `TMP`,
  `TEMP`, `USER`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TZ`, `SYSTEMROOT`, `PATHEXT`).
  Exit 0 parses JSON stdout (blank or non-JSON stdout is success); exit 2 on a
  block-capable event blocks with a bounded stderr reason (1 KiB, and 16 KiB at `pre_turn_end`), and any other exit is
  a non-blocking handler error. A handler may answer without reading the payload
  ([ADR-0090](../adr/0090-a-hook-may-answer-without-reading-its-input.md)). HTTP handlers POST the redacted payload to an
  `https` URL or a loopback `http` URL with only configured headers, ignore proxy
  environment variables and redirects, parse JSON on 2xx, and treat non-2xx or
  transport failures as non-blocking handler errors. `headers` values are either
  literal strings or `{"secret": "<name>"}` resolved through the secret store.
  A project's handler can name only a secret that starts with `hooks-` or `hooks/`.
  stdout, stderr, and HTTP bodies are capped at 1 MiB; overflow is a
  non-blocking handler error.
- **A project's command handler runs as the model's commands do** ([ADR-0153](../adr/0153-a-projects-programs-run-as-commands-do.md)):
  with the session's executor, in the session's directory, and with the same few variables as any handler, taken from the environment
  of commands. Outside a session Servo makes an executor for the project, with a temporary folder that is deleted afterwards. With no
  executor it does not run, which counts as a failure of the handler. `hooks.outside_sandbox`, in the user config only, is an object of
  lists of program paths by project folder, such as `{ "~/work/api": ["/usr/local/bin/audit"] }`, and a handler whose `command` is one of
  them runs as the owner's do. A linked worktree counts as its main checkout.
- **Validation and trust.** Unknown keys and invalid handler entries fail naming
  the config file and key for active layers. `timeout_s` is 1–600 seconds
  (default 30); host-owned `hooks.hook_timeout_s` caps every handler and is
  refused in project config. An untrusted project's `hooks` block is skipped
  whole. Active layers append user handlers then project handlers, read from the
  per-file `SettingsLayer`s. Each handler is invoked at most once per event
  occurrence, in order, and the first blocking verdict short-circuits remaining
  configured handlers.
- **Runtime ordering and completion.** Plugin hooks run first in ascending
  phase then plugin id; configured handlers run afterward on
  read-only serialized copies. A non-`Continue` internal answer short-circuits
  the configured pass. Whenever a configured handler is invoked — including
  no-ops, errors, and timeouts — the host records `hook.completed` with the
  point, handler id, outcome (`continued|stopped|denied|allowed|asked|error|timeout`),
  duration, and an optional redacted reason before acting on the verdict.
  A plugin hook's fault instead follows its
  `fault_policy` and records one `plugin.error { plugin, point, message }`.
- **Lifecycle and reload.** Startup or resume announces `headless` (when there
  is no person to ask, including `servo run`, headless sessions, and children),
  one `instructions_loaded` per source, then `session_start`. A turn fires
  `user_message` before committing the prompt, then the internal `turn_start`.
  An interrupt fires `interrupt`, then the terminal turn commit, then `turn_end`;
  normal and error exits commit then fire `turn_end`. While a turn is running,
  ending fires `interrupt`/`turn_end` before `session_end`; an idle session fires
  only `session_end`. A reload fires an internal `session_end` for the old
  wiring, rebuilds the prompt, then fires `instructions_loaded` with trigger
  `reload` and `session_start` with source `reload`; the user-visible
  `session_end` does not fire on reload. Canceled operations abort in-flight
  handlers; terminal events (`interrupt`, `turn_end`, `session_end`) run after
  cancellation with their own timeout.
- **Fault policy.** Core owns per-handler timeout, cancellation, and completion.
  A timeout or panic disables only that configured handler until reload; a
  spawn, exit, transport, non-2xx, or schema error fails open for that
  invocation and leaves the handler enabled. Handlers run sequentially per
  event. Reentrant seams avoid mailbox deadlock: `SessionOps::fire_hook` and
  `elicit` reach the session's `HookRunner` directly, and auto-compaction at
  turn start uses them. Operation cancellation aborts in-flight handlers; a reload clears the
  disabled handler set.
- **Outside a session** (`F174`, [ADR-0113](../adr/0113-a-configured-hook-can-run-without-a-session.md)).
  `servo worktree rm` and the [deletion of a session](session-library.md) ask the `worktree_remove` handlers
  through core's `run_handlers`, with the config of the folder the command runs in, or of the main checkout for a deletion. The payload has
  `path`, `root`, `branch`, and `cwd`, and no `session_id`. Timeouts, redaction, trust, and order are as in a session. Nothing is
  recorded, since there is no log: the command line warns of a handler that failed, which blocks nothing. A Ctrl+C ends the handler
  that runs: `servo worktree rm` then removes nothing, and a deletion asks again at the next start.
- **Point semantics.** Compaction fires `pre_compaction` before summarizing and
  `post_compaction` only after a committed `Compacted` edit, never for
  `Nothing` or errors. Worktree placement fires `worktree_create` before
  `user_message`; `worktree_remove` fires after confirmation and safety checks
  and blocking retains the worktree and branch. `HookPayload::worktree_create` and
  `HookPayload::worktree_remove` write what the two say, so a handler hears the same
  whoever makes or removes the worktree. A worktree made before the
  session exists, which is every worktree `servo run` makes, is out of scope for
  hooks. A frontend's automatic placement fires `worktree_create` on the first
  send, and only while `worktree.auto` is on. Model switching is asynchronous at
  the
  session/actor boundary: resolution, validation, and no-ops happen first; a
  `pre_model_switch` veto leaves the model unchanged; every production switch
  path fires the hooks.
- **MCP elicitation.** The MCP client advertises form and URL elicitation. An
  incoming request logs `mcp.elicitation.requested` (redacted message), then runs
  `mcp_elicitation` hooks (a deny or block declines with source `hook`), then
  routes to the owner or the no-owner policy (`no_owner`), unsupported modes
  (`unsupported_mode`), URL requests without a URL (`missing_url`), or invalid
  or unsupported schemas (`invalid_schema`/`unsupported_schema`). URL mode asks
  accept/decline without launching a browser. Form mode supports string
  (`minLength`/`maxLength`), number/integer (`minimum`/`maximum`), boolean, enum
  (`enum`/`enumNames`/`oneOf` const), title/description, and propertyOrder; three
  invalid answers retry then resolve with policy `invalid_answer`, and accepted
  answers carry field names only (`accepted_fields`). Resolution logs
  `mcp.elicitation.resolved` with server, request id, mode, action
  (`accept|decline|cancel`), source (`user|hook|policy|cancel`), and optional
  reason, then fires `mcp_elicitation_result`. Dropping, interrupting, dropping a
  surface, or resuming/forking cancels open requests with reason `cancelled` (or
  the log-failure reason); recovery closes open requested events as cancel, and
  forks treat hook and elicitation events as non-transcript.

| Trait | Input (owned, serde) | Patch on a valid answer | Decision | Default fault policy |
|---|---|---|---|---|
| `SessionStartHook` | `SessionStartInput { session: SessionInfo }` | none | none | `FailOpen` |
| `SessionEndHook` | `SessionEndInput { session, reason: EndReason }` | none | none | `FailOpen` |
| `TurnStartHook` | `TurnStartInput { turn, messages: Vec<Message> }` | none | `Stop` | `FailClosed` |
| `TurnEndHook` | `TurnEndInput { turn, reason: TurnReason }` | none | none | `FailOpen` |
| `UserMessageHook` | `UserMessageInput { input: String, from: Option<String>, typed: Option<String> }` | `UserMessagePatch` | `Stop` | `FailClosed` |
| `ModelRequestHook` | `ModelRequestInput { request: ModelRequest }` | `ModelRequestPatch` | `Stop` | `FailClosed` |
| `ModelResponseHook` | `ModelResponseInput { reply: ModelReply }` | none | none | `FailOpen` |
| `ToolBeforeHook` | `ToolBeforeInput { call: BashCall }` | `ToolBeforePatch` | `Deny` | `FailClosed` |
| `ToolAfterHook` | `ToolAfterInput { output: BashOutput }` | `ToolAfterPatch` | none | `FailOpen` |

`HookPoint` names the point in the event log and in listings; it is not part of the call contract. A hook returns a per-point answer such as `ToolBeforeAnswer::Continue { patch }` or `Deny { reason, patch }`; the host applies the patch only when the answer is valid.

- **The patch is the permission.** A point that accepts a patch hands the hook an owned input and accepts a typed change back; `ModelResponse` and `SessionStart`/`SessionEnd` have no patch. Inputs and answers are `#[non_exhaustive]` and serializable, so adding a field or a point is not a breaking change for a plugin built against an older SDK.
- **`UserMessage` is not where `@file` mentions are read.** The hook sees every message that opens or joins a turn, including the ones a plugin or a `delegate` child sends, and it runs on the host outside the executor's sandbox, so a hook that read files named in the text would read them for the model's own words too. The session reads only the names that whoever sent the message marked in it, before these hooks run, so a hook sees one ordinary message ([names in a message](sessions.md#names-in-a-message)).
- **`UserMessage` comes before `TurnStart`** for the message that opens a turn, so a plugin that resets what it keeps of a turn does it at `TurnEnd`. A turn stopped at either point still has its `TurnEnd`.
- **`TurnStart` carries the transcript**, not a folded snapshot: a live session holds the transcript, and everything else a log reader sees is derived from it.
- **A `ModelRequest` hook may set or clear `reasoning_effort`**, and the core validates the canonical effort after the hooks return and before it builds or sends anything: the level must be one of the model's declared levels and be accepted by the provider's encoder. A hook cannot inject an undeclared level, and a refused round sends nothing to the provider.
- **`ModelResponse` is read-only.** A reply is what the model said; a plugin that rewrote it would be putting words in the model's mouth in the transcript.
- **A command that became a [background job](long-commands.md)** reaches `ToolAfter` with `BashOutput::job` set and no exit code, once, when it is handed over.
- **`ToolAfter` may rewrite the output the model reads** through `BashOutput::set_text`, which keeps `output_bytes`/`output_lines`/`binary` honest. A truncated output's counts describe the file, not the tail, and a binary output's describe bytes the text never showed, so both are left alone. `truncated` is the shell's verdict on the output, not whether the full text reached a file: a run with no output directory, or one whose spill failed, still hands the hooks a shortened view. The rewritten text is what the record and the transcript both carry, so a resume replays the same conversation the live model saw.
- **`ToolAfter` may annotate the result.** `ToolAfterPatch::with_annotation` adds an `OutputAnnotation { plugin, kind, data }` stored beside the output in `tool.finished` and on the folded tool message, and sent to no provider. The host sets `plugin` to the answering hook's plugin, so a plugin can trust what carries its own id where it cannot trust output a command printed. It redacts the strings in `data` and keeps at most 16 KiB of annotations as JSON for one call, dropping one that does not fit with a warning ([protocols](protocols.md)).
- **A hook's patch commits only with a valid answer.** The input is owned and every change travels as a typed patch returned with `Continue`, `Stop` where the point allows it, or `Deny` at `ToolBefore`. An error, panic, timeout, invalid answer, or cancellation discards the patch, so a fault can never leak a half-applied change into the transcript, call, or output.
- **An unhonourable answer is a fault, not a refusal.** Only `TurnStart`, `UserMessage`, and `ModelRequest` may `Stop`; only `ToolBefore` may `Deny`. A configured handler may also `Allow`, `Deny`, or `Ask` at `PermissionRequest`, `Block` at the block-capable points, and `Deny` or `Block` at `McpElicitation`. Answering anything else is treated exactly like an `Err`, following the hook's fault policy. A cancellation discards the scratch copy and emits no `plugin.error`; it returns `Continue` and the caller's cancellation check decides the turn outcome.
- **Fault policy defaults follow the point's power.** Each point trait's `fault_policy()` default is `FailClosed` at gating points (`TurnStart`, `UserMessage`, `ModelRequest`, `ToolBefore`) and `FailOpen` at observer and bookkeeping points (`SessionStart`, `SessionEnd`, `TurnEnd`, `ModelResponse`, `ToolAfter`). A fail-closed fault keeps the hook active: at a point that can end the action it returns `Stop` or `Deny` with reason `the hook faulted: <message>`, and at any other point it drops the scratch copy and continues. A fail-open fault turns off that one hook for the rest of the session and continues. A hook on a gating point that only observes overrides this to `FailOpen` (`AutoCompact` at `TurnStart`, `Track` at `ToolBefore`, checkpoints `Reset`/`Prompt`/`Before`, and context-files `Resync`/`Track`), while `secrets::RedactionHook` overrides every point to `FailClosed` so a scrubber fault cannot switch redaction off. The first fault from a plugin emits one `plugin.error { plugin, point, message }` per session; later faults of that plugin do not repeat it.
- **`SessionStart` fires lazily** on the first `send` (the constructors are sync and hooks are async), and `SessionEnd` fires once, only if the session started: a session that never ran a turn never began, so it never ends.
- **A reload keeps what a session built up with its plugins.** Plugin state, the hooks turned off after fail-open faults, and which plugins already reported a fault belong to the session, so a reload that rebuilds the hook chain keeps all three, including for a plugin removed and added back: off means off for the rest of the session. Once a session has announced its start, a plugin the reload adds is asked `SessionStart` and one it removes is asked `SessionEnd` (reason `completed`), after the new wiring is in place, so each plugin sees a matching pair; before that, a reload asks nothing and the first `send` announces the reloaded set. "Added" and "removed" mean a plugin gaining its first hook or losing its last.
- **A stop says what it was for.** The `Stop` of `TurnStartAnswer` and `ModelRequestAnswer` carries an optional `kind: StopKind` and `hint: String`, built with `stop_for(kind, reason, hint)`; `stop(reason)` carries neither. `StopKind` is an open string with `StopKind::LIMIT` and `StopKind::HOOK_FAULT`. Both fields are recorded in `turn.finished` under `stopped_by`, omitted when absent, and core tags the stop it makes for a faulted fail-closed hook `hook_fault`. A host decides by the kind and never by the plugin ([ADR-0051](../adr/0051-stop-kind-and-plugin-cli-verbs.md)). `UserMessageAnswer::Stop` and a configured handler's `HookOutcome::Stop` carry only a reason.
- **A `Stop` at `TurnStart` or `UserMessage` commits no user message.** An input with no reply is not a conversation, so the log does not claim a message the model never saw. The turn still gets `turn.started` and a `turn.finished { reason: "stopped", stopped_by }`.
- **A `Deny` at `ToolBefore` commits no `tool.started`**: the call never ran. It gets a `tool.vetoed { call_id, plugin, reason, content }` instead. `content` is exactly what the live model was told: `Not run: the hook <plugin> refused it: <reason>`, or `Not run: <reason>` for a permission. An older event has none, and its transcript content stays `denied by <plugin>: <reason>`. Recovery counts a veto as an answer, so a resume does not answer the call twice.
- **An interrupt that lands while a hook holds a call means the call never runs.** The token is checked again once `ToolBefore` returns, before `tool.started` is committed, so a cancelled turn does not run the command a hook just approved or rewrote. The call is answered as interrupted like any other one the turn announced and did not run.
- **State:** `SessionCtx::info()` returns the host-published `SessionView` snapshot: the provider and model the session asks now (`model: Option<ModelRef>`, the key a `PriceTable` is read by), the provider API, its context window when known, the last reply's usage, and the child depth. The host replaces the whole snapshot with `SessionState::set_view`, on a model switch and on `/reload`, so a hook never reads a model from one turn beside a context window from another. `SessionCtx` also carries the session id, the cwd, the directory the plugin keeps this session's files in (`plugin_dir()`, below), and the plugin the context is tagged with. `with_state(|&mut T| ..)` is the calling plugin's own value, created on first use and kept for the session; a plugin never sees another plugin's value, even of the same type.
- **A hook can hold its session's handle and warn.** `SessionCtx::session()` returns `Option<Arc<dyn SessionOps>>`, the same handle a command running in the session gets, when the host installed one (the top-level session does; a child does not). A hook runs in the turn's own task, so `spawn`, `context`, `context_text`, and `edit_context` work, and the handle has no `ask` or other driving call, as a command's has none. `SessionCtx::warn(message, hint)` commits a `session.warning` event whose `code` is the plugin's id, carrying the message and a required hint for resolving it. `SessionCtx::notice(kind, message)` commits a `session.notice` for a neutral outcome needing no action, such as `NoticeKind::Compaction`, with no hint. `SessionCtx::progress(kind, message)` broadcasts a `session.progress`, which is never logged, for something still running that a later notice of the kind will settle. Any of them is how a hook tells the person what it did or why it skipped; the warning's hint is part of what the person is told.
- **The host mints the context.** `SessionState` is the host's handle on a session's map, and `SessionState::ctx(session, cwd, plugin)` is the only way to build one. A plugin cannot ask for a context tagged as another plugin, so isolation is a property of the type rather than of a convention a plugin follows.
- **A plugin's per-session state directory (`F52`, [ADR-0034](../adr/0034-checkpoints-plugin.md)).** `SessionCtx::plugin_dir()` is `<session>/plugins/<plugin id>`, named from the session's own directory and the plugin the context is tagged with, so one plugin is never handed another's. The host sets the session directory once, when it builds the hook chain (`SessionState::set_session_dir`), and it is absent when the host has none to give, as in a unit test that never set one. The directory is **not created**: a plugin makes it (mode `0700`) when it first writes. `PLUGIN_STATE_DIR` (`"plugins"`) is an SDK constant because the host, the plugins, and the `macos` executor must agree on the name; the executor write-denies `<session>/plugins/`, which is what lets a plugin trust what it finds there, because the commands the model runs cannot have edited it ([executors](executors.md#macos-containment)). `SessionHandle::dir` and `plugin_dir` ([Session API](#session-api)) name the same paths for a command or a slash command. A fork does not copy a plugin's state, which describes the session it was made in ([sessions](sessions.md#forks)).
- **A hook can start a process in the session's sandbox (`F8`).** `SessionCtx::spawn(spec)` runs `spec` with the session's executor and command environment, so what a repository configures git to run is confined as a command of the model is. `SpawnSpec::own_state` names one existing folder inside the calling plugin's `plugin_dir()` that this spawn may write to; `spawn` refuses any other folder, and one reached through a link. The host gives the executor with `SessionState::set_confinement`, again on a reload. The caller ends the process, and its output is not recorded. `SessionCtx::run_to_end(spec, limits)` does all of that for a command that is to finish: it keeps the start or the end of the output up to a size, stops the whole group at the time limit or when the caller is dropped, and does not wait for a process that was left running with the output open. `SessionCtx::confinement()` is that executor and environment by themselves, for a program that outlives the call or is started from a handler (`HandlerCtx::confinement()`). `SessionCtx::is_sandboxed()` says whether that executor confines anything, for a plugin that would run what a project names.
- **A hook can scrub text it keeps (`F52`, [ADR-0034](../adr/0034-checkpoints-plugin.md)).** A hook sees a call's arguments as they will run, credentials included, and the host scrubs only the copy it records. `SessionCtx::redact(text)` returns `text` with what the session's redaction boundary removes taken out (the session's secrets and whatever its redactor recognises), so a plugin that keeps any of that text itself, such as a label in its own store, passes it through first. What a plugin says is redacted for it, before it is logged, shown, or read by the model: the reason and hint of a verdict, the error of a fault, and the text of `warn`, `notice`, and `progress`. `redact` is synchronous, and with no redactor installed, which is a host that never set one, it returns the text unchanged: it is never a reason for a plugin to refuse to work. The host installs the closure (`SessionState::set_redactor`, a `RedactFn`) on the hook chain when the session gets its boundary and again when a reload replaces it, so `redact` always scrubs through the boundary the session records with.
- **A hook can ask what it may store (`F135`).** `SessionCtx::storage()` answers a `StorageRoom` for the files the plugin lists as extras: `Free`, `Trim(bytes)` to drop the oldest and ask again, or `Stop(reason)`. It measures the disk, so it is called off the runtime. The host installs it with `SessionState::set_storage`, and without one the answer is `Free` ([storage](storage.md#while-a-session-is-open)). `parse_size` reads a size as the config does.
- **One plugin's bad value is not the session's.** A default value is built outside the lock and then inserted, and every lock read recovers a poisoned guard, so a `Default` that panics costs that one `with_state` call and leaves the rest of the map usable.

**Config shape:** a plugin is configured under a top-level entry keyed by its id, with no `plugin` or `plugins` wrapper. The host reserves `disabled` and `hook_timeout_s` in every entry; `command` and `args` are kept for external plugins (`F53`, deferred), and entries setting either field are rejected with a hint to remove the field. Project config may set plugin entries only after the project is trusted (`F37`, [ADR-0017](../adr/0017-project-trust-store.md)), and a trusted project may only tighten the keys the plugin's manifest declares under `narrow` ([config](config.md)); an untrusted project's gated keys are refused headlessly, asked about in the TUI's startup question box, or skipped per `trust.deny_behavior`, and the project's plugin block is shape-validated only once trust applies.

**Settings per file.** `PluginConfig::settings()` is the merged answer, and core merges objects key by key, so two files that define the same entry under a plugin's block produce one entry neither wrote. A plugin that applies its own precedence between files reads `PluginConfig::extension::<Vec<SettingsLayer>>()` instead: each config file's own block for the plugin, the user file first and the nearest project file last, with the host-reserved keys (`disabled`, `hook_timeout_s`, `command`, `args`) removed as they are from the merged block. The `mcp` plugin does this so the nearest definition of a server wins whole. Core carries the layers inside the merged plugin settings under the host-reserved key `$layers`, strips it before the plugin reads its settings, and attaches the layers to the `PluginConfig` as that typed extension; `servo_agent_core::plugin_config(&PluginSettings, id, host)` builds a plugin's `PluginConfig` that way, layers included, for a surface that reads a plugin's configuration without loading the plugin set. A `PluginConfig` made with `PluginConfig::new`, as a unit test does, has no layers extension, which is not the same as no settings.

**Editing a plugin's settings.** `PluginAdmin::edit_plugin_setting` (see [Session API](#session-api)) writes one key below a plugin's block, with the same JSONC-preserving, locked, atomic writer as enable and disable. User scope edits the user config. Project scope edits a `.servo.json` the session's configuration reads, or the project root's when none is named, and only for a trusted project: an untrusted one is refused with the `servo trust grant` hint. The write is refused before the file is touched when the first key below the block is one the host owns (`disabled`, `hook_timeout_s`, `command`, `args`). A project file's lock sits under `<SERVO_HOME>/locks/<sha256 of the path>.lock`, so no lock file lands in the repository. Core exposes the same operation as `servo_agent_core::edit_plugin_setting(&Sources, &SettingEdit)` for the CLI.

**Administration and enable/disable (`S355`/`S356`).** Core owns the shared listing, refusal, validation, JSONC writer, and applicability logic used by `servo plugin ls|enable|disable` and `/plugin`. A listing includes every contribution kind — commands, hooks, prompts, slash commands, prompt adornments, statuses, frontends, secret stores, redactors, executors, providers, context policies, external commands, and, reference sources — and is built from the installed plugin list, so a disabled plugin is still named with nothing under it. Enabling removes `<id>.disabled`; disabling writes `<id>.disabled = true` as a surgical JSONC edit that preserves comments, formatting, trailing commas, and unrelated settings, writes atomically via temp+rename in the same directory (following a symlinked config to its target, so the link survives), creates missing dirs/files as `0700`/`0600`, and preserves an existing file mode. The read-modify-write holds an exclusive lock on `<config>.lock`, as the trust store does, so concurrent edits cannot drop each other; an edit that changes nothing takes no lock and creates nothing. Unknown and required plugins are refused before touching disk; disabling is also refused for the active frontend or a provider api or executor id the running session uses (a context policy is not held: at the next reload the host selects the remaining outermost policy, or `identity` when none remains), and for the secret store while a provider in use (the session's, the configured default, or a summarizer or decision role) reads its key from it, naming the cost. In a live session, what the session uses is what its start or its last `/reload` installed, so an edit to the config releases nothing until a reload; the store is also held while the config as it reads now needs it for the next run. Candidate plugin-set validation runs before the write, on the config as it reads under the same lock the write is made under, so two concurrent edits that are each valid alone cannot combine into a config that does not load; a post-write reload failure says the file was written. A successful toggle reports whether it applies after `/reload` (a plugin without a frontend) or in the next session (a plugin that owns a frontend). In a session `/plugin` applies the first kind itself, with [`apply_config`](#session-api). `plugins_for_session` says of each plugin why the session cannot do without it (`PluginListing::needed`), by the same rules that refuse the toggle, so the page offers no action that would be refused. A manifest's `description` is one plain sentence for the owner, because the page shows it.

**Ordering:** ascending `HookPhase` (`Early`, `Normal`, `Late`, `Last`), then plugin id, then registration order. Configured handlers follow, in configuration order. The first `Stop`, `Deny`, `Allow`, `Ask`, or `Block` short-circuits the remaining hooks at that point. Mutations are visible to later hooks.

**Fault isolation:** a plugin hook gets 5s by default, or the plugin's own `Manifest::hook_timeout_s` when it declares one (`compaction` declares 120s because its hook waits on the summarizer, `budgeting` 120s because its first hook reads the logs of the whole session tree, and `checkpoints` declares 30s because its first snapshot hashes the whole checkout), and either is overridable as `<id>.hook_timeout_s`. Each hook is identified across reloads by `(plugin, point, registration ordinal)`. If a fail-open hook returns `Err`, panics (caught with `AssertUnwindSafe(..).catch_unwind()` inside `tokio::time::timeout`), times out, or answers something the point does not allow, only that hook is off for the rest of the session and the chain continues as if it had returned `Continue`; a plugin's other hooks, including its gating hooks, stay active. A fail-closed hook stays active and, at a gating point, returns `Stop` or `Deny` with reason `the hook faulted: <message>`; at a non-gating point it discards the patch and continues. The first fault from a plugin emits one `plugin.error { plugin, point, message }` for the session; a hook that is off is not asked again, and later faults from the same plugin do not repeat the event. A configured handler has its own `timeout_s`, capped by the `hooks` plugin's timeout (600s declared, lowered by `hooks.hook_timeout_s`); it fails open on `Err`, and a panic or timeout turns off that handler alone until a reload.

## Other contribution traits

```rust
pub struct PromptEnv {
    pub os: String,              // std::env::consts::OS, e.g. "macos"
    pub arch: String,            // std::env::consts::ARCH, e.g. "aarch64"
    pub workspace_root: String,  // the root commands run in
    pub commands: Option<Vec<String>>,  // the commands the session offers; None = not said
}

#[async_trait]
pub trait PromptContribution: Send + Sync {
    fn id(&self) -> &str;                                     // unique within the plugin
    fn order(&self) -> i32;                                   // base = 0, index = 100
    async fn render(&self, env: &PromptEnv) -> Option<PromptBlock>;  // None = contributes nothing
}

#[non_exhaustive]
pub struct PromptBlock {                                      // serde; `new`, `with_instructions`, `with_entries`
    pub text: String,
    pub instructions: Vec<InstructionSource>,                // files it loaded, omitted when empty
    pub entries: Option<Vec<PromptEntry>>,                   // what it names one by one, so a change is told alone
}

#[non_exhaustive]
pub struct PromptEntry {                                      // serde; `line`, `document`
    pub kind: String,                                         // singular, as the model is told: "skill"
    pub name: String,                                         // unique among its kind in the block
    pub text: String,                                         // what the block says of it
    pub document: bool,                                       // a text of its own, not a line of a list
}

#[async_trait]
pub trait SlashCommand: Send + Sync + 'static {
    fn name(&self) -> &str;                // without the slash
    fn aliases(&self) -> Vec<&str> { Vec::new() }  // other spellings that route here
    fn summary(&self) -> &str;             // shown in /help
    fn activity(&self) -> CommandActivity; // what it does, shown while it runs; checked for proper words
    fn usage(&self) -> &str { "" }         // arguments, as /help writes them
    fn details(&self) -> &str { "" }       // full text for /help <name>
    fn subcommands(&self) -> Vec<CommandDoc> { Vec::new() } // nested /help targets
    fn help_section(&self) -> Option<HelpSection> { None }  // a list it adds to /help
    fn cancellable(&self) -> bool { false } // a person may cancel it while it runs
    fn echoed(&self) -> bool { true }       // its line is shown in the conversation
    async fn completions(&self, args: &str, services: &dyn FrontendServices,
                         session: Arc<dyn SessionHandle>) -> Vec<Completion> { Vec::new() } // ways to finish `args`; only reads
    async fn run(&self, args: &str, services: &dyn FrontendServices,
                 session: Arc<dyn SessionHandle>) -> Result<()>;
}

// Registered with Registry::slash_command_with(command, options).
pub struct SlashCommandOptions { /* yielding: no, to named commands, or to every other one (yielding_last), kind: Option<String>, for_surface: bool, topic: Option<HelpTopic> */ }

/// What /help groups a command by. A topic this build does not know is read as `Other`.
pub enum HelpTopic { Sessions, Conversation, Model, Files, Background, Memory, Permissions, Setup, Other }

/// Things a person set up and can use through a command, such as their own agents. Commands of
/// the kind `Workflow` join a section named `Workflows`, each as one item with its entry.
pub struct HelpSection { pub name: String, pub about: String, pub empty: String, pub entries: Vec<HelpEntry> }
pub struct HelpEntry { pub name: String, pub summary: String, pub facts: Vec<(String, String)>,
                       pub text: String,     // the Markdown it consists of
                       pub insert: String }  // what choosing it writes in the prompt

pub trait ContextPolicy: Send + Sync {
    fn id(&self) -> &str;
    /// The id of the policy this one wraps, when it decorates another view.
    fn wraps(&self) -> Option<&str> { None }
    /// Map the folded conversation to the message list sent to the model.
    fn view(&self, snap: &SessionSnapshot) -> Vec<Message>;
}

#[async_trait]
pub trait Frontend: Send + Sync + 'static {
    fn id(&self) -> &str;
    /// Owns the process for the length of the call: sets the surface up, drives the
    /// session, and puts everything back before returning, including on a panic.
    async fn run(&self, host: FrontendHost, start: FrontendStart) -> Result<u8>;
    fn install(&self, commands: Vec<Arc<SlashCommandEntry>>) {}   // the build's slash commands, before `run`
    fn install_prompt_adornments(&self, adornments: Vec<Arc<dyn PromptAdornment>>) {}
    fn install_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {}
    fn install_dictations(&self, dictations: Vec<Arc<dyn Dictation>>) {}
    fn install_snippet_readers(&self, readers: Vec<Arc<dyn SnippetReader>>) {}
}

pub struct SecretEntry {
    pub name: String,                    // logical name, no prefix
    pub updated_at: Option<String>,      // RFC 3339 UTC of the last write
}

#[async_trait]
pub trait SecretStore: Send + Sync + 'static {
    fn id(&self) -> &str;
    fn get(&self, name: &str) -> Result<Option<SecretValue>>;
    fn set(&self, name: &str, value: &SecretValue) -> Result<()>;
    fn remove(&self, name: &str) -> Result<bool>;
    fn list(&self) -> Result<Vec<SecretEntry>>;        // index only, sorted by name, never values or keychain reads
    fn known_values(&self) -> Vec<String> { Vec::new() } // cached successful resolutions; never reads the backend
    fn waiting_for_user(&self) -> bool { false }        // in-process state only; never contacts the backend or prompts
}

pub trait StatusContribution: Send + Sync {
    fn id(&self) -> &str;
    fn status(&self) -> Option<String>;             // polled per frame; None is silent
    fn needs_owner(&self) -> Option<OwnerNeed> { None } // asked once a second; a wait that has lasted
}

pub trait Dictation: Send + Sync {
    fn id(&self) -> &str;
    fn record_mode(&self) -> RecordMode { RecordMode::Toggle } // or Hold
    fn setup(&self) -> Option<String> { None }      // the slash line to run first, e.g. for a download
    fn start(&self) -> Result<Recording>;           // on a keypress; returns at once
}

pub enum DictationEvent {
    Partial(String),                                // replaces the last partial
    Settled(String),                                // takes the partial's place and stays
    Warning(Warning),
    Failed(Warning),                                // ends it; settled text stays
}

impl Recording {                                    // dropping it discards what was not settled
    pub fn new(events: BoxStream<'static, DictationEvent>, stop: impl FnOnce() + Send + 'static) -> Self;
    pub fn stop(&mut self);                         // what was heard settles, then the events end
    pub async fn next(&mut self) -> Option<DictationEvent>;
}

pub trait Redactor: Send + Sync + 'static {
    fn id(&self) -> &str;
    /// Replace secret occurrences; `known` is the values the store has already resolved.
    fn redact(&self, text: &str, known: &[String]) -> Redaction;  // text + count only
    /// Redact the longest prefix safe to stream now, holding back a tail that
    /// may still complete a secret. The default holds everything.
    fn redact_stream(&self, text: &str, known: &[String]) -> StreamRedaction;
    /// A bounded stateful pass over chunks of one field, or `None` to let the
    /// host use a bounded last-resort hold-back.
    fn bounded_stream(&self, known: &[String]) -> Option<Box<dyn RedactionStream>>;
}

pub trait RedactionStream: Send {
    fn push(&mut self, text: &str) -> String; // longest safe prefix now
    fn finish(&mut self) -> String;           // remaining safe text at end
    fn holding(&self) -> bool;                // still withholding a construct
    fn changed(&self) -> bool;                // replaced or withheld anything
}

pub struct FrontendStart {
    pub resume: Option<ResumeTarget>,      // None: start a new session
    pub model: Option<String>,             // resolved the way `run -m` resolves it
    pub task: Option<String>,              // sent as the session's first turn
    pub attachments: Vec<Attachment>,      // files for the prompt field; nothing is sent
    pub notice: Option<String>,            // a line shown for as long as the surface is open
    pub presentation: Presentation,        // how the person has a session shown; a project's comes from startup()
    pub theme: Theme,                      // the colours the surface draws in; user-only, read once at start
}
```

- **Secret store and redactor:** at most one enabled plugin may contribute each; a second is a startup error naming both plugins. The host treats values as opaque through `SecretValue` (redacted `Debug`, explicit `expose_secret`, no `Display`/`Serialize`). The host redaction boundary uses those contributions at loop boundaries even without a hook, so a contributed redactor is not optional advice: prompts are redacted before storage and hashing, user input and tool metadata/errors before commit, model requests and streamed deltas before encoding/display, replies before persistence/display, tool results regardless of hook cancellation, and child spawn specs before logging. Streamed redaction uses the redactor's bounded `RedactionStream`; a redactor that does not implement one gets a bounded fallback that withholds later output after 16 KiB rather than retaining an unbounded tail. A child inherits the parent boundary's known values before its own prompt is redacted, so a parent credential is scrubbed without another keychain read. The `secrets` plugin's pattern redactor streams safe prefixes with a bounded hold-back and implements `RedactionStream`, and it also runs hooks at `SessionStart`, `UserMessage`, `ModelRequest`, and `ToolAfter`. Redaction never includes a value, prefix, or surrounding line in diagnostics; only the `[redacted]` marker and count appear. With `secrets.disabled: true` or the plugin absent, its contributions are skipped: no keychain storage or retrieval, no `api_key_secret`/default keychain provider resolution (startup fails with an error naming the plugin when a provider needs it), no `servo secret` operations, no redaction hooks, and an inert host boundary. A live session is the exception: a `/reload` onto a set with no redactor keeps the one the session had, with every value it knew, and children spawned afterwards inherit both, so disabling the plugin never exposes what the session already protected. The local diagnostic log, telemetry, and provider error scrubbing continue through the same SDK pattern engine and rule set without the plugin, seeded from configured endpoint and environment credentials; `SERVO_BASH` remains an implicit guardrail, not containment, and the real boundary is the executor/sandbox (`F35`, keychain access controls).
- **Services: what one plugin does for the others.** A secret store, a redactor, a dictation source, a spending source, `GitHubReader`, `MemoryStore`, `AutoMerge`, `Widgets`, `SessionJobs`, `SessionWorkflows`, and the `*Sources` of the plugins that own definitions are each a trait whose `dyn` type is a `Service`. A plugin offers one with `Registry::service::<dyn X>(…)`, and others reach it through the `ServiceHandle` of `HostContext::service::<dyn X>()`. A build has at most one of each: a second is a startup error that names both plugins. The handle answers `None` inside `register` and when no enabled plugin offers the service, because the host fills it once every plugin has registered. A new service is a trait and its line in `services!`, and needs no method on `Registry`, `Contributions`, or `HostContext`.
- **Reading secrets from another plugin.** `HostContext::secrets()` returns a `SecretsHandle`, which is the `ServiceHandle` of the secret store, and `SecretsHandle::store()` gives the build's `SecretStore`, if any. A plugin registers before the plugin that owns the store may have, and reads a value only later, when a command runs or a connection opens, so the host fills the handle once every enabled plugin has registered: `store()` is `None` inside `register`, and afterwards when no enabled plugin contributed a store (the `secrets` plugin is disabled or not linked). A plugin keeps a clone of the handle and reads through it. A reload builds a fresh set and a fresh handle; what fills it is in the SDK's host-only surface, so a plugin cannot write the store.
- **Live status contributions** are polled while a frontend draws and let a plugin say what is happening without a turn event. `StatusContribution` returns a short label or `None`; polling is cheap, in-process, and side-effect free, and never touches the keychain, network, a prompt, or files. `needs_owner` says that the plugin waits for the owner: an attended session asks every status once a second and announces each wait once, as [`session.attention`](protocols.md#event-schema). A plugin answers only once a wait has lasted a couple of seconds. Statuses are ordered by plugin priority ascending and then registration order, and the first non-empty status wins. A frontend gives that status precedence over an owner question and over its built-in turn status; the TUI draws it as an accent spinner and dim label above the prompt, hides every duration timer while it shows, and keeps ticking on an idle surface. Whitespace is trimmed, control characters are stripped, and only the first line is shown. `Frontend::install_statuses` supplies the statuses before `run`; `StartupAnswer::statuses` updates them once the project is settled, and `SessionSurfaces::statuses` after `/reload` or when a frontend switches sessions, both applied through `FrontendServices::replace_statuses`. `servo plugin ls` lists each status as `id@priority` and `--json` as `{id, priority}`. The `secrets` plugin's `keychain` status contributes `Waiting for you to unlock the keychain` while its store is blocked on the person, or on another Servo that is. `servo run`, `servo secret`, and `servo mcp` have no surface to draw a status, so they print it on stderr as `servo: <status>`, once for each wait that needs the owner. It is also how a plugin says what it is busy with: the `worktree` plugin counts the worktrees its git library is adding and removing, the host's own included, and reports `Creating a worktree` or `Removing worktree`, so no separate activity API exists.
- **Name sources** say what a name that a person typed after `@` means besides a file: `@reviewer` is an agent to the
  `agents` plugin ([agent mentions](agent-mentions.md)). A plugin registers one with `Registry::name_source`.
  - **The session holds the sources**, and a reload replaces them. They are ordered by `Manifest::priority`
    ascending and then registration order, and the first that `holds` a name has it. A name that none holds
    is a file. No frontend installs one: it asks the session, so a terminal in another process has the same
    list and the same names.
  - **`holds` answers from memory.** The other calls only read.
  - **What `resolve` gives follows the words of the message as one block**, when the turn that carries the message
    starts. The host writes the block, so its text cannot end it early. A name that cannot be read stays as typed, with a warning.
  - **`note` goes to the model as a developer message right after the message**, so it holds no words of the owner, a model, or a file.
  - **What the model has to know to use a block or a note is its manual**, set with `with_manual` on a `Reference` or a `NameNote`. It is a
    developer message of its own, sent only when the conversation does not hold it.

  ```rust
  #[async_trait]
  pub trait NameSource: Send + Sync + 'static {
      fn id(&self) -> &str;
      fn sign(&self) -> NameSign { NameSign::At }            // or NameSign::Hash, for `#` and a whole number, or NameSign::And
      fn holds(&self, name: &str, quoted: bool) -> bool;     // by its spelling, from what it has
      async fn complete(&self, typed: &str) -> Completions;  // asked with every key, so from what it has
      async fn resolve(&self, name: &str) -> Result<Option<Reference>>;
      async fn note(&self, _line: &NamedLine, _session: Arc<dyn SessionOps>) -> Option<String> { None }
  }

  #[non_exhaustive]
  pub struct NamedLine { pub text: String, pub names: Vec<LineName> }  // the names this source holds

  #[non_exhaustive]
  pub struct LineName { pub name: String, pub range: Range<usize> }  // without its sign and the sentence's punctuation

  #[non_exhaustive]
  pub struct Reference {
      pub tag: String,                        // of the block it is sent in, such as `github-reference`
      pub attributes: Vec<(String, String)>,  // such as its address
      pub body: Option<String>,               // none for something that is only named
  }
  ```

  A source of `NameSign::Hash` is asked only about whole numbers, so `#123` is an issue where the [`github`](github.md) plugin
  is on and plain words elsewhere. It has a list of its own. `Completions::absent` says that it has nothing to name here: the list
  stays closed, and a message goes as typed with no warning. `Completions::problem` says why there are no rows, in the
  plugin's own words, on the list's one row. `NameSign::And` is for [other sessions](session-messages.md#naming-a-session), and its source is core's own. A message's numbers are looked up at once, each one time, with at most 10 numbers and 10 seconds.
- **Slash command sources** give commands that come and go while a session runs. A plugin registers a `SlashCommandSource` with
  `Registry::slash_command_source`, and `commands()` hands out what there is now, the same `Arc` for one that did not
  change. Each name is a spelling as other commands have, a colon, and up to 128 letters, digits, and any of `_-./`, so
  it never meets a registered command. One that is not, or is there twice, is left out. The `mcp` plugin uses it for prompts.
- **A plugin can color a text of its own in a reply.** `Registry::snippet_reader(Arc<dyn SnippetReader>)` registers one. A surface hands it the text of a code block, whatever
  its language, and it answers with a `Snippet`: what the text is, a tone, and its lines in the inks of `SnippetInk`. It has nothing but the text, runs while a frame is
  drawn, and has to say no to other texts at once. A surface draws the block as usual when the lines do not say what the text says. `Frontend::install_snippet_readers` hands them
  over once, before `run`, because they are the same for every session. The `workflows` plugin knows a valid `WORKFLOW.md` that way.
- **A dictation source writes spoken text into the prompt field.** At most one enabled plugin may contribute one; a second is a startup error naming both plugins. The source listens and recognizes, and the frontend owns the key, the field, and the drawing, so nothing a source says is sent by itself. `Frontend::install_dictations` supplies it before `run`, `StartupAnswer::dictations` once the project is settled, and `SessionSurfaces::dictations` after `/reload` or a session switch, applied through `FrontendServices::replace_dictations`. `FrontendServices::dictate()` starts or stops a recording from a slash command, which always toggles, since there is no key to hold. When `setup()` names a slash line, the key runs that line in place of recording. `servo plugin ls` lists the source's id under `DICTATION` and in `dictations`. What the terminal does with it is in [voice input](voice.md#using-it).
- **Prompt contributions** are rendered once per session (tech spec A5). A block is tagged `<plugin>.<id>`, and that tag is how the budget breakdown names it. The base prompt and the command index are core contributions, so they appear as `core.base` and `core.index`. The host adds `core.environment`, which says where the session works.
- **Order is `order()`, then `Manifest::priority`, then plugin list order.** The index is a core contribution at order 100, so a plugin block below it renders between the base prompt and the index, and one above it renders before the environment. Within order 100 the index sorts at `i32::MAX` priority, so a plugin that also asks for 100 renders above it rather than between the heading and its own lines. Ties keep static list order, which is the order the plugins were registered in. The environment and then the closing line always render last, and no order can get a block under them. The closing line is attributed to `core.base`. A contribution that names the folder ends what sessions in two worktrees [share in the cache](../adr/0155-the-prompt-names-the-folder-last.md) there.
- **The index is built from the registered commands**, one line per command `- <name>: <summary>`, ordered by `Manifest::priority` ascending and then by name. The host collapses whitespace in a summary, so a summary may be wrapped in the source and still be one index line. A block that renders nothing leaves no separator behind.
- **Separators are attributed to the block they introduce**, so the per-contribution byte counts add up to the prompt's size exactly.
- **`PromptEnv` is the whole vocabulary a contribution may render.** Every field is fixed while a process holds the session: the prompt is built at start, resume, and `/reload`, hashed into `session.created`, and compared with that one when it is [rendered again](agent-loop.md#a-prompt-that-changes), so a contribution that rendered a clock or a live metric would make two identical sessions differ and defeat provider prompt caching. Anything time-varying belongs in a tool result or a user message. That is why it holds no date: a session resumed the next day would send a different prefix ([ADR-0076](../adr/0076-the-prompt-states-nothing-that-changes-by-itself.md)).
- **A slash command can say it is cancellable.** A frontend awaits a command, so a command that waits on something slow holds the surface. `cancellable()` (default `false`) lets a person cancel it with Esc or Ctrl-C: the frontend drops the command where it waits, which releases what it held (a child it spawned stops, per the abandoned-spawn rule above, and a summarizer request is abandoned), and says the command was cancelled and nothing was changed, in the place of a progress line the command had up. A command that had already said something is not said to have changed nothing. The contract on the command: commit nothing until finished, and read no keys of its own. The terminal surface keeps drawing on its tick while it waits and ignores every other key typed meanwhile (not queued, not applied to the prompt). Only `/compact` is cancellable today.
- **Prompt adornments are live, modular prompt chrome.** A plugin registers a `PromptAdornment` with `Registry::prompt_adornment`; its `slot()` picks `AboveLeft`, `AboveRight`, `BelowLeft`, or `BelowRight` around the input field and `order()` places it within the slot (lower draws first; ties keep plugin registration order). `render(&PromptAdornmentEnv)` reads one deterministic copy of the frame's live state (`cwd`, `model`, `effort`, `busy`, `turn_ms`, `background_jobs`, `agents`, and the animation `tick`) and returns `None` or styled spans; one call is drawn contiguously, separate adornments are separated by at least one cell, and right-edge slots align against the right edge. The TUI registers a built-in `BackgroundJobs` adornment above-right that shows the accent wedge spinner and `Background Jobs: N` in dim while jobs run, before the turn clock, so the total session work clock stays visually last at the right edge; the row stays visible while idle with jobs. Narrow rows shed the clock first, then whole right-edge adornments from the front, then trailing left-row pieces while more than one remains, clipping the last left piece. Plugins' adornments are installed with `Frontend::install_prompt_adornments` before `run`, updated by `StartupAnswer::prompt_adornments` once the project is settled, and, on `/reload` or a session switch, read from `SessionSurfaces::prompt_adornments` and replaced through `FrontendServices::replace_prompt_adornments`; the TUI merges its built-ins before plugin adornments and hides below-field adornments while `/keybinds` owns that row. Each listing renders an adornment as `<id>@<slot>:<order>` in the `ADORNMENTS` column, with `{id, slot, order}` objects in the JSON `prompt_adornments` array.
- **A slash command can keep its line off the screen.** `echoed()` (default `true`) is whether a surface shows the line that ran the command where a typed line goes. A command whose answer is kept out of the conversation returns `false`, as `/btw` does, so nothing of it is left once it is done. The line is still kept for recall.
- **Slash commands** are frontend-agnostic. `FrontendServices` gives them `print(markdown)`, `warn(&Warning)` for a warning whose message and required hint the surface draws in its own warning style (the default prints `Warning: <message>` and leaves the hint to the surface's style), `notice(kind, message)` for a neutral outcome needing no action, such as `NoticeKind::Compaction` (the default prints the message alone, and the TUI draws it as a dim `▰` note with no label or hint), `progress(kind, message)` for something of that kind that is still running (the default does nothing; the TUI draws one line and the next `notice` of the kind, a `warn`, or a cancel takes its place), `done()` for a command that did what was asked of it when nothing else shows that it did, such as one that says so only with a notice (the default does nothing; the TUI sends the [lines held behind it](surfaces.md#held-lines)), `ask(question) -> answer` for free text, `pick(title, items: Vec<PickItem>) -> Option<usize>` for a choice, `pick_previewing(title, items, start, preview) -> Option<usize>` for a choice whose effect can be seen before it is made, `page(page)` for something to read or look through, `fill_in(form)` for named inputs asked all at once, `show_agent(agent)` to open an agent of the session over the page that is up, both of which refuse by default, `add_provider() -> Option<String>` to have the person set up a provider on the way, refused by default too, `fill_prompt(text)` to begin a line that the person goes on with once the command has returned, refused when something is typed already, `theme()` and `set_theme(theme)`, `sessions()` with the optional `control()`, `surfaces()`, `config()`, `plugins()`, and `worktrees()`, `switch_to(to)`, `slash_docs()`, `replace_slash_commands(commands)`, `replace_prompt_adornments(adornments)`, `replace_statuses(statuses)`, `replace_dictations(dictations)`, `dictate()`, and `quit()`; `open_view(view)` is planned with canvases. `PickItem` is a label, an optional second line, and an optional `trailing` column drawn at the right edge and dimmed — the id of what the label names, added with `with_trailing()` and defaulted to absent, so a frontend that draws nothing there still compiles. A pick is interactive wherever the frontend can be: it draws the list, moves it with `j`/`k` and Up/Down, takes the row on `Enter` or Space, and answers `None` on Esc, so a command offers rows rather than asking for a number to be typed. `pick_previewing` is the same list opened on row `start`, calling `preview(row)` for the row under the cursor each time it moves. The preview is the command's to undo: a `None` answer leaves whatever it changed changed. Its default never calls `preview` and falls back to `pick`, so a frontend that draws no list still compiles. `set_theme(theme)` makes the surface draw in that theme from now on, redrawing what is on screen, and writes nothing to config, which is the command's to do. Its default refuses, for a surface with no colours to change ([ADR-0033](../adr/0033-themes.md)). `aside(title, reply)` shows an answer apart from the conversation: it takes a `BoxFuture<Result<String>>` and a surface that floats boxes returns at once and owns it, so the conversation keeps drawing while the answer is out, closing the box first drops the future (which is how the work behind it is cancelled), and nothing is added to the transcript or the log; the default waits for the answer and prints it under the title, for a surface with nowhere to float one. `page(Page)` shows a `Page` until the person closes it and returns once they have: `Page::text(title, text)` is text drawn exactly as given (wrapped to the width, never cut, not Markdown), `Page::parts(title, parts)` is `PagePart` values drawn one under the other (`Text` as given, with an optional `marker` shown at the right and repeated while the part is scrolled through, `Note` dimmed, `KeyHint`, a key of the terminal and what it does there, which a surface with buttons leaves out, `Rule`, a line across the page, and `Preview`, the last lines of something that is still going in a dim box), `Page::diagram(title, diagram)` is boxes, groups, and arrows that the person moves through, and `Page::table(title, columns, rows)` is rows of one-line cells whose `PageRow::with_detail(text)` or `PageRow::with_detail_lazy(provider)` rows open to a detail and back. A `PageDetail`'s text is fetched through `PageDetail::text()`, which returns borrowed text for an eager detail and evaluates the provider for a lazy one; a frontend asks for it only when its row opens, away from the thread that draws, since the row can be of a command in another process, and holds the result while the row stays open, so a table can build an expensive detail on demand instead of for every row and does not rebuild it on every draw. `Page`, `PageContent`, `PageRow`, and `PageDetail` are built with constructors (`Page`, `PageContent`, and `PageRow` are `#[non_exhaustive]`); the default `page` refuses with `Error::Invalid`, so a frontend with nowhere to show one compiles unchanged and the command's own error is what the person sees. Nothing on a page is logged, and the TUI draws it as [Page](../DESIGN.md#page). `slash_docs()` reads every command as a `CommandDoc` carrying the other spellings it answers to, because routing wants an alias collapsed onto the command while a listing wants it named on that command's row. Each frontend implements those its own way. A command prints to the person, not to the model, so nothing it shows is committed to the log. The `tui` plugin registers the ones that act on the terminal: `/help`, `/new` (alias `/clear`), `/resume`, `/copy`, `/theme`, `/keybinds`, `/changelog`, and `/quit` (aliases `/exit` and `/q`). The `commands` plugin registers the ones that act on the session: `/fork`, `/rename`, `/model`, `/effort` (alias `/thinking`), `/permissions`, `/sandbox`, `/inspect`, `/reload`, `/plugin`, and `/config`.
- <a id="a-page-that-can-be-acted-on"></a>**A page can be acted on.** `open_page(page) -> Result<Box<dyn OpenPage>>` shows a page and lets the command go on while it is up (`S835`). Its default refuses, as `page` does. Dropping the handle closes the page.
  - **Actions are data.** A `PageAction` is an `id`, a label, and optionally a `PageKey` (`Enter`, a letter, or a letter with `Ctrl`). `Browser::actions` are those of the page and `BrowserRow::actions` those of a row. The surface teaches the keys, lists all actions under `Ctrl+K`, and keeps `j`, `k`, `g`, `/`, `Ctrl+C`, and `Ctrl+K` for itself.
  - **An action can wait until it was read.** With `read_first`, its key goes on reading while the end of the row's text was not on screen, says so, and leaves the action out of `Ctrl+K`. It is for a yes to words that somebody else wrote.
  - **An action can be for its key alone.** With `key_only`, and with `read_first`, a [click](surfaces.md#mouse) on the action's word or row does nothing, and one in the `Ctrl+K` list only marks it. It is for what lets something in or run, such as installing.
  - **`next()` gives one `PageAct` at a time**, the action's id and the ids of the rows it is done to, and `None` once the page is closed. The page takes no other act until the command asks for the next. A wait that is dropped loses nothing, so a command can wait for something else beside it.
  - **`ask(PageQuestion)`** asks on the page: a small list beside the row without a title, a box with one, and a full step with a `path`. It has a field, choices, or both. An answer is refused by asking again with `error`. A `PagePreview` says under the field what the typed text comes to. A field with `lines` is a text of several lines: the surface opens it in the owner's editor, and answers with what they saved. The answer is `None` when the person went back.
  - **A question can hold a code and wait for something.** `code` is copied as it is shown, `waits` is a line for what goes on meanwhile, and a choice with `opens`
    opens its `https` address and leaves the question up. The command races the question with what it waits for. `Page::to_ask_on` is a page that shows
    nothing but its questions.
  - **`show(page)`** puts the page there anew. A row is the same one when its `id` is, so the person keeps their place, their search, and what they have open. A `start` other than 0 moves them. `say(text)` puts one line on the page.
  - **A page with actions does not count as work done.** A line held behind the command goes on only once the command calls `done()`, unless nothing can be done on its page.
- **A command names the session to show.** `switch_to(SwitchTo) -> Result<Switched>` takes `Stored(StoredSession { id })`, a stored session's id or unambiguous prefix, `New(NewSession { cwd, worktree })`, or `Aside(AsideSession { session, task })`, which starts one in the background and leaves the surface where it is, so it needs no handle and works when the sessions live in another process. The surface opens the session before it answers, which is how a command reports `Error::Locked`, says the warnings it was opened with, and returns its `id` and `cwd`. It shows the session once the command returns, carrying what the command printed, and closes the one it replaces, or leaves it to go on when that has a process of its own. A command cannot be cancelled while its session is being opened, since the manager may be creating a worktree. Cancelled after, it leaves the surface showing that session rather than closing it over a worktree. A session replaced by a second `switch_to`, or opened as the surface leaves, is put away the same way. These types and `WorktreeChoice` derive serde.
- **Context policy:** the host selects one registered `ContextPolicy` per session and threads it into the request-building point. The default is `identity` when no other policy is enabled. Policies compose by naming the policy they wrap with `ContextPolicy::wraps()`; the host selects the single outermost policy (the one no other registered policy wraps), and never uses `Manifest::priority`. `check_context_policies` rejects an empty or duplicate id, an identity wrap, a self-wrap, a wrap of an unknown policy, a cycle, and more than one outermost policy at load, naming both plugins. The SDK built-ins `core.edits` (`EditContextPolicy`) and `identity` stay valid wrap targets even when their plugin is disabled, so an auto-compaction policy that wraps `core.edits` still loads. There is no `context.policy` config key. The selected policy is installed at session start and for a child, and swapped on `/reload` with the rest of the session wiring. The edit-applying policy `core.edits` applies the committed `context.edit` records to the folded view ([protocols](protocols.md#fold-to-messages)).

## Session API

A frontend is handed a `FrontendHost`. `Sessions` is required; `SessionControl`,
`SessionSurfaces`, `ConfigAdmin`, `PluginAdmin`, `WorktreeAdmin`, `StorageAdmin`,
`ProviderAdmin`, and `UpdateAdmin` are each optional (`with_*` to add, an `Option` to read), and `FrontendServices` offers a
slash command the same set, so a consumer depends on no capability it does not
use.

**A frontend starts before the project is settled**
([ADR-0097](../adr/0097-draw-before-trust.md)). The host runs it on the user's own config, so that
it can be on screen at once, and does the rest when it calls `startup()`:

- **Call it once, when the frontend is up**, before opening a session or asking the host for anything
  else. A second call is refused, whatever became of the first.
- **It can take seconds** in a large project, so a frontend keeps drawing and reading keys beside it.
  A call that is dropped gives up its answer. When the frontend returns with one still running, the
  host waits only for what stops the processes a killed servo left, not for the project.
- **`Ask` has to be answered** with `answer_startup` before a session is opened.
- **An error is returned from `Frontend::run`.** The host then prints the problem and its hint, once
  the terminal is the person's again.
- **A frontend that never calls it** can open sessions, without the config of a project that is not
  trusted.

How the terminal does this is in [terminal opening](surfaces.md#terminal-opening).

```rust
#[async_trait]
pub trait Sessions: Send + Sync + 'static {
    async fn create(&self, opts: CreateOpts) -> Result<Opened>;
    async fn resume(&self, opts: ResumeOpts) -> Result<Opened>;
    async fn list(&self, filter: ListFilter) -> Result<Listing>;
    fn models(&self) -> Vec<String>;       // `provider/model`, for `/model`
    /// Copy a stored session up to a finished turn into a new stored session.
    /// The source is read without its lock; the fork is not opened.
    async fn fork(&self, opts: ForkOpts) -> Result<Forked>;
    /// What there is to choose before a fork, what is new in one, how one of its files
    /// differs, and bringing that into the source or putting it back (fork-worktrees.md).
    /// `seen` is `ForkChanges::seen` of what the person was shown.
    async fn fork_start(&self, opts: &ForkOpts) -> Result<ForkStart>;
    async fn fork_changes(&self, session: &SessionId) -> Result<ForkChanges>;
    async fn fork_file(&self, changes: &ForkChanges, file: usize) -> Result<FileDiff>;
    async fn fork_take(&self, session: &SessionId, seen: &str) -> Result<Taken>;
    async fn fork_untake(&self, session: &SessionId) -> Result<Taken>;
    /// Closing a handle that is already closed does nothing.
    async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()>;
    /// Take the surface away from a session nobody asked to end. Default: `close` it.
    async fn leave(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()>;
}

/// Optional lifecycle hooks; every method has a default.
#[async_trait]
pub trait SessionControl: Send + Sync + 'static {
    /// Settle what a session needs of the project, and say whether the person has to
    /// be asked something first. Default: `Ready(StartupAnswer::proceed())`.
    async fn startup(&self) -> Result<StartupStep>;
    /// Record the answer to that question, and reload what it changes. Default: proceed.
    async fn answer_startup(&self, accept: bool) -> Result<StartupAnswer>;
    /// Where a session created with `WorktreeChoice::Auto` belongs, asked once
    /// before its first prompt is sent: `Moved` is a replacement in a new
    /// worktree the frontend switches to and sends to. Defaults to `Kept`.
    async fn before_first_send(&self, session: &Arc<dyn SessionHandle>) -> Result<Placed>;
    /// The process holding a session open, by a lock probe that never waits.
    /// Defaults to `None`.
    async fn holder(&self, id: &SessionId) -> Result<Option<u32>>;
    async fn news(&self) -> Vec<String>;   // what sessions that no surface shows have to tell, since last asked
}

#[non_exhaustive]
pub enum StartupStep { Ask(StartupQuestion), Ready(StartupAnswer) }

#[non_exhaustive]
pub struct StartupQuestion { pub detail: String, pub question: String, pub choices: Vec<String> }

#[non_exhaustive]
pub struct StartupAnswer {
    pub proceed: bool,                     // whether a session may be opened
    pub warnings: Vec<Warning>,
    // What the project changes; `None` keeps what the frontend started with.
    pub commands: Option<Vec<Arc<SlashCommandEntry>>>,
    pub prompt_adornments: Option<Vec<Arc<dyn PromptAdornment>>>,
    pub statuses: Option<Vec<Arc<dyn StatusContribution>>>,
    pub dictations: Option<Vec<Arc<dyn Dictation>>>,
    pub presentation: Option<Presentation>,
}

/// What a surface reads back; every method has a default.
pub trait SessionSurfaces: Send + Sync + 'static {
    /// `session` loaded its plugins again. A host that keeps something of its own that
    /// depends on them looks at it again, beside the frontend's loop.
    fn reloaded(&self, session: &Arc<dyn SessionHandle>);
    /// The presentation settings of the workspace at `cwd`; switching to a
    /// session in another workspace applies that destination's config.
    fn presentation(&self, cwd: &Path) -> Presentation;
    /// The slash commands of the plugins an open session loaded; `/reload` and a
    /// switch install them, and `None` keeps the frontend's own.
    fn slash_commands(&self, session: &Arc<dyn SessionHandle>)
        -> Option<Vec<Arc<SlashCommandEntry>>>;
    /// The prompt adornments of the plugins an open session loaded; `None`
    /// leaves the frontend's adornments as they are.
    fn prompt_adornments(&self, session: &Arc<dyn SessionHandle>)
        -> Option<Vec<Arc<dyn PromptAdornment>>>;
    /// The live statuses of those plugins; `None` leaves them as they are.
    fn statuses(&self, session: &Arc<dyn SessionHandle>)
        -> Option<Vec<Arc<dyn StatusContribution>>>;
    /// The source of spoken text of those plugins; `None` leaves it as it is.
    fn dictations(&self, session: &Arc<dyn SessionHandle>)
        -> Option<Vec<Arc<dyn Dictation>>>;
    /// What looks after its pull requests, when one of those plugins does.
    fn auto_merge(&self, session: &Arc<dyn SessionHandle>) -> Option<Arc<dyn AutoMerge>>;
}

#[async_trait]
pub trait PluginAdmin: Send + Sync + 'static {
    async fn plugins(&self) -> Result<Vec<PluginListing>>;
    /// The same for one session, with the config of its folder and `needed`: why the
    /// session cannot do without a plugin. The default is `plugins`.
    async fn plugins_for_session(&self, session: &Arc<dyn SessionHandle>)
        -> Result<Vec<PluginListing>>;
    async fn set_plugin_enabled(&self, name: &str, enabled: bool) -> Result<PluginToggle>;
    async fn set_plugin_enabled_for_session(
        &self, session: &Arc<dyn SessionHandle>, name: &str, enabled: bool,
    ) -> Result<PluginToggle>;
    /// Change one plugin setting in the user's config or the trusted project's.
    /// The change reaches a session on its next reload.
    async fn edit_plugin_setting(&self, edit: &SettingEdit) -> Result<SettingEditReport>;
    /// The owner's Agent Plugins, or `None` where nobody may change them.
    fn packages(&self) -> Option<Arc<dyn PackageAdmin>>;
}

/// The owner's Agent Plugins. What is found is only shown until its `PackageOffer`
/// is installed, with the variables and the npm answer that the owner gave.
#[async_trait]
pub trait PackageAdmin: Send + Sync + 'static {
    async fn packages(&self) -> Result<Vec<PackageListing>>;
    async fn find_package(&self, source: &str, name: Option<&str>, cwd: &Path)
        -> Result<PackageFound>;
    async fn find_update(&self, name: &str, latest: bool) -> Result<PackageUpdate>;
    async fn change_package(&self, name: &str, setting: PackageSetting) -> Result<()>;
    async fn remove_package(&self, name: &str, saved: bool) -> Result<()>;
}

#[async_trait]
pub trait ThemeAdmin: Send + Sync + 'static {
    /// The themes a person can select (`F27`): the built-ins in order, then the
    /// user theme files by name, each with its path and why choosing it would fail.
    async fn themes(&self) -> Result<ThemeList>;
    /// The theme called `name`, read from its file when it is a user theme. An
    /// unknown name or a file that does not load is refused, never replaced by a default.
    async fn theme(&self, name: &str) -> Result<Theme>;
}

/// The user config file only (`F89`): every leaf, one key, or a write that
/// validates the whole candidate file first and says when a running servo
/// applies it.
#[async_trait]
pub trait ConfigAdmin: ThemeAdmin {
    async fn config_list(&self) -> Result<Vec<ConfigEntry>>;
    /// Every setting this build reads, sorted by key. The default refuses.
    async fn config_settings(&self, session: &Arc<dyn SessionHandle>)
        -> Result<Vec<ConfigSetting>>;
    async fn config_get(&self, key: &str) -> Result<Option<serde_json::Value>>;
    async fn config_set(&self, key: &str, value: &str) -> Result<ConfigChange>;  // value: JSON, else text
    async fn config_unset(&self, key: &str) -> Result<ConfigChange>;
    async fn config_set_for_session(
        &self, session: &Arc<dyn SessionHandle>, key: &str, value: &str,
    ) -> Result<ConfigChange>;
    async fn config_unset_for_session(
        &self, session: &Arc<dyn SessionHandle>, key: &str,
    ) -> Result<ConfigChange>;
}

pub struct ConfigSetting {
    pub key: String,
    pub about: String,                     // what an editor shows in the config file
    pub kind: ConfigSettingKind,           // Choice(values), Switch, Number, Text, Json
    pub default: Option<Value>,            // None when no one value says it
    pub set: Option<Value>,                // by the user config
    pub overridden: Option<ConfigOverridden>, // { value, source }: what wins over it here
    pub apply: ConfigApply,
}

#[async_trait]
pub trait WorktreeAdmin: Send + Sync + 'static {
    /// Remove a worktree Servo created. `force` deletes uncommitted work, and is
    /// passed only once a person has confirmed losing it.
    async fn remove_worktree(&self, path: &Path, force: bool) -> Result<WorktreeRemoved>;
}

#[async_trait]
pub trait StorageAdmin: Send + Sync + 'static {      // storage.md
    /// The total and the limit, what the total is made of, the ten largest sessions, and
    /// what the next cleanup removes in a sentence.
    async fn storage(&self) -> Result<StorageReport>;
    /// Trim what `request` names; its default is what the host does by itself. With
    /// `preview` nothing is removed, and a person sees that answer first.
    async fn trim(&self, request: TrimRequest) -> Result<TrimReport>;
    /// Keep a session and its agents from being trimmed, or stop; whether that changed anything.
    async fn keep(&self, session: &SessionId, kept: bool) -> Result<bool>;
}
#[async_trait]
pub trait UpdateAdmin: Send + Sync + 'static {       // distribution.md#update
    /// Newer { current, latest }, Current(why), or ByHand(what to run). Changes nothing.
    async fn check(&self) -> Result<UpdateCheck>;
    async fn install(&self, version: &str) -> Result<()>;
    /// Whether updates install themselves, and why they cannot here.
    async fn auto(&self) -> Result<AutoUpdates>;
    async fn set_auto(&self, on: bool) -> Result<()>;
}
#[async_trait]
pub trait ProviderAdmin: Send + Sync + 'static {     // provider-setup.md; no answer holds a key
    async fn providers(&self) -> Result<Vec<ConfiguredProvider>>;
    /// Whether no model is configured that a new session would ask.
    async fn needs_setup(&self) -> Result<bool>;
    /// The built-in providers, then those the public catalog knows.
    async fn choices(&self) -> Result<ProviderChoices>;
    /// Ask for the models, which also checks the key. Writes nothing.
    async fn check(&self, setup: &ProviderSetup) -> Result<ProviderChecked>;
    /// The config in one write, and the key to the keychain.
    async fn add(&self, setup: &ProviderSetup) -> Result<ProviderAdded>;
    async fn remove(&self, name: &str) -> Result<ProviderRemoved>;
    async fn test(&self, name: &str) -> Result<String>;
}

pub struct TrimRequest {
    pub kinds: Vec<String>,                // empty: what the settings list
    pub older_than_days: Option<u64>,      // whatever the settings say about age and size
    pub session: Option<SessionId>,        // this one and its agents, however recent
    pub preview: bool,
}

pub struct SettingEdit {
    pub plugin: String,                    // the plugin whose block changes
    pub path: Vec<String>,                 // keys below the plugin's block; never empty
    pub change: SettingChange,
    pub scope: ConfigScope,
    pub file: Option<PathBuf>,             // project scope: a project file the config reads; None is the root's `.servo.json`
}
pub enum SettingChange { Set(Value), Remove }   // removing an absent key is not an error
pub struct SettingEditReport { pub file: PathBuf, pub changed: bool }

pub struct ConfigEntry { pub key: String, pub value: serde_json::Value }  // key as typed
pub struct ConfigChange {
    pub key: String,
    pub config_path: Option<String>,
    pub changed: bool,                     // false: the file already held that state
    pub apply: ConfigApply,
}
pub enum ConfigApply { Reload, NextSession, Restart }  // "after /reload", "next session", "restart"

pub struct Presentation {
    pub commands: CommandLevel,            // how much of a command the surface shows
    pub transcript: TranscriptVerbosity,   // full or condensed working
    pub submit_while_running: SubmitWhileRunning, // what a line sent mid-turn does by default
    pub editing_mode: EditingMode,         // default or vim editing of the prompt field
    pub diff_tint: bool,                   // whether /diff fills changed lines
    pub notifications: Notifications,      // what the person is told while they look elsewhere, and how
}

pub struct Opened {
    pub session: Arc<dyn SessionHandle>,
    pub warnings: Vec<Warning>,            // startup warnings, for the surface to show
}

pub struct Listing {
    pub entries: Vec<SessionMeta>,          // newest activity first, after the limit
    pub warnings: Vec<Warning>,             // stored sessions the walk had to leave out
    pub unsaved: Vec<SessionMeta>,          // of runs deleted when they end: not shown, but in their directories
}

pub struct CreateOpts {
    pub cwd: Option<PathBuf>,
    pub model: Option<String>,
    pub worktree: WorktreeChoice,          // Auto unless asked otherwise
    pub unsaved: bool,                     // deleted when the run ends, with its agents' sessions
    pub open: OpenOptions,                 // `interactive()` unless asked otherwise
}
/// How a session is opened. `interactive()` (the default) has a person who answers;
/// `headless()` clears `asks` and `owner_questions`. A session moved into a
/// worktree is replaced by one opened with the same options.
pub struct OpenOptions {
    pub asks: bool,                        // a person approves tool calls
    pub owner_questions: bool,             // a command may ask the owner
    pub approval: Option<ApprovalPolicy>,  // over `permissions.approval.headless`
    pub params: serde_json::Map<String, Value>, // provider request parameters
    pub effort: Option<ReasoningEffort>,
    pub attachments: Vec<Attachment>,      // a kind the model does not take is refused before a session is stored
    pub limits: SpendLimits,               // what this run may spend, agents included
    pub output_schema: Option<Map<String, Value>>, // what the answer has to fit
    pub forward: Option<Arc<dyn EventSink>>, // receives events besides the log
}
/// `Auto` follows `worktree.auto` on the first prompt; `Off` stays in `cwd`;
/// `New` creates a worktree branched from `cwd` now, named or random.
pub enum WorktreeChoice { Auto, Off, New(Option<String>) }
pub enum Placed {
    Kept { note: Option<String> },        // why the session stays where it is
    Moved { opened: Opened, note: String },
}
pub struct WorktreeRemoved {
    pub path: PathBuf,
    pub branch: Option<String>,           // the branch the worktree had checked out
    pub branch_deleted: bool,
    pub kept_because: Option<String>,     // why the branch stayed, when it did
}
pub enum ResumeTarget { Latest, Id(String) }   // Id accepts a unique prefix
/// `cwd` is the directory the target is resolved in: `Latest` is the newest
/// session a person started there, never a child a plugin started. `model` is applied before the stored provider is set up,
/// so a session whose provider was removed opens on the model named here instead of
/// failing.
pub struct ResumeOpts {
    pub target: ResumeTarget,
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub open: OpenOptions,
}
pub struct ListFilter { pub cwd: Option<PathBuf>, pub limit: Option<usize> }
pub struct ForkOpts { pub source: String, pub turn: Option<u32> }   // id or prefix; turn from 1, None = latest finished
pub struct Forked { pub id: SessionId, pub from: ForkedFrom, pub reason: TurnReason }

/// What a handle can say about its session.
#[async_trait]
pub trait SessionRef: Send + Sync {
    fn id(&self) -> SessionId;
    fn depth(&self) -> u8;                 // 0 is the session a person started
    /// The model the next turn asks, as `provider/model`; empty when unsayable.
    fn model(&self) -> String;
    /// The directory the session works in, even before its first turn commits
    /// `session.created`; `None` when unsayable.
    fn cwd(&self) -> Option<PathBuf>;
    /// The session's own directory in the store, when the handle can say; `None`
    /// for a stub or a handle that only reproduces a stored log. Default: `None`.
    fn dir(&self) -> Option<PathBuf>;
    /// The session's background processes, when the host runs any. Default: `None`.
    fn background(&self) -> Option<Arc<dyn BackgroundProcesses>>;
    /// `text` with secrets redacted. Default: unchanged.
    fn redact_text(&self, text: &str) -> String;
    /// Where `plugin` keeps this session's state, `<dir>/plugins/<plugin>`; not
    /// created. Provided: `dir()` joined with `PLUGIN_STATE_DIR` and the id.
    fn plugin_dir(&self, plugin: &str) -> Option<PathBuf>;
    /// Whether all of `plugin`'s hooks are still called in this session: a
    /// fail-open hook that faults turns only itself off, and the plugin is off
    /// as a whole when disabled. Answers `false` if the whole plugin is off or
    /// any hook of it is off. Default: `true`.
    fn hooks_active(&self, plugin: &str) -> bool;
    fn sandbox(&self) -> Option<SandboxPosture>;           // default: None
    /// How this session answers approval requests.
    fn approval_report(&self) -> Option<ApprovalReport>;   // default: None
    /// The reasoning effort the next turn asks for and the levels the model supports.
    fn reasoning(&self) -> ReasoningInfo;
    /// What a listing calls the session. Default: `None`.
    fn title(&self) -> Option<String>;
    /// Whether it is working and for how long, whether its ending is over, and how its
    /// last turn ended, without waiting. Default: idle, with nothing finished.
    fn activity(&self) -> Activity;
    /// Whether it is finished, empty, and used (detached-sessions.md, "What counts as
    /// running"), without waiting. Default: none of them.
    fn standing(&self) -> Standing;
}

/// What a command or hook runs on a session; nothing here drives it.
#[async_trait]
pub trait SessionOps: SessionRef {
    async fn fire_hook(&self, payload: HookPayload) -> HookOutcome;              // default: Continue
    async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome;   // default: declined
    /// Start a child, run `spec`'s task as its first turn, and report the answer.
    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned>;
    /// Whether the session has no write access to its project. Defaults to false.
    fn read_only(&self) -> bool;
    /// Whether an `allow` entry of the owner covers `argv` and spells out its command and
    /// first argument (permissions.md). Defaults to false.
    fn allowed_by_name(&self, argv: &[String]) -> bool;
    /// Commit a `session.renamed`; refused for a name that is empty or holds a control
    /// character, and for a session whose log has no `session.created` yet. Defaults
    /// to an error.
    async fn rename(&self, title: &str) -> Result<()>;
    /// Commit `fork.taken` or `fork.untaken` to the log of this session, a fork, for
    /// whoever moved the files. Defaults to an error.
    async fn record_take(&self, take: ForkTake) -> Result<()>;
    /// The messages an edit can name (each says whether it made tool calls), the last
    /// request's input tokens and how many edits that count includes
    /// (`measured_edits`), the model's context window, the edits so far, and
    /// `rejected_for_length`, set when the last request failed as over the window and
    /// cleared by the next reply (`S419`). Defaults to an error.
    async fn context(&self) -> Result<ContextInfo>;
    /// Commit a `context.edit`; refused when it names no held message or a summary
    /// has no text. Defaults to an error.
    async fn edit_context(&self, edit: ContextEdit) -> Result<()>;
    /// Keep a warning in the log as a `session.warning`, for what a person has to be
    /// able to look up later. Defaults to an error.
    async fn log_warning(&self, code: &str, warning: &Warning) -> Result<()>;
    /// The named messages as text a model can read. Defaults to an error.
    async fn context_text(&self, ids: &[MsgId]) -> Result<String>;
    /// One request to the summarizer role, with no tools and no session around it.
    /// SummarizerRequest { purpose, instructions, input } in, SummarizerReply { text,
    /// end, usage } out. Dropping the call abandons it. Defaults to an error.
    async fn ask_summarizer(&self, request: SummarizerRequest) -> Result<SummarizerReply>;
    /// A model outside the conversation that no project setting chooses.
    fn own_model(&self, choice: &OwnChoice) -> Result<Arc<dyn OwnModel>>;
    /// The project's other sessions, in short.
    fn past_sessions(&self) -> Result<Arc<dyn PastSessions>>;
    /// The files of the session's folder that finish `typed`, what follows an `@` as far
    /// as it goes. Completions { rows, reading } out; it never waits for the folder to be
    /// read, and `reading` says that it still is. A command's arguments are finished by
    /// `SlashCommand::completions`. Defaults to an error.
    async fn complete(&self, typed: &str) -> Result<Completions>;
}

/// What drives a session: a frontend, a slash command, or a plugin on its own child.
#[async_trait]
pub trait SessionDriver: SessionOps {
    /// One more turn on a session that was already started.
    async fn ask(&self, task: &str) -> Result<String>;
    /// Attached files are checked and kept before either answers, also when it queues.
    /// `expand` holds the byte ranges in which a person typed the name of a file or a
    /// skill; they are checked then too, and read when the turn starts.
    async fn send(&self, input: Input) -> Result<TurnId>;          // Input { text, attachments, front, expand, excerpts }
    async fn steer(&self, input: Input) -> Result<Delivery>;       // default: send, reported Queued
    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream>;
    /// The session at one moment (a page of the log, what is under way, what waits for
    /// an answer, the queue, and what was not sent) and every event after it. Defaults
    /// to an error.
    async fn watch(&self, from: WatchFrom) -> Result<Watched>;     // Newest(limit) | After(seq)
    /// The page that ends just before `before`. Defaults to an error.
    async fn history(&self, before: u64, limit: usize) -> Result<HistoryPage>;
    /// Take back a message that is still listed as waiting or unsent. Defaults to an error.
    async fn take_queued(&self, id: &QueueId) -> Result<Input>;
    /// Drop such a message. Defaults to an error.
    async fn drop_queued(&self, id: &QueueId) -> Result<()>;
    /// Send a message left unsent when the session was last open. Defaults to an error.
    async fn send_unsent(&self, id: &QueueId) -> Result<TurnId>;
    async fn snapshot(&self) -> Result<SessionSnapshot>;
    async fn interrupt(&self) -> Result<()>;
    async fn wait_idle(&self) -> Result<TurnOutcome>;
    async fn set_reasoning(&self, effort: Option<&str>) -> Result<ReasoningInfo>;
    async fn set_model(&self, spec: &str) -> Result<ModelInfo>;
    /// Set what the session and its agents may cost in all, in millionths of a US dollar, in
    /// place of the limit in the config. Defaults to an error.
    async fn set_budget(&self, cost_micros: Option<u64>) -> Result<()>;
    async fn reload(&self) -> Result<ReloadReport>;
    /// Have a config that was just changed apply, when the running work ends at the latest;
    /// its permissions from the next command. Defaults to an error.
    async fn apply_config(&self) -> Result<ConfigApplied>;
    /// An in-memory copy of the session as it has committed, for a question that must
    /// leave nothing behind (`/btw`). Defaults to an error.
    async fn ephemeral_fork(&self) -> Result<Arc<dyn SessionHandle>>;
    /// Run `command` for the person, outside any turn; returns its `shell_<n>` id once it
    /// has started. Refused while a turn runs. Defaults to an error.
    async fn run_shell(&self, command: &str) -> Result<CallId>;
    /// The prompt the next request carries, with the size of each contribution and of
    /// the tool schema. Read from what the session published; defaults to an error.
    async fn system_prompt(&self) -> Result<PromptReport>;
    /// The models of every configured provider, for `/model`. Answers from the kept lists;
    /// `refresh` asks every provider again (provider-setup.md).
    async fn models(&self, refresh: bool) -> Result<ModelOffers>;
    /// Every committed message with its size, its commands, and the records about it,
    /// each as the log's own line. Read from the committed events; defaults to an error.
    async fn inspect(&self) -> Result<Inspection>;

    // Command permissions: what decides them, and the answer to one pending question.
    async fn permissions(&self) -> Result<PermissionReport>;         // default: Invalid
    /// What would become of a line here, without running it. Defaults to an error.
    async fn check_permissions(&self, line: &str) -> Result<PermissionCheck>;
    async fn set_permission_mode(&self, mode: PermissionMode) -> Result<()>;
    async fn forget_permission(&self, pattern: Option<&str>) -> Result<usize>;
    async fn resolve_permission(&self, permission_id: &PermissionId,
                                answer: PermissionAnswer) -> Result<()>;
    /// Answer with `Always`, and `write` the entries only once this answer counts.
    async fn resolve_permission_always(&self, permission_id: &PermissionId,
                                       patterns: Vec<PermissionPattern>,
                                       write: BoxFuture<'static, Result<()>>) -> Result<()>;

    // Approvals and questions: the answer to one pending request or question.
    async fn resolve_approval(&self, approval_id: &ApprovalId,
                              decision: ApprovalDecision) -> Result<()>; // default: Invalid
    async fn resolve_question(&self, question_id: &QuestionId,
                              reply: QuestionReply) -> Result<()>; // default: Invalid
}

/// The full handle; every `SessionDriver` is one.
pub trait SessionHandle: SessionDriver {}
impl<T: SessionDriver + ?Sized> SessionHandle for T {}

#[non_exhaustive]  // serde; data only, built with ReloadReport::new(sha256, blob).with_plugins(..)
pub struct ReloadReport {
    pub system_prompt_sha256: Sha256Hex,
    pub system_prompt_blob: BlobRef,
    pub plugins: Vec<PluginRef>,
    pub slash_commands: Vec<String>,       // names; the live commands come from SessionSurfaces
    pub warnings: Vec<Warning>,            // each with the hint to resolve it
    pub attention: Vec<Warning>,           // the warnings to show even where the rest are not
}

#[non_exhaustive]  // serde, tag = "when", snake_case
pub enum ConfigApplied { Now(ReloadReport), AfterTurn }

#[non_exhaustive]  // serde, tag = "type", snake_case
pub enum StreamItem {
    Event {
        event: Box<Event>,
        // When the session queued it, in microseconds since the Unix epoch; omitted
        // when replayed. A wait that comes out negative is read as zero.
        queued_at_unix_us: Option<u64>,
    },
    Lagged { dropped: u64 },
}
pub type EventStream = BoxStream<'static, StreamItem>;
#[non_exhaustive]  // built with TurnOutcome::new(turn_id, reason, text).with_stopped_by(..), so a later field is not another break
pub struct TurnOutcome { pub turn_id: TurnId, pub reason: TurnReason, pub text: String, pub stopped_by: Option<StoppedBy> }
                    // stopped_by is the plugin that ended the turn and what it said; Some only when reason is Stopped
pub enum Delivery {
    Steered(TurnId),   // into the running turn, committed at its next round boundary
    Queued(TurnId),    // a turn of its own: the session was idle, or the turn had decided its last reply or was over
}
pub struct ModelInfo { pub provider: String, pub model: String, pub api: String }
pub struct ReasoningInfo { pub effort: Option<String>, pub supported: Vec<String> }

pub struct Spawned {
    pub session: Arc<dyn SessionHandle>,   // for follow-up turns
    pub reply: String,                     // the first turn's answer
}

pub struct ChildSpec {
    pub task: String,                      // the child's first turn
    pub system_prompt: Option<String>,     // replaces core.base; index still appended
    pub model: Option<String>,             // resolved the way `run -m` resolves it
    pub commands: CommandFilter,           // All | Only(Vec) | Except(Vec)
    pub cwd: Option<PathBuf>,              // default: the parent's; relative is against it
    pub max_depth: u8,                     // default 2; nested spawn beyond fails
}

```

- **The manager is one per process.** A frontend opens, resumes, lists, and closes sessions through it, and it is what makes "two sessions at once" two sessions rather than two harnesses. A frontend that wants to replace the session it is showing calls `close` on the old one after the new one is open, or `leave` when that one goes on without it, so a switch never leaves the owner with nothing.
- **`edit_plugin_setting` is how a surface changes a plugin's settings.** A plugin cannot write config itself: the host knows where each file is, which project is trusted, and how to edit a file without disturbing its comments. `/mcp add` and `/mcp rm` call it, and `servo mcp add` and `rm` call the core function it wraps. It reports the file written (or that would have been) and whether its content changed. `SettingEdit::keep_trust` renews a project's trust for exactly this change, only when the project was trusted as it was. It is for a change the person made and was shown. `approve_entry(plugin, name, definition)` lets a trusted project use one entry of a plugin's settings by the digest of its definition. A command that the model ran is refused both.
- **The manager keeps a closer, not a session.** A handle cannot end the session it names — that is what makes it safe to hand to a plugin — so `open` hands the manager the way to end it, keyed by the id the handle reports, and `close` is how a session ends. Closing one this manager did not open is an error rather than a silent success, and the same goes for a session that has already ended.
- **`models()` names what the config resolves, not a catalogue.** No part of the config holds a switchable-model table, so the list is the one `-m` would resolve, and `/model` takes a `provider/model` a person types, resolved by `set_model` the same way. A config that will not load leaves the list empty: the failure belongs to whoever asks for a session, not to a listing nobody asked to run.
- **A handle is the only way to drive a session, and `send`/`wait_idle` split the two halves of a turn.** `send` returns as soon as the turn has started: a send that opens the next turn waits for its `turn.started` to be recorded, so a surface that records something after awaiting it lands inside the turn. That start waits for `Provider::prepare` and the `user_message` hooks, so a surface that draws and reads keys polls the send beside them rather than awaiting it in place; a send while another turn runs queues and returns once the message is in the log, so a person can type ahead. A surface can paint the prompt it was given without waiting for a reply; `wait_idle` is the answer as one string and reports the turn that ended, including an interrupted or failed one. `subscribe` is the live view: events committed since `since`, then everything as it happens, so a surface that missed nothing gets no duplicate and one that was away learns how much it missed. A `Lagged` notice counts what the log could not give back, so a surface told it dropped nothing has dropped nothing. Every event carries the moment the session handed it to the stream, because a surface that measures arrival-to-render would otherwise time its own queue as if it were the session's; an event read back out of the log carries none, because a replay never waited anywhere.
- **`steer` is `send` for the turn that is running, and says which one it did (`F88`).** The input joins the running turn instead of waiting behind it: it is committed as a `user.message` with `steered: true` at the turn's next round boundary (before the first request, or after the results of every call of the reply before it, never between two of a reply's calls), so the model reads it on its next request and the turn does not restart. It passes the same redaction boundary and the `UserMessage` hook as any other input; a hook that `Stop`s a steered input ends the turn `stopped` with nothing committed for it, and a cancel that lands while the hooks run leaves the input as typed at the front of the inbox instead of committing it, so it runs as a turn of its own with every hook. `Delivery::Steered` names the running turn. Once that turn has decided its last reply (a reply with no calls, with nothing already waiting) or is over, or when the session is idle, there is nothing to steer and the input is queued as a turn of its own and reported `Delivery::Queued`; one accepted before that point keeps the turn going, so it is answered in the turn it was steered into. Input a turn ends without reading (interrupted, failed, or stopped) runs next as a turn of its own, ahead of turns queued behind it, rather than being lost. The default method sends and reports `Queued`, which is honest for a handle that cannot steer; a full handle refuses it with `Error::Reentrant` like `send` when the caller is running inside that session.
- **A closed session is over for everything watching it.** `close` waits for the teardown and returns its result, including a log that could not be finished; the turns queued behind the one that was running never run; `wait_idle` reports the session ended instead of the turn it ended on; and every `subscribe` stream ends. A stream that waited on events a finished session can no longer send would be a surface hanging on a session that is gone. Teardown stops foreground commands, fires plugin `SessionEnd` hooks, and then unconditionally stops every remaining live or unverified background job and re-reconciles unknown guards, so a disabled jobs plugin, reload, or timed-out hook cannot leave a job running ([ADR-0036](../adr/0036-session-owned-background-jobs.md)).
- **`interrupt` on an idle session is not an error.** A cancel key and a signal both land here without knowing what the session was doing, so it is a no-op rather than a race for the caller to lose.
- **`set_model` reads the same names `-m` does** and reports the resolved `provider/model/api`, because a switch may cross encoders and the transcript is Servo's own. Explicit reasoning levels are remembered per provider/model: a switch restores the target model's remembered level when it declares the level, drops a remembered level the target no longer declares, and otherwise falls back to the target model's configured default (or no control), committing `reasoning.changed` after `model.changed` whenever the effective override changes or a remembered level is dropped. A switch whose resulting effort the target provider cannot carry is refused.
- **Only a driven session answers approvals.** `approval_report` says whether a person is asked and what the headless policy is, and `resolve_approval` answers the request it names while the asking turn waits; a request that is not pending, already answered, or given `allow_once` with no narrow grant on offer is refused. The handle a hosted command receives has no `resolve_approval`, so a command cannot approve its own rerun.
- **Only a driven owner-capable session answers questions.** `resolve_question` resolves a pending `QuestionId` with `QuestionReply::Answered`, `QuestionReply::AnsweredChoices`, or `Declined` while the hosted command waits, on a plane separate from approvals: an approval decision never resolves a question, a question reply never approves anything, and unknown, stale, or wrong-surface IDs are refused. A hosted command's handle has no `resolve_question`, a child's handle keeps the default refusal, and a non-owner-capable driven handle refuses too; the SDK `testing` feature's `FakeSession` opts in (`answering_questions`). Each model `bash` call owns a `ModelQuestionHost` carrying its call ID, the shared `OwnerRequests` registry, the event emitter, a release handle that ends the call's deadline pause, and cancellation: it validates the request, redacts the question, title, and choices, validates again, commits `question.requested`, waits without a question timeout, commits `question.resolved` once with the outcome, validates an answer against the offer (non-blank free-form `Answered`; choice questions require `AnsweredChoices` with exactly one offered choice for single-select or one or more distinct offered choices for multi-select, optional non-blank context, and context alone where the request takes `own_words`), and records the answer and context in no event or snapshot (`QuestionRecord` holds the redacted question, title, choices, `multiple`, and outcome only). The answer and context reach the model only as the command's ordinary output; an interrupted turn cancels the question and kills the shell.
- **`reasoning` and `set_reasoning` mirror `set_model`.** `reasoning` reports the effort the next turn carries (the stored override or the model's configured default, absent for no control) and the supported levels with who lists them. `set_reasoning(Some(level))` parses the level, refuses one a source rules out or the encoder does not accept, and remembers it for the current provider/model; `set_reasoning(None)` clears the override and forgets that model's level. A change applies between turns and commits `reasoning.changed` after validation — before the first turn it updates the pending session identity instead — and selecting a level never changes the transcript. Both methods are defaulted: a log-stub or test handle reports an empty `ReasoningInfo` and refuses `set_reasoning` with `Invalid` ("this session handle cannot change reasoning effort").
- **`context` and `edit_context` read and change what the model is shown.** The session that owns the transcript is blocked on the command that is running, so it cannot be asked: it publishes the messages an edit can name (id, `user` or `assistant`, and the bytes the message, the results of its calls, and its reasoning add, the reasoning counted only in the shape the model's endpoint is sent it back in, [`capabilities.reasoning.echo`](config.md) or the API's own thinking blocks, and so not at all where it is not), the input tokens the last reply reported, and the model's limit into a cell its handle shares, and refreshes it before each call runs and when a turn ends. The handle a command runs with and the handle a frontend drives (which delegates to it) implement both; a child's handle does not, and answers with the default error. `context` adds the edits the log holds. `edit_context` checks the edit against what the session published, commits `context.edit`, and reports a log that could not take it; the next request carries an accepted edit. The input tokens are known only after a reply has landed: a resumed session reports none until its first reply.
- **`run_shell` runs a command for the person, and only a driven handle does it ([ADR-0030](../adr/0030-person-run-shell-commands.md)).** It goes through the session's executor like a `bash` call, outside any turn, commits `shell.started` before it returns and `shell.finished` when the command ends, and broadcasts `shell.output` between. It is refused while a turn is running or queued or another command is running, counts as busy until it ends (so `wait_idle` covers it and `reload` is refused), is stopped by `interrupt` or by ending the session, and queues a `send` made meanwhile behind it. The handle a hosted command receives has no `run_shell`, a child's keeps the default refusal, and the driven handle refuses a caller running inside the session with `Error::Reentrant`, so nothing the model started can reach it. An empty command is `Error::Invalid`. The model reads the result at its next turn as one user message ([protocols](protocols.md#fold-to-messages)).
- **`rename` names the session without driving it.** It commits a `session.renamed` through the handle the session hosts, as `edit_context` commits an edit, so it does not wait for the turn that is running and works while one runs. The name crosses the session's redaction boundary like a message does, then is trimmed and cut to the title length; an empty name or one with a control character is refused, and so is a session that has not started, because its first record would be a rename ahead of `session.created`. A child's handle answers with the default error.
- **`system_prompt` reports the prompt the session runs with (`S71`).** The session publishes a `PromptReport` into the cell its hosted handle shares with `context`: when the cell is shared at start, when a reload rebuilds the prompt, and when tools are turned off, because the session cannot be asked while a turn runs. It carries the text the next request sends as its system message, redacted with the values the boundary knows when it is published (a value it learns later is redacted from a request when it is sent, and not from the report until the next publication), one `PromptSize` per contribution in render order (`core.index` is the command index) and per tool definition, the total and base token estimates, the base's budget, the warn limit, the budget warning, and the hint for resolving it. Contribution sizes are as rendered, before redaction rewrote the whole. Its `sections` (`S692`) give each contribution's block as a `PromptSection` of `id` and byte range in that redacted text, and are empty when a redacted match straddled two blocks, and for a `--fork` agent, which sends its parent's prompt byte for byte. A hook that rewrites one request's prompt changes that request and not the report; `inspect request` shows what was sent. A handle that never published one, such as a child before its first share, answers with an error.
- **`inspect` reports the session as the log stores it (`S331`).** It is built from the fanout's committed events, so it answers while a turn runs and after a resume, and lists the messages the fold holds: `id`, `user` or `assistant` role, the size `context` reports (one shared rule, `fold::sized`, counts a tool result into the assistant message that made the call) and its token estimate, the `seq` and type of the record that wrote it, the `command` of each call that ran (a vetoed call ran nothing), and every record about it in log order: its own, each call's `tool.started`/`tool.finished`/`tool.vetoed`, the `command.invoked`/`command.finished` those calls hosted, their `approval.requested`/`approval.resolved`, and each `context.edit` naming it, once. Each record's `json` is the line `events.jsonl` holds, read without the writer lock through the store's no-follow open and returned whole, because a record re-serialized from a parse can lose a field a later build wrote. A torn tail is not a record and not damage; a complete line that is not a record is damage. A record whose line is absent has `json: None` and the surface says so. `unread` says once what is wrong with the log, and never fails the list: it could not be read, it is gone, the session keeps none, or some of its lines are not records (named by number, the first five). The fanout learns where its log is from the session that owns it (`Fanout::set_log`); one with none, as in tests, reads nothing and says so. The whole log is read for each call, which is the ceiling: an index of record offsets is the upgrade if a view is opened often enough to matter. It does not edit anything.
- **`context_text` reads messages as text.** `context_text(ids)` renders the named messages in transcript order as `[<id> <role>]` blocks, with an assistant message followed by `called <tool>: <arguments>` and `result: <output>` lines, each piece over 4000 characters cut to its first and last 2000 with a line saying how many bytes went, because a command says how it went at its end; an id the session does not hold is refused. The session publishes a copy of its transcript, extended by what it appended, into the same cell as the sizes, so a plugin that summarizes reads it without asking the session.
- **`ChildSpec` can ask a model role.** `model_role` is `Default` or `Summarizer`; with no `model` named, the child runs on the role's model from its own config (`model.summarizer`, which falls back to the default role). A role on a provider other than the child's own is prepared without the default-only `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` overrides, so it keeps its provider's endpoint and key source, the way `Config::endpoint_for_role` resolves it, and the parent's log records a role other than the default in `child.spawned{spec}`.
- **`reload` is explicit and all-or-nothing (`S131`).** A host `SessionRefresher`, told whether somebody asked or a config changed (`Registering`), re-reads config/environment and builds a fresh `PluginSet`, re-rendered prompt, hooks, command table, slash commands, live statuses, provider, executor, and context policy while keeping the session's current model/provider selector, and adopts the session's existing background service so live jobs keep their existing guards while later spawns use the refreshed executor, environment, and grace settings; a reload also fires plugin `SessionStart`/`SessionEnd` pairs for added or removed hooks, which for the jobs plugin means bookkeeping only, never stopping live jobs. The stored reasoning effort override is kept while the refreshed model declares it, otherwise the same `session.reloaded` record clears it (`reasoning_effort_cleared`), so the reload and the withdrawal are one write; a refreshed provider that cannot carry the resulting level refuses the reload. The refresh is refused while a turn or hosted command is active. Before anything swaps, prompt bytes are stored, replacement shims are prepared, and (for a started session) `session.reloaded{system_prompt_sha256, system_prompt_blob, plugins, api, executor, reasoning_effort_cleared?}` is committed; a failure at any step rolls back prepared commands and leaves the old prompt, plugins, hooks, commands, provider, executor, and policy untouched. Only after the commit does it call what the plugins gave to `Registry::on_used`. The active frontend stays. `ReloadReport` is data only, so after `/reload`, as on a session switch, it reads the live slash commands, prompt adornments, and statuses from `SessionSurfaces` and keeps what it has for any the host cannot report; `FrontendServices::replace_slash_commands` installs the rebuilt list for later input while a running command keeps its own `Arc`, and `replace_prompt_adornments` and `replace_statuses` replace the other two. A newly created dispatcher is bound and shimmed during preparation but accepts only after the commit; a failed commit removes its socket and shims. Command admission, on an existing dispatcher or a new one, opens last, once the new redaction boundary and what children inherit are installed. `ReloadReport::warnings` carries what a start on the reloaded config would have warned about (plugin warnings, the prompt budget, shadowed command names, an ignored `extra_body.reasoning_effort`) and what the reload changed under the session: a cleared effort level, and a changed sandbox executor or network policy, naming old and new as the executors report them. They are report only: a warning never refuses a reload.
- **`apply_config` is what a screen calls after it changed config (`S830`).** The person does not run `/reload`. An idle session reloads before it returns, with `ConfigApplied::Now(ReloadReport)`. A busy one answers `AfterTurn` and reloads when its work ends, before the next message is read, once however many changes there were. What config says about permissions does not wait: the host's `SessionRefresher::permissions` reads it again, and the next command of the running turn is decided by it. A child follows its parent's. A config that does not load is refused at once where that shows, and nothing changes. A reload that fails after the turn has nobody to tell, so it leaves the session as it was and logs `session.warning` with code `config_not_applied`. `/reload` itself is still refused during a turn. A command and a hook cannot call it: it belongs to `SessionDriver`. Slash commands rebuilt this way reach every client with the next `state`, because the session host compares the entries with the ones it told last.
- **`dir` and `plugin_dir` name where a session keeps its files.** `dir()` is the session's own directory in the store, and `plugin_dir(plugin)` is `<dir>/plugins/<plugin>`, the same path `SessionCtx::plugin_dir()` gives a hook. Both are defaults that answer `None` (a handle that only reproduces a stored log, or a test stub), and the host overrides `dir()` on the handle a frontend drives, the handle a command runs with, and a child's handle, so a spawned child's handle names the **child's own** directory and never its parent's. Neither creates anything. A session's directory holds the log and the host's files, so a plugin never writes at its top level.
- **`hooks_active` says whether a plugin's hooks still run.** A fail-open hook that faults turns off only itself for the rest of the session (and a reload keeps that), while its plugin's other hooks and any fail-closed hooks stay active. The host answers `true` only while every hook the plugin registered is active, so a slash command that works through its plugin's hooks, such as one that leaves a note for a hook to deliver, asks first and refuses when any hook has been turned off or the plugin itself is off. The default answers `true`, as a handle with no hooks of its own does. The host answers from the session's shared fault set, which it gives to the frontend's, a command's, and a child's handles, so a fault that happens after the handle was made is still seen.
- **A child is an ordinary session.** It gets its own directory beside the parent's, its own log, its own provider connection, and its own `bin/` with a dispatcher token of its own; the store records `parent_id` and `depth` in its meta, and the parent's log records `child.spawned{child_id, kind, spec}`. Nothing about a child is special-cased in the loop, so resuming it, listing it, and reading its log work the way they do for the session a person started.
- **`spawn` runs the task it was given.** A plugin asking a child for work almost always wants the answer to it, so `spawn` does not return until that first turn is over and hands back both the reply and a handle for later turns (`ask`). The turns of one child are serialized by the task that owns it, so two handles asking at once queue rather than interleave.
- **A command and a hook cannot drive the session they run inside ([ADR-0052](../adr/0052-sdk-contract-shape.md)).** A turn of that session is what is waiting for them, so their handle is `Arc<dyn SessionOps>`: `ask`, `send`, `steer`, `ephemeral_fork`, and the other driving calls are `SessionDriver`'s, and calling one does not compile. A slash command acts for the person at the frontend and keeps the full `SessionHandle`, as does `Spawned.session`. A full handle still refuses with `Error::Reentrant` instead of deadlocking, and the refusal follows the session rather than the handle: a plugin that kept the handle on a child it started, and whose command then runs inside that child, is asking the session it is already in, so that ask is refused the same way. The dispatcher puts the id of the session it hosts in scope for the command's task, which is what the handle compares against. `spawn` works either way, because a child is a different session.
- **Depth is checked before the child is built**, against `max_depth` and the parent's own recorded depth, so a save/reload cannot start a child deeper than the limit allows. A refused spawn logs nothing and builds nothing. `depth` is one byte, so 255 is the deepest session there is and it starts no child whatever `max_depth` says.
- **A child ends when the last handle on it drops, and before the frontend exits.** Either way `session_end` runs, so a plugin that wrote a file at `session_start` cleans it up. The frontend shuts its children down on the way out, between turns: a turn a child was asked for is answered before its session ends, and a handle a plugin still holds then names a session that is over.
- **The index lists what the socket hosts**, so a child cannot run commands it cannot see, and is never told about one it cannot run. The lines are rendered from the child's effective set — its own filter intersected with its parent's — not from the filter alone, and the same set is what the dispatcher installs. `system_prompt` replaces only `core.base`: the index of what the child was actually given still renders.
- **A resumed child comes back the way it was spawned.** Nothing is stored on the child; both the command set and the base prompt are read from the parent's `child.spawned{spec}`, which the parent commits before the child's opening turn, so a resume after the parent is gone still works: the parent's log outlives the run that wrote it. That commit comes before the child's own `session.created`, which the child writes with its first turn, so a run that dies in between leaves a directory that holds no session: it is neither listed nor resumable, a resume of the parent finds it by `child.spawned`, skips it, and leaves the directory as it was. `system_prompt` is logged with the rest of the spec (redacted by the host boundary) for this reason, and a resume renders it in place of `core.base` as the spawn did. The set is read from `spec.granted`, the names the child actually came up with, because a spawn grants its filter intersected with what the session above hosts and what a session hosts depends on its own workspace config: rebuilding from the filter instead would give an `All` child back the commands its spawner's workspace did not load. The lineage is walked to its root and every spawn's answer is applied from the top down, because reading only the nearest one would restore what a session asked for rather than what it was given, and an `All` grandchild would regain what an `Only` parent withheld; a log written before grants were recorded is answered with its filter. Each ancestor's log is read without its lock, so a child resumes on its own while its parent is still running. The result is filtered against this run's config, so a command nobody loads any more is not resurrected. When the lineage cannot be read — an ancestor's log is gone, one of them never recorded the spawn, or a `spec` names neither a grant nor a filter the build understands — the resume refuses instead of widening: the child is offered no command rather than the ones its parent deliberately left out.
- **A filter narrows; it never grants.** The child's commands are the ones its own config loads, intersected with the set the spawning session hosts, so a child given `Only(["delegate"])` cannot start an `All` grandchild that regains what it was not given. The request carries the parent's set for this reason: the child cannot ask its parent anything while the parent's turn is waiting on it.
- **A child can be started without tools, and `spawn` says how the reply ended.** `ChildSpec::without_tools` offers the child no tool and refuses any call it makes anyway with a result that says tools are disabled; it is recorded in `child.spawned{spec}` as `tools: false` and kept by a resume. A request that carries no tools records the empty list as its `tools_blob`, so a replay sends the same bytes. `Spawned::end` is `Complete`, `Truncated` (the last reply stopped at the output token limit), `Refused` (the last reply ended as `refusal` or `content_filter`, so its text is what was said instead of an answer), or `Interrupted` (the turn was interrupted, stopped, or failed after a partial reply); the text is returned either way and the caller decides. A caller that forwards a reply to a person or a parent agent passes it on whatever the ending; one that acts on it as the answer takes only `Complete`. Dropping the `spawn` future before the opening turn answers (a hook that timed out, an interrupted turn) interrupts that turn, so an abandoned child does not run on.
- **A child that names no model runs on its parent's.** The parent's resolved `provider/model` travels with the request and is read the way `-m` is, so a session started with `-m` can delegate without a configured default. `ChildSpec::model` outranks it, and an error about it names the parent rather than a flag the child never got.
- **A child inherits its parent's known secrets.** The parent's redaction boundary travels with the request and links the child's boundary into the same redaction family before its prompt is stored, so the child scrubs a credential the parent already resolved without reading the keychain again. Values either side resolves or withholds later are visible to both, and the host's child handle returns the live boundary, so a grandchild started through it inherits them too. A child whose own plugin set has no redactor takes the parent's.
- **A child uses its own reasoning profile and never inherits its parent's effort.** `ChildSpec` has no effort field: a child resolves its own model profile and configured default, and a change to the parent's effort does not propagate to it. A handle for the session a command runs inside reports that session's effort but refuses `set_reasoning` as reentrant, and a child's own handle reports the child's effort while refusing `set_reasoning` because a child has no surface to drive.
- **`ChildSpec::cwd` is resolved against the parent's directory before any config is read.** A child at `../../outside` is outside: the project layers are discovered from the resolved path, so a child that has left a repository does not load its `.servo.json`. Resolution is lexical except that a `..` after a symlink names the target's parent, which is the one case only the filesystem can answer. The directory is recorded in the child's session and read back as text, so one that is not valid UTF-8 is refused rather than replaced with a path that names nothing.
- **A child's `session_end` reason is the last turn's.** A failed turn, or a cancelled one, ends the child with `EndReason::Error` or `EndReason::Interrupted`; only a child whose work finished is reported `Completed`, so a cleanup hook is not told failed work succeeded.
- **The parent's interrupt reaches the child turn it is waiting on, at every level.** It does so along one chain, and the chain does not depend on the shim dying. When the call's turn token is cancelled the dispatcher stops the hosted command the call is running, even if the shim ignores SIGINT; a command stopped that way drops the `spawn` or `ask` future it was awaiting; and dropping that future interrupts the child turn it started. A shim that does die on the SIGINT reaches the same drop by the older path: the dispatcher sees it hang up and aborts the command the same way. The child's driver cancels that turn's own token, never the one every later ask descends from, so a dropped `ask` leaves the child usable and the next `ask` runs as any other. A dropped `spawn` never hands a handle back, so its child ends with the interrupted opening turn instead. The turn is still awaited after the cancel, so the child's log closes it as interrupted and the child ends on that reason if it is the last; a turn that had already finished when its ask was dropped is logged as it ended (`Completed`, say) rather than as interrupted, because the driver tries the finished turn before the closed reply. An `ask` that is dropped while queued behind a running turn never starts: nothing is committed to the child's log for it. This is a rule of a child's handle: a top-level session's `ask` (`Driven::ask`) does not interrupt its turn when the future is dropped, the turn runs to its end and only the answer is discarded. The rule repeats per level because every child has its own dispatcher and its own turn token: the interrupt passes down the tree as each level's token is cancelled, and no level waits for the one below it to finish. The parent's turn does not wait for the child's interrupted turn: the child's own command is signalled right after the parent's and is bound by the same grace, so a surface's interrupt stops the whole tree within the time it gives one turn.
- **A resume of the session above settles the sessions below it, at every level.** A killed `servo` leaves each child's own commands running and its turn open, and a child is a session with its own `run/`, `reaped` file and lock, so nothing about it is in the parent's `run/`. The resume of the session that started them finds the children from its own log (`child.spawned` with `kind: child`; a fork is an independent session and is left alone) and walks down. It stops what each descendant left running, before anything that can fail, and records every group it stopped or could not confirm stopped in the resumed session's own log as `command.reaped` with the descendant's `session_id`, once, at any depth (a group that had already ended, `Gone`, records nothing). Each descendant's log is then closed, a turn left open ending with `turn.finished{interrupted}`, and its own groups recorded in it without a `session_id`, ancestor first and only once the log above has taken what was found, and the file that kept its verdicts is forgotten after that. A descendant is repaired, not resumed: it gets no `session.resumed`. A session another process holds is left to that process, said so on the screen, and counted as one whose work may still be running. A call is told about the sessions below it only when it was hosting a command, because nothing else can wait on a child: its result names the direct children that left anything, says whether their work was stopped, could not be confirmed stopped, or only had its turn closed, and reads as the weakest of those and of the call's own verdict when that verdict is a stop or an unconfirmed stop; the call's own `Ended` verdict and a missing verdict say nothing of the work below the shim, so they are set aside once a descendant has something to report. "Latest" never picks a session that has a parent, so a bare resume lands on the session that started the tree and settles it ([ADR-0027](../adr/0027-settle-descendants-on-resume.md)).
- `SERVO_SESSION_ID`, `SERVO_SOCKET`, and `SERVO_TOKEN` describe the session whose turn is running the `bash` call — the child's, when a child is the one running commands. They never name a child that some other session started. `SESSION` is that session's directory, and a shim reaches it the same way a command does: by inheriting it.
- **An ephemeral fork is a session that exists only in memory (`F55`, [ADR-0032](../adr/0032-btw-plugin-and-ephemeral-forks.md)).** `ephemeral_fork` builds one from the events the session has committed, cut at the last point where a new message can follow: the longest prefix in which no announced call, and no command a person is running, lacks its result, so a call still running and the reply that announced it are left out (an assistant message with unanswered calls is invalid on the wire). The cut works while a turn runs, which is when a question is wanted, and an open turn is closed in the fork's memory only. The session publishes what a fork needs (its prompt, provider, settings, context policy, redaction boundary, and whether its tools are disabled) into a cell its handle reads, the way it publishes its context and model, because mid-turn the actor serves only calls that need nothing from the session. The fork runs the same prompt, the same tool schema, the same model, parameters and effort, so its request is the session's next request plus one more user message and shares the provider's cached prefix. It keeps the schema and refuses every call the model makes anyway with the answer a tools-disabled session gives ("tools are disabled in this session; reply in text"): nothing runs, so it has no hooks, no commands, no dispatcher, no summarizer title, and an inert shell. Its events and blobs are in memory (a read of an existing blob falls through to the session's store, a write stays in memory), it inherits the session's redaction boundary so the request-time pass still runs, and it is started on an id nothing stores. It ends when the last handle on it drops, which cancels an answer still in flight, so a caller that holds the only handle inside a future cancels the work by dropping the future. A session with nothing committed refuses, and a child's handle answers with the default error. A fork's requests are not replayable, but [their counts](usage-records.md#side-questions-and-titles) are in the log of the session it was cut from, so usage and limits count them. Because it runs no hooks, the budgeting plugin does not stop them.

## Built-in plugins

This table includes planned contributions. `servo plugin ls` lists what the
current build actually links; the [roadmap](../ROADMAP.md) tracks delivery.

| Plugin id | Crate | Contributes |
|---|---|---|
| `core` (not disableable) | servo-agent-core | `chat_completions`, `messages`, `responses`, `generate_content`, and `interactions` providers, `LocalExecutorFactory` (`none` executor), `core.base` + `core.index` prompt, identity context view, `ask-user` command (owner-only; absent from headless and child sessions), [`image`](pictures.md) and [`wake`](wakes.md) commands |
| `tui` | servo-agent-tui | `tui` frontend (owner-capable, with the model question box), the slash commands that act on it (`/new`, `/sessions`, `/copy`, `/theme`, `/keybinds`, `/changelog`, `/help`, `/quit`), built-in `background-jobs` prompt adornment |
| `commands` | servo-agent-plugin-commands | The slash commands that act on a session (`/fork`, `/rename`, `/sessions keep`, `/storage`, `/model`, `/effort`, `/inspect`, `/plugin`, `/permissions`, `/sandbox`, `/config`, `/reload`), so a [session host](detached-sessions.md#slash-commands-move) can run them for any surface |
| `jobs` | servo-agent-plugin-jobs | `job` command, `/jobs`, `SessionStart`/`SessionEnd` bookkeeping, per-job metadata under `plugins/jobs/`; core owns the supervised process, guard, and log |
| `secrets` | servo-agent-plugin-secrets | OS keychain `SecretStore`, `Redactor`, `SessionStart`/`UserMessage`/`ModelRequest`/`ToolAfter` redaction hooks, `keychain` live status |
| `sandbox` | servo-agent-plugin-sandbox | Base sandbox plugin; `macos` executor (`sandbox-exec`), loopback egress broker, denial audit, denial detection, and per-spawn grants (`F36`) |
| `compaction` | servo-agent-plugin-compaction | `compaction` context policy, `/compact`, a `TurnStart` hook that compacts when `compaction.auto` is on, and a live `Compacting` status |
| `worktree` | servo-agent-plugin-worktree | `/worktree` and `/branch`; `TurnEnd`/`ToolBefore`/`SessionEnd` hooks that record [the files of each turn](fork-worktrees.md#turn-snapshots); the CLI calls its library to create worktrees and read branches |
| `checkpoints` | servo-agent-plugin-checkpoints | `ToolBefore`/`ToolAfter` snapshots, `TurnStart`/`TurnEnd`/`UserMessage`/`SessionEnd` hooks, `/undo`, and the turn and session views of `/diff` |
| `context_files` | servo-agent-plugin-context-files | Prompt contributions `context_files.files` and `context_files.rules`; `ModelRequest`/`ToolBefore`/`ToolAfter` hooks attaching nested context files and glob rules |
| `skills` | servo-agent-plugin-skills | `skill` command (installed only when a skill exists), the `skills.index` prompt block, and one yielding slash command per skill |
| `mcp` | servo-agent-plugin-mcp | `mcp-<server>` commands (one per configured server), session lifecycle hooks that start and stop the connections, `/mcp` slash command ([MCP client](mcp.md)) |
| `context` | servo-agent-plugin-context | `context` command (`usage`, `drop`, `summarize`, `pin`, `unpin`), `core.edits` context policy, a `ModelResponse` hook that notes a request refused for length, and the `ToolAfter` meter hook |
| `agents` | servo-agent-plugin-agents | `agent`, `/agents`, and agent definitions ([subagents](subagents.md)) |
| `copilot` | servo-agent-plugin-copilot | The `copilot` provider factory: Copilot's models and Copilot Fusion through GitHub's own program ([GitHub Copilot](copilot.md)) |
| `btw` | servo-agent-plugin-btw | `/btw` slash command: a question asked of an ephemeral fork and shown in an aside |
| `voice` (Cargo feature `voice`, on by default) | servo-agent-plugin-voice | `/voice`, the `voice` dictation source, and a `model` status ([voice input](voice.md)) |
| `budgeting` | servo-agent-plugin-budgeting | `ModelResponse` reply recorder always, plus `TurnStart`/`ModelRequest` gates, which stop nothing while no limit is set, because one can come with a reload, from a session above, or from an app (`SessionDriver::set_budget`); the gates judge requests, tokens, and cost from the account the host keeps for the tree (`SessionCtx::spending`), and `Registry::limit_spending` tells the host what the config sets; none touches a tool result or the transcript, so the model is never told its budget. A public `usage` module (`Query`, `Scope`, `SessionSource`, `Day`, `report`, `Tally`, and the `Report`/`Row`/`Figures` types with typed accessors they return, rendered as text or JSON) that `servo usage` calls with the stored sessions' log paths and the configured `PriceTable` (the catalog included); `Query::cache_visible` is false for a bash tool call, which strips the cache counts from every request before it is tallied, so the report shows none and prices all input at the input rate; it reads the logs through the same reader the budget is rebuilt with and depends on nothing but the SDK |
| `hooks` | servo-agent-plugin-hooks | Configured command and HTTP user handlers at the lifecycle events (`F51`, [ADR-0040](../adr/0040-user-hooks-and-mcp-elicitation.md)); records `hook.completed` for each invocation |
| `reviewer` | servo-agent-plugin-reviewer | The questions and the verdict of the `auto` permission mode ([auto permissions](auto-permissions.md)) |
| `canvas` | servo-agent-plugin-canvas | The `browser` command, in a session that an app offered a browser to. It passes each line to that app ([browser canvas](browser.md#how-it-is-held-to-this)). The `canvas` command, in a session that an app shows [canvases](canvases.md) of: the pages that the model writes, which it keeps, and those of plugins. Planned (`F68`): the sites that a page may reach |
| `acp` | servo-agent-plugin-acp | `servo acp`: Servo in an editor, through the Agent Client Protocol. It registers nothing in a session, and the CLI starts it ([editors](editors.md)) |
| `auto_merge` | servo-agent-plugin-auto-merge | `/auto-merge`, the `auto-merge` command of the model, and what follows a pull request until it is merged ([auto-merge](auto-merge.md)) |
| `goals` | servo-agent-plugin-goals | `/goal`, the `goal` command of the model, and the turns that keep a session working until the goal is met ([goals](goals.md)) |
| `plan` | servo-agent-plugin-plan | `/plan`, the `plan` command of the model, plan mode, and the tasks of an approved plan ([plans](plans.md)) |
| `automations` | servo-agent-plugin-automations | `automation` command (`propose`, `enable`, `ls`, `show`) and `/automation`, for tasks that start without the owner ([automations](automations.md)) |
| `search` | servo-agent-plugin-search | `search` command: pages of the web through a service that the owner chose, asked for in the first search ([web search](web-search.md)) |
| `reflection` | servo-agent-plugin-reflection | Reads finished sessions again in the background and changes memories by them, `/reflect`, `/reflect here`, and `/reflect setup` ([reflection](reflection.md)) |
| `workflows` | servo-agent-plugin-workflows | `workflow` command, `/workflows`, `servo workflow`, and the runs of a `WORKFLOW.md` ([workflows](workflows.md)) |
| `github` | servo-agent-plugin-github | A [name source](#other-contribution-traits) for `#` ([GitHub references](github.md)) |

### `job` command

```text
job start [--name N] [--wake | --exclude] [--port N]... -- <command…>    start in background (via executor, exact argv, merged output to jobs/<id>.log); prints job id
job list [--only agents|commands]     id, name, status, kind, age, log size, truncated/unverified notes
job logs <id> [--tail N] [--from BYTE] print output; --from supports incremental reads
job kill <id>                         SIGTERM group, configured grace, then SIGKILL; stops an agent as `agent stop` does
```

`job start --port N`, up to 4 times, lets the job listen on that port of this computer once the owner allowed it
([executors](executors.md#listening-on-this-computer)). It is model-only (a script cannot use it), and a command refused for listening
gets the hint to start it this way.

Waiting for a job is a command of core, [`wake`](wakes.md), which `job start --wake` arms as the job starts. `--exclude`
[keeps a job out](wakes.md#which-jobs-a-wake-covers) of a wake for all or for any.

- The host background service, not the plugin, spawns through the session's selected
  executor after awaiting its prepare hook, with the session environment and
  `grant: None`, and keeps the guard at `<session>/jobs/run/<id>.guard` and the private
  log at `<session>/jobs/<id>.log`. The plugin keeps atomic per-job metadata under
  `<session>/plugins/jobs/<id>.json`.
- The background service hands out ids (`BackgroundProcesses::next_id`): the next plain
  decimal number after every job the session has had, processes and
  [agents](subagents.md#agents-and-jobs) alike, live or left as a log, a guard, or a
  record. `job start` rejects an empty
  command, a malformed command line, or a name that is empty or contains control
  characters with a usage error; an unknown job id or an ID/log/guard collision is an
  ordinary error. It prints only the job id.
- `job list` prints TSV rows (`id`, `name`, `status`, `kind`, `age`, `N bytes`) or
  `no background jobs`. A row ends with `excluded` or `wake armed` when that is so. An unnamed job shows `-`; a truncated or unverified job adds a
  note with the unverified reason. An agent's row has its label, its state, and the kind
  `agent`, and ends at its age, because it has no log. `job logs` refuses an agent and names
  `agent transcript`.
- `job logs` defaults to the last 200 lines; `--tail` and `--from` are mutually
  exclusive, and `--from` past the log's end is an error naming the requested and
  actual sizes. Displayed output has terminal escapes removed and session redaction
  applied. The log on disk was already redacted as it was written
  ([ADR-0057](../adr/0057-redact-job-logs-as-written.md)): it holds only what the
  pass released, or the command's own bytes when no redactor is installed.
- `job wake` is refused with exit `2` and names the [`wake`](wakes.md) line to run. `job kill` prints the job's ID and
  status, leaves a terminal job unchanged, and wakes nobody when the model runs it. The host service and SDK keep a
  blocking `wait` for callers that need one.
- Job logs are capped at `jobs.max_log_bytes` (default 50 MiB). Past the cap, output
  is discarded and the job is marked `truncated`.
- A stale `running` record whose guard remains with an unverified host process is
  reported with a warning and reason; a stale record with no guard is reconciled to
  `killed`. A resume reconciles guards under `jobs/run/` for the resumed session and
  its descendants alongside the foreground `run/` pass, and an unverified guard is kept
  and reported rather than claimed stopped.
- The plugin's `SessionEnd` hook stops the session's jobs and refreshes records; it
  runs only for a real session end, not a reload. After all plugin hooks, core
  unconditionally sweeps every remaining live or unverified job and re-reconciles
  unknown guards, so a disabled plugin, reload, or timed-out hook cannot leave a job
  running.
- Jobs run in the caller's cwd (`Invocation.cwd`). They inherit the session's
  environment policy without carrying approval grants or withheld credential variables.
- `/jobs` opens a [page to look through](../DESIGN.md#a-page-to-look-through) with the commands of the session,
  those that run first, each beside its state and the last six lines of its log. Enter opens the last 2,000 lines, which follow
  the log while the command runs, and `x` stops one after a question that starts on keeping it. The page is read
  again every second. Agents are not on it: they are on [`/agents`](subagents.md#the-owners-side).
  A surface with no pages gets the table of `list`.
- `/jobs` also supports `list`, `logs <id> [--tail N | --from BYTE]`, and `kill <id>`. `list` leaves agents out,
  and `kill` stops one by its number. It reads the same plugin records, refuses `start` with a hint to use
  `job start` through the model, prints `No background jobs` when empty, and renders a
  Markdown table (`ID`, `Name`, `Status`, `Age`, `Log`, `Notes`) with redaction and
  escaped pipes.

### `context` command

```text
context [usage]                         tokens used, the model's window, and every message by id
context drop <id>...                    leave messages out of what the model is shown
context summarize <id>... --text <t>    replace messages with one summary
context pin <id>...                     protect messages from a later drop or summarize
context unpin <id>...                   withdraw a pin
```

- A bare `context` is `usage`. `usage` prints `context: <used> of <limit> tokens (<n>%)` (or says that the window is not set, or that no reply has reported its usage), then one row per message: id, role, size in bytes, and `pinned` or `out of view`.
- Ids are the ones `usage` lists. A tool result has no id and is edited with the message that made its call, so an assistant message's size includes its results.
- A `drop` or `summarize` that names a pinned message is refused with the hint to unpin it, and commits nothing; so is a `drop` of the user message that opens the conversation, which some endpoints need and which no verb brings back; any other refusal is the session's (an id it does not hold, an empty summary). A malformed call exits 2 with the usage line; a refusal exits 1.
- `unpin` is the spelling `S239` left open.
- **`usage` shows the effective view.** A row says `pinned`, `out of view`, or `pinned, out of view` (a pin restores nothing, so a message dropped or summarized before it was pinned is both). After the rows it lists the committed edits in order, with the text of each summary: the last 20 edits, the first 8 ids of each, and the first 600 characters of a summary, with a note of what was cut. The summary text of an edit is redacted through the session's redaction boundary before it is committed.
- **The meter.** A `ToolAfter` hook, last in the chain, reads the last reply's `input_tokens` and the model's window from the session (`SessionCtx::info`), ignoring a reply that reports zero, and turns them into whole percent of the window; with no known window there is no percentage and the meter stays silent. It appends one line, `[context <percent>%]`, to a text result the first time the window reaches each 10% step from 50% up (50, 60, 70, and so on), showing the actual percentage reached, and leaves binary output alone. From 85% the line is a warning instead, `[context is at <percent>%, use the context command to drop or summarize old messages; try context --help]`, announced at 85%, 90%, and 100% under the same once-per-step rule. The first warning comes before automatic compaction starts at its default of 90%, so the model can choose what goes. Each step is announced once: the next result in the same step carries nothing, a jump over steps is announced once, and a fall to a lower step (or below 50%) re-arms the meter so the next climb is announced again. A reply that arrives with no known window (a `/model` switch or `/reload` left it unknown) clears the reading and the announced steps, so a percentage worked out against another window is never reported and a window that returns is announced afresh. A `ModelResponse` hook notes a reply that followed a request the endpoint refused as too long, and the first text result after it carries `[the endpoint refused the last request as too long for the model, use the context command to drop or summarize old messages; try context --help]` in the percentage's place, leaving that step unannounced. The line is part of the result the model reads and the log records.
- The plugin takes no settings. It registers the `core.edits` policy and no other.

### `compaction` plugin

- **What it adds.** The `compaction` context policy (wrapping `core.edits` explicitly through `ContextPolicy::wraps`, so the host selects it without priority), the `/compact` slash command, a `TurnStart` hook that does nothing while automatic compaction is off, and a status that reads `Compacting` while summaries are waited for. It declares a 120s hook timeout. Settings: `auto` (default `false`), `auto_threshold_percent` (1 to 100, default `90`), and `strategy` (`per_message`, the default, or `full_window`); anything else, or a value out of range, stops the build naming the key.
- **The last turn stays.** It is the last user or developer message that opened a turn and what followed it: a message steered into a turn (`ContextEntry::steered`) sits inside it and does not start it, so steering never moves what is kept verbatim. Everything below is about the messages before it that are not pinned and not already dropped or summarized.
- **`per_message`** ([ADR-0066](../adr/0066-compaction-keeps-the-conversation.md)) splits them at every user and developer message, steered ones included. In each stretch it keeps the last assistant message when that made no tool calls, which is the reply the stretch ended with, and the rest is the work. A pinned message or an earlier summary inside the work splits it, because a summary is shown where the first message it replaces was, and one over both sides would put the later work first. Work under 2 KiB is left alone. Each stretch is one summarizer request holding the message the work followed and the reply that came after it, each for context only and only when the model is still shown it, and then the work. The summarizer is told to record what the reply leaves out, to go by the reply where the work does not show a result, and to say what the work showed where the two disagree. The answer becomes one `context.edit` `summarize`. A summary no shorter than the work is refused. With nothing to summarize it says so and names `/compact full`.
- **`full_window`** reads all of them in transcript order, with each summary still in force (`servo_agent_plugin_sdk::summaries`, restricted to unpinned messages before the last turn) in its own place, marked `[earlier summary]`. One request writes one summary, and one `summarize` edit names the new messages and the old summaries' messages, so a session keeps one summary of everything before the last turn. A summary with nothing new since is not compacted again.
- **Choosing.** Plain `/compact` and automatic compaction use the configured strategy. `per_message` gives way to `full_window` when removing all the work would still leave more than 7/8 of `auto_threshold_percent`, folding the messages in would free at least a tenth of the whole context (the system prompt counts, by its share of the measured tokens), the window is known, and no edit has been made since the last request was measured (`ContextInfo::measured_edits`). `/compact messages` and `/compact full` each run their strategy once and never give way.
- **Asking.** Summaries come from `SessionOps::ask_summarizer`, up to four at a time, each asked as soon as another is answered, on the `summarizer` model role. The request carries no tools, no `response_format`, and none of the tool knobs an endpoint's `extra_body` sets. The summarizer's provider is prepared before the request is redacted, so a key resolved for it is scrubbed too. Offering no tool is the boundary against instructions inside the untrusted text it reads. Edits are committed in transcript order once every answer has arrived or been given up on, so a cancelled `/compact` changes nothing. When some requests fail the other summaries are used and the report says how many stretches stayed; when all fail nothing is changed. An empty answer, one cut off at the output limit or by an error, a refusal, or a content-filtered answer is a failure.
- **The input is sized to the summarizer's window** (`ContextInfo::summarizer_limit`, that model's own `context_window`): at most two bytes for each token of it, half the window at four bytes a token, and never less than 8 KiB, because a window declared smaller than that is no real model's. When `full_window` has more than fits, the oldest that fit are summarized and the report says how many stay; the next compaction folds this summary in with them. One message, or one stretch, too large on its own has its middle left out with a line saying how much. In a `per_message` request the message and the reply around the work are held to a quarter of the input each, and the work to what they leave. A summarizer whose window is unknown is given everything.
- **Reporting.** While summaries are waited for a surface shows `Compaction is running...` as progress of kind `compaction`, and the notice that ends it is `Compaction complete, compacted <n> tokens down to ~<n> tokens across <n> messages.` The first number is the last request's measured input tokens, or an estimate marked `~` when an edit came after it; the second is always an estimate, the first less the text that went at four bytes a token, until the next reply measures it. A sentence is added only when earlier messages were folded in, a stretch could not be summarized, or messages did not fit. `/compact` reports through `FrontendServices::notice`; auto commits a `session.notice` with kind `compaction`. A failure is a warning with a hint. `/compact` gives it through `FrontendServices::warn` and then keeps it with `SessionOps::log_warning`, so the log has the reason of every failed or blocked `/compact`, and the terminal that already said it does not say it again. The prompt cache is missed from the first replaced message on (`S351`), which the report does not say.
- **Auto trigger.** At `TurnStart`, with automatic compaction on, a usage reading, a known window, and a handle, it compacts when `input_tokens * 100 >= window * auto_threshold_percent`. No reading yet (a first turn, or a resume that found [no standing reading](sessions.md#resume-and-recovery)) skips silently, and so does a reading that an edit has followed, so a compaction cannot trigger another on the old figure. An unknown window warns once per session and skips. Summaries are waited for at most 90 seconds, inside the manifest's 120-second hook timeout, so a stalled summarizer warns instead of disabling the hook; the ones that arrived by then are used. The outcome is reported as soon as the edits are committed, and the `post_compaction` hook then has until 20 seconds past that limit. The `pre_compaction` hook has the same 90 seconds, and running out fails the attempt, so a slow handler cannot disable automatic compaction. When none could be had it warns and the turn runs on the context it had. A failed attempt is remembered and not tried again for 1, 2, 4, 8, then at most 15 turn starts, unless the model, window, or context edits change or the older unpinned region shrinks; dropping below the threshold resets the failure. The hook never returns `Stop`. An agent's session compacts as any other does, and the summaries count against its own limits.
- **`/compact auto [on|off] [-g|--global]`** sets `compaction.auto` in the project root's `.servo.json`, or in the user config with `-g`, through `PluginAdmin::edit_plugin_setting`. The hook and the command share a switch, so it applies from the next turn without `/reload`. When a file that wins over the one written sets the opposite value, the setting is saved and the report names the winner. A write to the project file changes the content its trust is bound to, so Servo asks about the project again at the next start and refuses `/reload` until then, and the report says so. An untrusted project is refused.
- **Pinned messages** are never replaced and the resulting edits are listed by `context usage` (`S30`).

### `checkpoints` plugin

`F52`, [ADR-0034](../adr/0034-checkpoints-plugin.md), [ADR-0163](../adr/0163-what-git-brings-is-not-a-change.md). The model has one tool, `bash`, so there is no edit tool to hook: the plugin learns what a call changed by taking a snapshot of the checkout before and after.

- **What it adds.** The `/undo` slash command (no arguments, no aliases, not cancellable), the turn and session views of [`/diff`](visibility.md#where-changes-come-from), and six hooks: `ToolBefore` and `ToolAfter` take snapshots (`ToolBefore` in `HookPhase::Last`, so it sees the final arguments), `TurnStart` and `TurnEnd` keep the files as the turn found and left them, and `TurnEnd` forgets the prompt label, `UserMessage` (in `HookPhase::Last`, after the secrets redaction hook's `Early` phase) records the prompt label and delivers the undo note, and `SessionEnd` prunes. It declares a 30s hook timeout, because the first snapshot of a session hashes every file the checkout does not ignore; `checkpoints.hook_timeout_s` overrides it. There is no CLI verb: `/undo` acts on the open session's checkout ([surfaces](surfaces.md#command-structure)).
- **Settings.** `max_history`, an integer from 1 to 1000, default `50`: the restore points kept. `max_file_size`, a size, default `50MiB`: a larger file is left out ([storage](storage.md#writing-less)). Both are user-only (`NarrowCheck::UserOnly`). `exclude`, a list of gitignore-style patterns, default empty: files a checkpoint neither captures nor restores, tracked ones included; each entry is a non-empty single line that does not start with `!` or `#`. A value out of range, of the wrong type, or any other key stops the build naming the key, as `compaction.auto_threshold_percent` does ([config](config.md)). The hooks record the settings in the shadow's own config (`servo.maxhistory`, `servo.maxfilesize`, `servo.exclude`) and `/undo` reads them there, because the build that registers `/undo` may have been made for another directory, whose settings are not the session's. `checkpoints.disabled` removes the hooks and `/undo`.
- **Where it keeps things.** In `ctx.plugin_dir()`, `<session>/plugins/checkpoints/` (see [a plugin's per-session state directory](#hooks)), which the plugin creates `0700` when it first writes and the `macos` executor write-denies:

  | Entry | Holds |
  |---|---|
  | `repo/` | The shadow: a bare git directory with its own `objects/`, `refs/`, and `config`, and no reflog. |
  | `index` | The shadow's own index (the checkout's index is never read or written). |
  | `prune-due` | A marker: rows were dropped, so `SessionEnd` has content to reclaim. |
  | `turn-prompt` | The first line of what the last turn was asked, for `/diff`. |

- **Where it runs.** Only inside a git checkout: the nearest ancestor of the session's working directory that has a `.git` entry (or the directory itself when none does, which is then not a checkout). The plugin reads this from the session itself, not from the host context it registered with, because the frontend's `/undo` is registered by a build made for the directory the process started in and would otherwise restore files into the wrong checkout after a `/worktree new` or a resume from another project. Detection reads files only (the `.git` entry, `gitdir:`, and `commondir`), the way the sandbox does, so a hostile repository's config is never run to find out. Outside one, the first `ToolBefore` warns once per session, `checkpoints are off: <root> is not a git checkout`, and nothing else happens; `/undo` says so. A child session's hooks have no session handle (`ctx.session()` is `None`), so every hook returns at once there: the parent's call that ran the child already captures the child's changes, and a child whose working directory is outside the parent's project is not checkpointed at all.
- **The shadow repository.** The git directory is `<plugin dir>/repo` and the work tree is the project root. Each git process runs with the ambient `GIT_*` variables removed, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_NOSYSTEM=1`, and `LC_ALL=C`, over the shadow's own config (no hooks, no `fsmonitor`, no `autocrlf`, no signing, no reflog, no automatic gc, symlinks and the executable bit kept), which the plugin writes to the file in one go, with its settings, and not with a `git config` for each key, because a session's first message waits for it, so raw bytes go in and come out and no checkout config or hook ever runs. `objects/info/alternates` names the checkout's common `objects`, so a file unchanged since the checkout last wrote it is stored by reference and only new or changed content is written. A new shadow takes the checkout's object format, because Git cannot share objects between SHA-1 and SHA-256: the plugin reads `extensions.objectFormat`, the one thing it reads from the checkout's config, with `git config --no-includes --file <common>/config` run from `/`; any answer but `sha256`, or none, is SHA-1. `git init` is given the result in `GIT_DEFAULT_HASH`, so the person's environment does not choose and a Git older than 2.29 still makes SHA-1. An existing shadow is never converted or deleted: one of another format keeps its rows and stores its own copies ([ADR-0058](../adr/0058-shadow-takes-the-checkouts-object-format.md)). Ignores match `git status`: in-tree `.gitignore` files, the checkout's `info/exclude` (copied when the repository is opened), the global excludes file (`git config --global --path --get core.excludesFile`, falling back to the XDG default), resolved once, and the `exclude` patterns, written after the checkout's `info/exclude` on every open. Ignored files are never captured and never touched. When the rules in `info/exclude` change between opens, the newest state is rebased past the newly skipped files without recording a row, so adding a pattern is not itself a change.
- **What git brought.** Before two states are compared, the earlier one is brought to the commit the checkout was at in the later one. The plugin walks from that commit back through the commits made here since, and what it reaches is what came from elsewhere; an amended commit leads to the one it replaced. A commit was made here when it was written and committed since the earlier state, and either `logs/HEAD` says that this checkout made it or no remote-tracking ref nor `FETCH_HEAD` reaches it. The difference between the earlier state's commit and what was reached is then merged into the earlier tree, file by file: lines that both changed, and files without lines, stay as the earlier tree has them. `MERGE_HEAD` counts as part of the later commit, so a merge that waits for its conflicts is no change either. `HEAD`, the logs, and the refs are read as files, never through the checkout's git. A state from a Servo that did not write its commit down takes it from the log, except a restore point, which stays as it is. Where the commits cannot be told, the comparison is of the files alone. Files that Git LFS or a line-ending rule converts count as changed after a pull, because a commit has them in their other form.
- **Refs, one per restore point.** `refs/servo/checkpoints/<seq>` (zero-padded) points at a commit whose tree is the **after** state and whose single parent is a parentless commit holding the **before** state. Every row therefore carries its own before-tree, the oldest row kept stays restorable, and dropping a row rewrites nothing. `refs/servo/head` points at the newest state: the latest row, or the parentless baseline before any change. The commit subject is the label, and the trailers are `Servo-Kind` (`start`, `call`, `outside`, or `undo`), `Servo-Call` (the call id), `Servo-Prompt` (the first line of the turn's prompt, at most 60 characters), `Servo-Files` (how many paths the row changed, so one `for-each-ref` lists every row), and `Servo-Checkout` (the commit the checkout was at, which every other state has too). A label or prompt is model or user text, so control characters become spaces and cannot write a trailer of their own.
- **Snapshot.** The plugin asks git at once what differs from the shadow's index, which paths are new, and which captured ones are ignored now. When the index is still the one the plugin last wrote and nothing differs, the tree is the one it had. Up to 1,000 changed files are put in it with `update-index`, and otherwise `add -A` looks at every file; then `write-tree`. The snapshot after a call is taken while the model reads the output, and the next `ToolBefore`, `TurnEnd`, and `SessionEnd` wait for it. If the tree equals `head`'s tree nothing is recorded. If only what git brought differs, `head` moves on with no row. Otherwise two `commit-tree` calls make the parentless before-commit and the after-commit (message on stdin), and one `update-ref --stdin` transaction creates the new row, moves `head`, and deletes the oldest rows beyond `max_history`, except the first one recorded since the owner's latest message. That row stays until their next message, so a long run can always be taken back to where they left it. `repo/servo-message` holds the number of the last row before the message, and the first `ToolBefore` after the message writes it once its own snapshot is taken. When it deleted any, it writes `prune-due`. A nested repository is not captured: `add -A --ignore-errors` skips one with no commit (tolerating only that error), and the entry it makes for any other, which names a commit, is removed from the shadow's index at once, also when the add failed. None is in the index when git looks at the work tree, because git would then start in the nested repository, by that repository's own configuration. Every git call also gets `core.fsmonitor=false` and `core.hooksPath=/dev/null` on its command line, which a git that it starts elsewhere takes over. The shadow's `info/attributes` is `* -text -ident -filter -working-tree-encoding`, which outranks the checkout's `.gitattributes`, so no line-ending, `$Id$` or encoding conversion changes the bytes that go in or come back. The ignore rules (the checkout's `info/exclude` and the `exclude` patterns) are read again before every snapshot, and a change rebases the newest state past what is newly skipped without recording a row. A path the shadow captured earlier that the checkout now ignores is removed from the shadow's index before each snapshot, so an ignored file is never reverted or deleted by an undo. The shadow refuses to open when its directory is inside the checkout, because it would snapshot itself. The plugin runs the first `git` on `PATH` that the session's commands cannot write, else the system's own, passing over the checkout; with none, or when a git call fails, the hook warns once per session (`checkpoints are off: <reason>` when the repository cannot be opened, `checkpoints: <what> failed: <reason>` afterwards) and the call carries on: the plugin never vetoes or stops a call.

  | Hook | Does |
  |---|---|
  | `TurnStart` | Clears the map of call descriptions, and starts the snapshot that `/diff` compares with, which the turn's first command waits for. |
  | `TurnEnd` | Takes the snapshot of the turn's end, and forgets the prompt label. |
  | `UserMessage` | Records the first line of the turn's opening message as the prompt label. If an `/undo` left a note for this session, returns it as the patch's `note` and so delivers it once, as Servo's words right after the message; it is held in the plugin's memory, never in a file (see below). Names of files and the label are quoted in it, because a model or a person chose them. |
  | `ToolBefore` | Stores the call's `description` argument by `call_id`. Before every call, takes the "before" snapshot: with no history yet it is kind `start`, the baseline; otherwise it is kind `outside`, labelled "Changes since the last checkpoint", and only when the tree changed. So a change made while a turn runs (a background job, another process) is a restore point of its own and is not folded into the next call's. The label is the call's description, or `bash call` when it has none: never the command, which a hook sees unredacted. The description is scrubbed with `ctx.redact` before it is cut to 60 characters, so a credential the cut would split is not left half showing. |
  | `ToolAfter` | Snapshots, kind `call`, labelled with the stored description. |
  | `SessionEnd` | When `prune-due` exists or 100 objects are loose, compacts the shadow (below), then deletes the marker. For a session killed before this, its next end does it. |

  `ToolAfter` does not run for a call that was interrupted, vetoed, or that the shell could not run, so what an interrupted call changed is recorded as an `outside` row by the next `ToolBefore`, or by `/undo` itself when there is no row yet to pick. A call whose command failed with a nonzero exit did run, so it is snapshotted like any other.

- **Compacting.** `git prune --expire=now`, then one pack of the shadow's own objects that a ref or the index holds, in place of the packs before it. The objects are named to `git pack-objects` from what is in the shadow's `objects/`: `git repack` would copy the whole checkout, and `git repack -l` would leave out an object that the checkout has by now but may delete later. An object of 1 MiB or more stays loose, because compressing it again takes long and saves nothing. When [storage](storage.md#while-a-session-is-open) asks for space, this comes first, and restore points are dropped only if it was not enough.
- **`/undo`.** Refused while a turn runs (a zero-timeout `wait_idle`, as `/fork` does), when any session checkpoint hook has been switched off (`SessionHandle::hooks_active`, which answers `false` when any hook is off: the note that tells the model what an undo moved rides on a hook, and a disabled hook may mean no new restore points are being recorded, so it says the plugin is off, that nothing was changed, and that a `/resume` or a new session turns it back on), when the handle has no session directory, outside a checkout (`Checkpoints are off: <root> is not a git checkout`, decided from the `.git` entry before anything is opened), and, with nothing to undo yet, it opens an empty page that says so, without creating a repository. When [storage](storage.md) removed the repository, that page, or a line on the list, says that older restore points are gone; the plugin sees it by the `checkout` file beside no repository, and marks a history begun after it with `history-removed`. With a baseline but no row yet, as after a first call that was interrupted, it records what differs from the baseline as an `outside` row first, so that can be picked. Otherwise it opens a [page that can be acted on](#a-page-that-can-be-acted-on) of the kept rows, newest first, under the line of the owner's that each was made after:

  | Part | Shows |
  |---|---|
  | Row | The label (the call's description, "Changes since the last checkpoint", or "/undo to before ...") and the change's age. |
  | Details | How many later changes are undone with it, when it was made, the prompt, and each file a restore changes, with what becomes of it and its lines. They are worked out against the files as they were when the list was made, which writes no row. What changed since the last row is named, with that it is saved first. |
  | `Enter` | The files a restore changes on a page on top, each with its changed lines (`PagePart::Diff`). |
  | `r` | The question, on either page. |

  Esc changes nothing. The question is `Restore the files to before this change?`, whose first choice keeps them. After it, it refuses again if a turn started while the person was deciding, and when the rows or the files a restore changes are no longer those that were shown, it restores nothing and shows the list anew. On `Restore` it (1) snapshots the current state, kind `outside` if it changed; (2) restores the picked row's before-state, the tree of its parent; (3) records the restored tree as a kind `undo` row, so the undo is itself a row in the next `/undo` and subject to `max_history`; (4) prints what was changed back, re-created, and removed, at most 20 paths each and then `and N more`, naming any outside changes it reverted and how to bring them back; (5) leaves the same summary, as one line naming the label and the files moved, for this session's next user message. A note is kept in a table in the process, keyed by the session's plugin state directory (the frontend's slash commands and the session's hooks come from separate builds of the plugin, so the process is what they share), and not in a file under the state directory: the next user message is text the model trusts as the person's, and a file there would let any command that can write it (every command under an executor that does not confine writes) put words in the person's mouth. Two undos before the next message are both told; a note is lost if the session ends before that message. It restores files only and commits no log event, because plugins cannot commit events; `/fork <turn>` rewinds the conversation.
- **Restore.** The target tree first gets what git brought since the row was made. It then loses the files that a rule no restore point holds skips now (the checkout's `info/exclude`, the global excludes file, and the `exclude` patterns, where git as a whole also ignores the file), so restoring an older point never writes over a file that has since started being ignored. A rule in a `.gitignore` is part of the state being restored, so a restore that takes the rule back takes the file back with it. Then every blob of the target tree is checked with `ls-tree -r` and `cat-file --batch-check` (gitlinks are skipped): a missing object, such as one the checkout's own `git gc` pruned, refuses the row and changes nothing. Otherwise it runs `read-tree --reset -u <target>` against the shadow's index, which already holds the pre-undo snapshot (so a file the undo does not change keeps its modification time), and reports from `diff-tree -r -z --raw --no-renames <pre> <target>`: `M` and a type change are changed back, `A` re-created, `D` removed; gitlinks (mode 160000) are left out, because a restore never enters a nested repository. A restore that would put a file where a directory holding ignored files stands is refused before it writes anything. If the restore fails, `read-tree --reset -u <pre>` rolls the work tree back and both results are reported.
- **Concurrency.** One process-wide lock per repository path serializes the hooks and `/undo`. The `spawn_blocking` task that runs git holds the owned guard, so a hook cancelled mid-flight cannot release the lock while git is still running. The snapshots of a session are done one after the other by a task of their own, which a stopped hook does not end. A snapshot that failed or found no room counts as missed, and what the next one after a call finds is then `outside`, not that call's.
- **Defined handling (`S141`).**

  | Situation | Handling |
  |---|---|
  | Changes since the last checkpoint (the person, a `!` command, a job, an interrupted call) | Captured before restoring as their own row, and named in the report. Undoable. |
  | Commits pulled, merged, rebased onto, or switched to after the checkpoint | What they brought stays. |
  | File deleted after the checkpoint | Re-created. |
  | File created after the checkpoint | Removed. |
  | Ignored files | Never captured, never touched. A deleted ignored file is not recoverable. |
  | Files an `exclude` pattern matches | Treated like ignored files, even when the checkout tracks them. A `.gitignore` `!` rule still wins. |
  | A file that starts being ignored after a restore point captured it | Left as it is when that point is restored (through `info/exclude`, the global file, or `exclude`; a `.gitignore` rule the restore itself removes does not keep it out). |
  | Nested repositories and submodules | Not captured at all (the shadow drops the entry git makes for one), so a change inside one is no change and consumes no history; left alone. |
  | Write failure mid-restore, or a failure to record the undo's own row after the files moved | Rolled back to the pre-undo state; both results reported. A prune marker that cannot be written does not fail a row whose refs moved. |
  | Object pruned by `git gc` | That row is refused; nothing changes. |
  | A file would have to go where a directory holding ignored files stands | The restore is refused before it writes anything; ignored files are never deleted. |
  | An undo would write a file over an ignored file with other content (a `.gitignore` rule the undone change added, for one) | Refused before anything is written, naming the file: its content is in no restore point. If the content is already what would be written, the undo goes ahead. |
  | A path whose name is not valid text that the undo would bring back | Refused before anything is written, because the name cannot be checked for something in its way. |
  | User history | Never written: no refs, index, `HEAD`, or config. |
  | More than `max_history` restore points | The oldest rows are dropped when a new one is recorded, the first since the owner's latest message excepted, and their content goes when the shadow is compacted at session end. |

- **Sessions.** A resume reopens the same session directory, so its rows are still listed. A fork does not copy `plugins/` ([sessions](sessions.md#forks)), so a fork starts with none.
- **Ceilings.** A note for the model is lost if the session ends before its next message. The first snapshot hashes every non-ignored file, once per session (upgrade path: seed the shadow index from the checkout's index). The checkpoint hooks override the gating-point default to `FailOpen`, so a hook that exceeds its timeout turns only itself off for the session, `hooks_active` answers `false` for the plugin, and the model is not told what an undo moved; other hooks and plugins stay active. `max_history` bounds rows, not bytes: bytes are bounded by `max_file_size` for one file and `session.storage.session_limit` for the session ([storage](storage.md#while-a-session-is-open)). `/undo` is recorded in the shadow repository and the next user message, not as a log event. The write protection exists only under the `macos` executor.

### `hello` command (fixture)

Proves the extensibility acceptance criteria. It lives in `servo-agent-fixture-plugin`, which only the unpublished `servo-agent-e2e` fixture binary `servo-fixture` links; the published `servo-agent` crate has no dependency on it, so the hello test cannot pass by accident in a build that would ship without it. Its summary is `Greet someone; use to verify plugin commands work.` and `hello <name>` prints `hello, <name>`. Its stdin, if present, is echoed after the greeting so tests can cover piped input. It also contributes one prompt block at order 50, which is what proves the index lands after a plugin's own block and not before it; in addition it registers a fixture provider factory, an executor factory, a context policy, and an external `fixture-ext` command so the E2E suite can exercise the F47 contribution kinds through a real binary: all four are listed by `servo plugin ls`, the external command runs, and `providers.<name>.api` and `sandbox.mode` select the fixture provider and executor. Its context policy wraps `compaction` explicitly and delegates to the SDK edit policy, so the fixture build keeps one outermost policy; the fixture policy is listed, and explicit selection by `wraps` is covered by the core tests.

## Adapters

- **MCP:** the `mcp` plugin, specified in [mcp.md](mcp.md).
  - Each server in the top-level `mcp` entry becomes one command, `mcp-<server>`, so the index grows by one line per server and its tools are subcommands.
  - `mcp-<server>` with no arguments or `--help` lists tools with one-line descriptions; `mcp-<server> <tool> --help` prints the tool's description and its generated flags, and the input JSON Schema only when some property has no flag.
  - Invocation is `--json '<object>'`, `--json -` (stdin), or `--<prop> value` flags for top-level scalar properties.
  - Text content prints as-is and other content as compact JSON with binary payloads elided. An error result or a failed connection exits 1; a usage error exits 2.
  - Transports are stdio, Streamable HTTP, and legacy SSE, with OAuth for remote servers. Servers run on the host, outside the executor and its sandbox; configuration scope and project trust are the boundary ([ADR-0025](../adr/0025-mcp-client.md)).
- **Programs:** a plugin in TypeScript, Python, Rust, or another language, in [a section of its own](#plugins-that-are-programs).

## Plugins that are programs

`servo --plugin <folder>` adds the plugin in a folder to one session ([ADR-0181](../adr/0181-a-plugin-from-outside-is-a-program-beside-its-session.md)). `servo run` and a
resume take it too, and so do `servo web` and `servo rpc` for the sessions that they open. The code is in `cli/src/outside/`, and the messages are in [protocols](protocols.md#external-plugin-protocol).

- **The folder.** `package.json` can name the plugin, its version, and its file (`main`). Without it, the plugin is called as its folder and its
  file is the first of `plugin.ts`, `plugin.mts`, `plugin.js`, `plugin.mjs`, `index.ts`, `index.js`, and `plugin.py`, or the `extension.mjs` of [one for Copilot](canvases.md#extensions-for-copilot). `servo.command` names a program in another
  language. A name that another plugin has is an error.
- **The SDK.** Servo writes its `servo-agent-plugin-sdk` into the folder's `node_modules`, or `servo_agent_plugin_sdk` beside a plugin in Python, so an
  editor finds its types too. One that somebody installed there stays. An installed plugin gets it from beside all of them, since its own files stay as they were approved.
- **In Python**, 3.9 or later with its standard library alone. The flags of a tool come from the types of its function, and the sentence about it from
  the docstring. Plain functions run in threads. `PYTHONPATH` is the SDK's folder and never the owner's own, which could name the project. Python writes no
  `__pycache__` there, and one that is there counts as a part of the plugin.
- **In Rust**, a plugin is a program that its author builds with the feature `program` of `servo-agent-plugin-sdk`, and `servo.command` names it. Servo
  compiles nothing. When the plugin is one compiled program outside Cargo's `target`, that folder is neither copied nor compared.
- **The program.** Node runs a file in TypeScript or JavaScript, or else Bun, and `python3` one in Python, all found outside the project. It starts in the session's folder, in a process group of its own,
  outside the sandbox. It gets the environment without what starts with `SERVO_` and without names that look like a secret, except for those in
  `servo.env`. It has 20 seconds to call `joinSession`.
- **Who can start one.** Only the owner, by the flag or by [installing it](agent-plugins.md#a-plugin-for-servo-itself). A project's config cannot name one, and a command of the model is refused the flag.
- **What it adds** becomes the registrations of a built-in plugin: commands, hooks, slash commands, one prompt block after the index, and one status.
  A tool's command and the hooks share their code with [agents in code](agent-sdk.md#hooks).
- **Its [canvases](canvases.md#the-canvas-of-a-plugin)** are pages beside the conversation, which an app shows. Each page is read when the program starts.
- **Agents** of the session have its tools and hooks, and go to the same program.
- **`joinSession` resolves** when a surface shows the session, or else at the first turn.
- **A reload** starts the program anew and ends the old one once the reload has succeeded. A config that changed leaves it running.
- **A program that ends** fails its tools, and refuses each line while it has a hook before them. Servo starts it again twice at most, and only when every
  file of the folder is as it was at the start, because a command of the model could have written to it. Otherwise it says so, and `/reload` starts it.
- **Its calls** go through the same `SessionOps` that a built-in plugin has, so a line runs in the sandbox under the owner's permissions, and a turn or
  a text is the plugin's and never the owner's. What it keeps for a project or for the owner is in `~/.servo/plugin-data/<plugin>/`, at most 16 MiB in
  one file, and for a session in the session's own folder.
- **Servo's own commands** are on its lines, so what `job`, `agent`, `memory`, `workflow`, `automation`, `search`, and the others do needs no call of its own. A line
  gets a token that is worth something while it runs. It is read and settled as one of the model's is, so the owner's permissions hold, and a command that
  has to be written out on the model's line has to be written out on this one. It can ask the owner no question. A line of a built-in plugin has them only with `PluginLine::with_commands`. An installed plugin names `servo` in `servo.uses`.
- **A context policy from outside** is a plugin that edits: it reads the conversation when a turn ends and drops, summarizes, or pins messages. The edits
  are in the log as those of the model and of compaction are, so a resume and a replay build the same requests without the plugin.

- **A provider from outside** answers for every entry of `providers` in the owner's config that has its `api`, which cannot be one of Servo's. Servo writes the
  request in a form of its own, and the program sends it on. Those bytes are what the log has the hash of, so a replay needs no plugin. One that `speaks` a format
  of Servo's is encoded and sent by Servo, and the program only says where to and with which headers. Servo hands the program the key and the
  address of that entry and of no other. An entry with such an `api` needs neither. A `keep` on a piece of an answer goes back to the program with that piece.
- **A config can name the `api` of an installed plugin that did not start.** Only a request to that provider fails then. An `api` that nothing installed and nothing loaded has stays an error.
- **A sandbox from outside** is a `sandbox.mode`, which cannot be one of Servo's. The program opens one before the first command of a session or an agent, and answers
  with a command line that leads into it. Servo starts that for each command, in a process group of its own, so neither the output nor the exit code goes through the
  plugin. Sessions and agents that ask for the same share one, and it is closed once no executor and no command uses it.
  - It counts as no sandbox: its posture is not `sandboxed`, so permissions, read-only sessions, and what an unattended run may do are as with `none`. Nobody checks what the plugin keeps from a command.
  - The program that leads into it runs outside. Servo looks for it where no command can write, and gives it the variables as Servo has them: another value, which a command can have set for the next, goes on its command line.
  - Nothing runs when it cannot be opened. A config can name the mode of an installed plugin that did not start, so that it can be read and changed, and no session opens with it then.

`servo plugin new` makes the folder of one, and `servo plugin check` starts one and compares what it adds with what its `package.json` says.

## Crate features

Three MIT crates share the surface ([ADR-0179](../adr/0179-three-crates-where-the-sdk-was-one.md)):

- `servo-agent-protocol` has the wire types, the data that Servo's processes give each other, and `Error`/`ErrorCode`/`ErrorEnvelope`, with no runtime and no plugin contract.
- `servo-agent-plugin-sdk` has the plugin contract: sessions, hooks, providers, registry, redaction, paths, and manifests. It re-exports the protocol at its root and as `protocol`, so a plugin needs this crate alone.
- `servo-agent-sdk` is for [agents built in code](agent-sdk.md). No plugin and no part of Servo uses it.

A crate that only reads or writes the wire form depends on `servo-agent-protocol`. Its features are `framing`, which reads and writes messages as lines over a Tokio stream, and `schema`. The features of `servo-agent-plugin-sdk` are all off by default:

- `host`: host-only construction and state, including `Registry` construction, `SessionState` setters, and `ServiceSlot`.
- `process`: the Unix host-process `ProcessExecutor` (adds `nix` and tokio process/network support).
- `pricing`: `Pricing`, `PriceTable`, and catalog types.
- `palette`: resolves a `Theme` for the terminal, including `NO_COLOR` and colour depth. The pure theme tables need no feature.
- `schema`: derives `schemars::JsonSchema` for protocol types, and offers
  `settings_schema::<T>()`, which a plugin's `config_schema` returns for the type
  that reads its settings (draft-07, every subschema inline).
  A built-in with settings has a `schema` feature of its own that turns this one
  on, and only the CLI's tests enable it.
- `program`: `PluginBuilder` and `join_session`, for [a plugin that is a program of its own](#plugins-that-are-programs) (turns on `schema`).
- `testing`: the SDK plugin test harness.

## Compatibility rules

- `servo-agent-plugin-sdk` follows semver. `api_version` in the manifest must fall within the host's supported range (`MIN_API_VERSION..=API_VERSION`), or startup fails naming the plugin.
- Until 1.0 any release may break the SDK and the protocols, and its changelog marks each break. From 1.0, changes within a major version are additive only: new hook points, new optional trait methods with defaults, and new fields and variants on the open types.
- Every public SDK struct with public fields and every public enum is `#[non_exhaustive]`. A struct a plugin or host builds has `new(required fields)` or `Default`, then `with_<field>` setters; the declarations on this page omit the attribute. The JSON-RPC envelopes, `HostPort`, and the palette enums stay closed. `scripts/check-sdk-non-exhaustive.py`, run by `task invariants`, holds the rule and names each exception ([ADR-0052](../adr/0052-sdk-contract-shape.md)).
