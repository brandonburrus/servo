# Architecture Decision Records

Accepted ADRs are immutable. A changed decision gets a new ADR that supersedes the old one.

ADR prose is a record of the decision, not of the delivery plan. Milestone numbers
inside an ADR mean what the plan meant on the ADR's date, and the plan has since
been renumbered, so read them as "a later milestone" rather than as a live
placement. Placement lives in the [roadmap](../ROADMAP.md); where an ADR names a
deliverable, it cites the `F` ID instead of a milestone.

| # | Title | Status | Date |
|---|---|---|---|
| 0001 | [Single bash tool with progressive command disclosure](0001-single-bash-tool-progressive-disclosure.md) | Proposed | 2026-12-08 |
| 0002 | [Compile-time Rust plugins now, JSON-RPC subprocess plugins later](0002-compile-time-plugins-then-jsonrpc.md) | Proposed | 2026-12-08 |
| 0003 | [Fixed agent loop with hooks and a drivable session API](0003-fixed-loop-drivable-sessions.md) | Proposed, amended by 0030 | 2026-12-08 |
| 0004 | [OpenAI-compatible Chat Completions is the only provider in core](0004-chat-completions-only-core.md) | Proposed, amended by 0063 | 2026-12-08 |
| 0005 | [One process per session, no daemon](0005-process-per-session.md) | Proposed, amended by 0062 | 2026-12-08 |
| 0006 | [FSL-1.1-MIT for the core, MIT for the plugin SDK and protocol](0006-licensing.md) | Superseded by 0010 | 2026-12-08 |
| 0007 | [Sandboxing is a pluggable executor; OS-native by default, Docker optional](0007-sandbox-as-pluggable-executor.md) | Proposed, amended by 0018 | 2026-12-08 |
| 0008 | [Reconcile a command that outlives a killed Servo](0008-reconcile-an-orphaned-command.md) | Proposed, amended by 0027, 0036 | 2026-12-09 |
| 0009 | [Record a reaped command in the log, and say so in the interrupted result](0009-record-a-reaped-command-in-the-log.md) | Proposed, amended by 0027 | 2026-12-09 |
| 0010 | [Publish under the servo-agent prefix, with the SDK as one MIT crate](0010-publishable-crates.md) | Proposed, amended by 0013 | 2026-12-13 |
| 0011 | [JSONC config with model roles, top-level plugin entries, and project trust boundaries](0011-config-shape-and-trust.md) | Proposed, amended by 0015, 0017, 0021, 0023, 0025, 0028, 0031, 0033, 0041, 0054, 0063, 0061 | 2026-12-13 |
| 0012 | [Publish crates from a GitHub Release with crates.io Trusted Publishing](0012-publish-releases-with-oidc.md) | Superseded by 0014 | 2026-12-14 |
| 0013 | [Publish the secrets plugin as the fifth crate](0013-publish-the-secrets-plugin.md) | Proposed, amended by 0014, 0016, 0020, 0022, 0024, 0026, 0028, 0029, 0032, 0034, 0038, 0040 | 2026-12-16 |
| 0014 | [Release locally with the release skill](0014-local-releases-with-the-release-skill.md) | Proposed, amended by 0016, 0024, 0029 | 2026-12-17 |
| 0015 | [macOS containment uses the macos executor, narrowable project policy, and a loopback egress broker](0015-macos-containment-policy-and-egress.md) | Proposed, amended by 0025, 0034 | 2026-12-14 |
| 0016 | [Publish the sandbox plugin as the sixth crate](0016-publish-the-sandbox-plugin.md) | Proposed, amended by 0020, 0024, 0026, 0029 | 2026-12-17 |
| 0017 | [Project trust is a versioned user store keyed by canonical project root](0017-project-trust-store.md) | Proposed, amends 0011, amended by 0028, 0040 | 2026-12-17 |
| 0018 | [The executor detects denials, and the core tool path asks and reruns](0018-sandbox-escalation-in-the-tool-path.md) | Proposed, amends 0007, 0015, amended by 0030, 0054 | 2026-12-17 |
| 0019 | [Model-managed context is committed edits applied by an SDK policy, selected by manifest priority](0019-model-managed-context-by-edits-and-priority-selection.md) | Proposed | 2026-12-17 |
| 0020 | [Publish the context and compaction plugins](0020-publish-the-context-and-compaction-plugins.md) | Proposed, amends 0013, amended by 0026, 0028, 0029 | 2026-12-17 |
| 0021 | [Config keys and plugin ids use underscores](0021-underscore-config-keys-and-plugin-ids.md) | Proposed, amends 0011 | 2026-12-17 |
| 0022 | [Publish the context files plugin as the ninth crate](0022-publish-the-context-files-plugin.md) | Proposed, amends 0013, 0016, 0020, amended by 0026, 0029 | 2026-12-17 |
| 0023 | [Config commands write the user file only, and -c is a per-invocation layer](0023-config-commands-and-overrides.md) | Proposed, amends 0011 | 2026-12-18 |
| 0024 | [Publish the skills plugin as the tenth crate, and give plugins the workspace](0024-publish-the-skills-plugin.md) | Proposed, amends 0013, 0014, 0016, amended by 0026, 0029, 0034 | 2026-12-17 |
| 0025 | [MCP through rmcp, with host-run servers and configuration as the trust boundary](0025-mcp-client.md) | Proposed, amends 0011, 0015 | 2026-12-17 |
| 0026 | [Publish the MCP plugin as the eleventh crate](0026-publish-the-mcp-plugin.md) | Proposed, amends 0013, 0016, 0020, 0022, 0024, amended by 0029 | 2026-12-17 |
| 0027 | [Resuming a session settles the work its descendants left running](0027-settle-descendants-on-resume.md) | Proposed, amends 0008, 0009, amended by 0036 | 2026-12-18 |
| 0028 | [Worktrees are a published plugin, placed by the session manager, inheriting the source's trust](0028-worktree-plugin.md) | Proposed, amends 0011, 0013, 0017, 0020, amended by 0029, 0059 | 2026-12-18 |
| 0029 | [Publish the budgeting plugin as the thirteenth crate, and let it rebuild its totals from the session log](0029-publish-the-budgeting-plugin.md) | Proposed, amends 0013, 0014, 0016, 0020, 0022, 0024, 0026, 0028, amended by 0031, 0032, 0034, 0056 | 2026-12-18 |
| 0030 | [A person's shell command is a session call with its own events, folded to a user message](0030-person-run-shell-commands.md) | Proposed, amends 0003, 0018 | 2026-12-18 |
| 0031 | [Prices come from config first and the models.dev catalog second, and the budget prices the cache](0031-price-from-config-then-catalog-and-price-the-cache.md) | Proposed, amends 0011, 0029 | 2026-12-19 |
| 0032 | [Side questions are a published plugin over an ephemeral fork and an aside box](0032-btw-plugin-and-ephemeral-forks.md) | Proposed, amends 0013, 0029, amended by 0034 | 2026-12-19 |
| 0033 | [Themes are built in or extend a built-in, selected by a user-only key, and may paint the page](0033-themes.md) | Proposed, amends 0011 | 2026-12-18 |
| 0034 | [Checkpoints are a published plugin over a session-owned shadow repository, with a per-plugin session state directory](0034-checkpoints-plugin.md) | Proposed, amends 0013, 0015, 0024, 0029, 0032, amended by 0064, 0061 | 2026-12-19 |
| 0035 | [Owner questions are a separate, owner-only plane; the answer is command output, never approval](0035-owner-questions.md) | Proposed | 2026-12-19 |
| 0036 | [Session-owned background jobs](0036-session-owned-background-jobs.md) | Proposed, amends 0008, 0027, amended by 0056, 0062 | 2026-12-21 |
| 0037 | [Modular prompt adornments, with the session clock always last](0037-modular-prompt-adornments.md) | Proposed, builds on 0036 | 2026-12-21 |
| 0038 | [Publish the jobs plugin as the sixteenth crate](0038-publish-the-jobs-plugin.md) | Proposed, amends 0013, amended by 0040 | 2026-12-21 |
| 0039 | [Credentials load lazily, and plugins contribute live statuses instead of surfaces special-casing the keychain](0039-lazy-keychain-and-plugin-statuses.md) | Proposed | 2026-12-21 |
| 0040 | [User hooks run command and HTTP handlers across the session lifecycle, and MCP elicitation reaches the owner](0040-user-hooks-and-mcp-elicitation.md) | Proposed, amends 0013, 0017, 0038 | 2026-12-21 |
| 0041 | [Capabilities are declared in config or read from the catalog, never probed](0041-capabilities-are-declared-or-read-from-the-catalog.md) | Proposed, amends 0011, amended by 0053 | 2026-12-18 |
| 0053 | [Models, capabilities, and effort levels are discovered from the endpoint and the catalog](0053-discover-models-and-capabilities.md) | Proposed, amends 0041 | 2026-12-22 |
| 0054 | [Commands are checked before they run, by rules over a parsed shell tree and one of three modes](0054-command-permissions.md) | Proposed, amends 0011, 0018, amended by 0064 | 2026-12-22 |
| 0055 | [Voice input is a plugin that transcribes locally with Nemotron and never sends](0055-local-voice-input.md) | Proposed | 2026-12-22 |
| 0056 | [A subagent is a background job backed by a child session, and budgets cover the whole tree](0056-subagents-are-background-jobs.md) | Proposed, amends 0029, 0036 | 2026-12-22 |
| 0059 | [A fork gets its own worktree, and its work comes back as uncommitted changes](0059-forks-get-a-worktree.md) | Proposed, amends 0028 | 2026-12-22 |
| 0060 | [A named shell is saved state, not a process that stays alive](0060-named-shells-are-saved-state.md) | Proposed | 2026-12-22 |
| 0061 | [Old extras are trimmed to stay under a storage limit, and conversations are kept](0061-storage-is-trimmed-before-sessions.md) | Proposed, amends 0011, 0034 | 2026-12-22 |
| 0062 | [An interactive session runs in a host of its own, and no service ever owns sessions](0062-a-session-has-its-own-host.md) | Proposed, amends 0005, 0036 | 2026-12-22 |
| 0063 | [Four more provider APIs as plugins, with thinking sent back only while it is valid](0063-provider-apis-and-thinking.md) | Proposed, amends 0004, 0011, amended by 0064 | 2026-12-22 |
| 0064 | [In auto, a flagged command is refused before the owner is asked, and decision models are a second kind of model](0064-auto-refuses-first.md) | Proposed, amends 0034, 0054, 0063 | 2026-12-22 |
