# Architecture Decision Records

Accepted ADRs are immutable; a changed decision gets a new ADR that amends or
supersedes the old one. This log marks a decision `Accepted` once it ships and
`Superseded` when a later decision replaces it.

ADR prose is a record of the decision, not of the delivery plan. Milestone numbers
inside an ADR mean what the plan meant on the ADR's date, and the plan has since
been renumbered, so read them as "a later milestone" rather than as a live
placement. Placement lives in the [roadmap](../ROADMAP.md); where an ADR names a
deliverable, it cites the `F` ID instead of a milestone.

| # | Title | Status | Date |
|---|---|---|---|
| 0001 | [Single bash tool with progressive command disclosure](0001-single-bash-tool-progressive-disclosure.md) | Accepted | 2026-12-08 |
| 0002 | [Compile-time Rust plugins now, JSON-RPC subprocess plugins later](0002-compile-time-plugins-then-jsonrpc.md) | Accepted, amended by 0103 | 2026-12-08 |
| 0003 | [Fixed agent loop with hooks and a drivable session API](0003-fixed-loop-drivable-sessions.md) | Accepted, amended by 0030, 0044, 0046, 0102 | 2026-12-08 |
| 0004 | [OpenAI-compatible Chat Completions is the only provider in core](0004-chat-completions-only-core.md) | Superseded by 0089, amended by 0063 | 2026-12-08 |
| 0005 | [One process per session, no daemon](0005-process-per-session.md) | Accepted, amended by 0062, 0082 | 2026-12-08 |
| 0006 | [FSL-1.1-MIT for the core, MIT for the plugin SDK and protocol](0006-licensing.md) | Superseded by 0010 | 2026-12-08 |
| 0007 | [Sandboxing is a pluggable executor; OS-native by default, Docker optional](0007-sandbox-as-pluggable-executor.md) | Accepted, amended by 0018 | 2026-12-08 |
| 0008 | [Reconcile a command that outlives a killed Servo](0008-reconcile-an-orphaned-command.md) | Accepted, amended by 0027, 0036 | 2026-12-09 |
| 0009 | [Record a reaped command in the log, and say so in the interrupted result](0009-record-a-reaped-command-in-the-log.md) | Accepted, amended by 0027 | 2026-12-09 |
| 0010 | [Publish under the servo-agent prefix, with the SDK as one MIT crate](0010-publishable-crates.md) | Accepted, amended by 0013, 0042, 0047 | 2026-12-13 |
| 0011 | [JSONC config with model roles, top-level plugin entries, and project trust boundaries](0011-config-shape-and-trust.md) | Accepted, amended by 0015, 0017, 0021, 0023, 0025, 0028, 0031, 0033, 0041, 0043, 0054, 0061, 0063, 0117, 0126 | 2026-12-13 |
| 0012 | [Publish crates from a GitHub Release with crates.io Trusted Publishing](0012-publish-releases-with-oidc.md) | Superseded by 0014 | 2026-12-14 |
| 0013 | [Publish the secrets plugin](0013-publish-the-secrets-plugin.md) | Accepted, amended by 0014, 0016, 0020, 0022, 0024, 0026, 0028, 0029, 0032, 0034, 0038, 0040, 0042 | 2026-12-16 |
| 0014 | [Release locally with the release skill](0014-local-releases-with-the-release-skill.md) | Accepted, amended by 0016, 0024, 0029, 0042, 0081, 0114, 0121 | 2026-12-17 |
| 0015 | [macOS containment uses the macos executor, narrowable project policy, and a loopback egress broker](0015-macos-containment-policy-and-egress.md) | Accepted, amended by 0018, 0025, 0034, 0056, 0078, 0079, 0080, 0087, 0149 | 2026-12-14 |
| 0016 | [Publish the sandbox plugin](0016-publish-the-sandbox-plugin.md) | Accepted, amended by 0020, 0024, 0026, 0029, 0042 | 2026-12-17 |
| 0017 | [Project trust is a versioned user store keyed by canonical project root](0017-project-trust-store.md) | Accepted, amends 0011, amended by 0028, 0040, 0043, 0072, 0093, 0097 | 2026-12-17 |
| 0018 | [The executor detects denials, and the core tool path asks and reruns](0018-sandbox-escalation-in-the-tool-path.md) | Accepted, amends 0007, 0015, amended by 0030, 0054 | 2026-12-17 |
| 0019 | [Model-managed context is committed edits applied by an SDK policy, selected by manifest priority](0019-model-managed-context-by-edits-and-priority-selection.md) | Accepted, amended by 0046, 0066 | 2026-12-17 |
| 0020 | [Publish the context and compaction plugins](0020-publish-the-context-and-compaction-plugins.md) | Accepted, amends 0013, amended by 0026, 0028, 0029, 0042, 0046 | 2026-12-17 |
| 0021 | [Config keys and plugin ids use underscores](0021-underscore-config-keys-and-plugin-ids.md) | Accepted, amends 0011 | 2026-12-17 |
| 0022 | [Publish the context files plugin](0022-publish-the-context-files-plugin.md) | Accepted, amends 0013, 0016, 0020, amended by 0026, 0029, 0042 | 2026-12-17 |
| 0023 | [Config commands write the user file only, and -c is a per-invocation layer](0023-config-commands-and-overrides.md) | Accepted, amends 0011, amended by 0101 | 2026-12-18 |
| 0024 | [Publish the skills plugin, and give plugins the workspace](0024-publish-the-skills-plugin.md) | Accepted, amends 0013, 0014, 0016, amended by 0026, 0029, 0034, 0042, 0046 | 2026-12-17 |
| 0025 | [MCP through rmcp, with host-run servers and configuration as the trust boundary](0025-mcp-client.md) | Accepted, amends 0011, 0015, amended by 0127 | 2026-12-17 |
| 0026 | [Publish the MCP plugin](0026-publish-the-mcp-plugin.md) | Accepted, amends 0013, 0016, 0020, 0022, 0024, amended by 0029, 0042 | 2026-12-17 |
| 0027 | [Resuming a session settles the work its descendants left running](0027-settle-descendants-on-resume.md) | Accepted, amends 0008, 0009, amended by 0036, 0092 | 2026-12-18 |
| 0028 | [Worktrees are a published plugin, placed by the session manager, inheriting the source's trust](0028-worktree-plugin.md) | Accepted, amends 0011, 0013, 0017, 0020, amended by 0029, 0042, 0043, 0059, 0072, 0073, 0079, 0094 | 2026-12-18 |
| 0029 | [Publish the budgeting plugin, and let it rebuild its totals from the session log](0029-publish-the-budgeting-plugin.md) | Accepted, amends 0013, 0014, 0016, 0020, 0022, 0024, 0026, 0028, amended by 0031, 0032, 0034, 0042, 0043, 0044, 0051, 0056, 0066, 0115 | 2026-12-18 |
| 0030 | [A person's shell command is a session call with its own events, folded to a user message](0030-person-run-shell-commands.md) | Accepted, amends 0003, 0018, amended by 0074 | 2026-12-18 |
| 0031 | [Prices come from config first and the models.dev catalog second, and the budget prices the cache](0031-price-from-config-then-catalog-and-price-the-cache.md) | Accepted, amends 0011, 0029, amended by 0046 | 2026-12-19 |
| 0032 | [Side questions are a published plugin over an ephemeral fork and an aside box](0032-btw-plugin-and-ephemeral-forks.md) | Accepted, amends 0013, 0029, amended by 0034, 0042, 0100, 0115 | 2026-12-19 |
| 0033 | [Themes are built in or extend a built-in, selected by a user-only key, and may paint the page](0033-themes.md) | Accepted, amends 0011 | 2026-12-18 |
| 0034 | [Checkpoints are a published plugin over a session-owned shadow repository, with a per-plugin session state directory](0034-checkpoints-plugin.md) | Accepted, amends 0013, 0015, 0024, 0029, 0032, amended by 0042, 0044, 0058, 0061, 0064 | 2026-12-19 |
| 0035 | [Owner questions are a separate, owner-only plane; the answer is command output, never approval](0035-owner-questions.md) | Accepted, amended by 0129 | 2026-12-19 |
| 0036 | [Session-owned background jobs](0036-session-owned-background-jobs.md) | Accepted, amends 0008, 0027, amended by 0056, 0057, 0062, 0111, 0119, 0120 | 2026-12-21 |
| 0037 | [Modular prompt adornments, with the session clock always last](0037-modular-prompt-adornments.md) | Accepted, builds on 0036 | 2026-12-21 |
| 0038 | [Publish the jobs plugin](0038-publish-the-jobs-plugin.md) | Accepted, amends 0013, amended by 0040 | 2026-12-21 |
| 0039 | [Credentials load lazily, and plugins contribute live statuses instead of surfaces special-casing the keychain](0039-lazy-keychain-and-plugin-statuses.md) | Accepted | 2026-12-21 |
| 0040 | [User hooks run command and HTTP handlers across the session lifecycle, and MCP elicitation reaches the owner](0040-user-hooks-and-mcp-elicitation.md) | Accepted, amends 0013, 0017, 0038, amended by 0090, 0102, 0113 | 2026-12-21 |
| 0041 | [Capabilities are declared in config or read from the catalog, never probed](0041-capabilities-are-declared-or-read-from-the-catalog.md) | Accepted, amends 0011, amended by 0053 | 2026-12-18 |
| 0042 | [The workspace manifests define the published crate set](0042-published-set-from-manifests.md) | Accepted | 2026-12-20 |
| 0043 | [Project trust is bound to project content, and hosts enforce manifest-declared narrowing](0043-content-bound-trust-and-host-enforced-narrowing.md) | Accepted, amends 0011, 0017, 0028, 0029, amended by 0056, 0065, 0072, 0097, 0098, 0099, 0100, 0109, 0124, 0131, 0134 | 2026-12-21 |
| 0044 | [Hooks stage changes on a scratch copy, and gating points fail closed](0044-hook-fault-policy-and-staged-events.md) | Accepted, amends 0003, 0029, 0034, amended by 0046 | 2026-12-21 |
| 0045 | [Triage of the unverified review leads](0045-unverified-review-leads-triage.md) | Accepted, amended by 0049 | 2026-12-21 |
| 0046 | [Typed per-point hooks, a host-only SDK surface, explicit composition, and structured errors](0046-typed-plugin-contract-and-host-only-sdk-surface.md) | Accepted, amends 0003, 0019, 0024, 0031, 0044, amended by 0051, 0052 | 2026-12-21 |
| 0047 | [Feature-gated SDK crate](0047-feature-gated-sdk-crate.md) | Accepted, amends 0010 | 2026-12-21 |
| 0048 | [Canonical content blocks, opaque provider payloads, and protocol schema v3](0048-canonical-content-blocks-and-protocol-v3.md) | Accepted, amended by 0049, 0052, 0063 | 2026-12-21 |
| 0049 | [A faulting redaction hook does not deny a tool result, and schema v4 stores the reply inline](0049-tool-after-redaction-faults-and-inline-replies.md) | Accepted, amends 0045, 0048 | 2026-12-22 |
| 0050 | [Review findings accepted as recorded risks](0050-accepted-review-risks.md) | Accepted, amended by 0062, 0082, 0091, 0096 | 2026-12-22 |
| 0051 | [Plugins tag a stop with a kind; CLI verbs stay built in](0051-stop-kind-and-plugin-cli-verbs.md) | Accepted, amends 0029, 0046 | 2026-12-22 |
| 0052 | [The SDK contract is extensible, owned, serializable, and narrowed](0052-sdk-contract-shape.md) | Accepted, amends 0046, 0048 | 2026-12-22 |
| 0053 | [Models, capabilities, and effort levels are discovered from the endpoint and the catalog](0053-discover-models-and-capabilities.md) | Accepted, amends 0041 | 2026-12-22 |
| 0054 | [Commands are checked before they run, by rules over a parsed shell tree and one of three modes](0054-command-permissions.md) | Accepted, amends 0011, 0018, 0074, amended by 0062, 0064, 0098, 0140, 0143 | 2026-12-22 |
| 0055 | [Voice input is a plugin that transcribes locally with Nemotron and never sends](0055-local-voice-input.md) | Accepted | 2026-12-22 |
| 0056 | [A subagent is a background job backed by a child session, and budgets cover the whole tree](0056-subagents-are-background-jobs.md) | Accepted, amends 0015, 0029, 0036, 0043, amended by 0111 | 2026-12-22 |
| 0057 | [Background job logs are redacted as they are written](0057-redact-job-logs-as-written.md) | Accepted, amends 0036 | 2026-12-22 |
| 0058 | [The checkpoint shadow takes the checkout's object format](0058-shadow-takes-the-checkouts-object-format.md) | Accepted, amends 0034 | 2026-12-22 |
| 0059 | [A fork gets its own worktree, and its work comes back as uncommitted changes](0059-forks-get-a-worktree.md) | Accepted, amends 0028 | 2026-12-22 |
| 0060 | [A named shell is saved state, not a process that stays alive](0060-named-shells-are-saved-state.md) | Accepted | 2026-12-22 |
| 0061 | [Old extras are trimmed to stay under a storage limit, and conversations are kept](0061-storage-is-trimmed-before-sessions.md) | Accepted, amends 0011, 0034 | 2026-12-22 |
| 0062 | [An interactive session runs in a host of its own, and no service ever owns sessions](0062-a-session-has-its-own-host.md) | Accepted, amends 0005, 0036, 0050, 0054, 0092 | 2026-12-22 |
| 0063 | [Four more provider APIs, with thinking sent back only while it is valid](0063-provider-apis-and-thinking.md) | Accepted, amends 0004, 0011, 0048, amended by 0064, 0089 | 2026-12-22 |
| 0064 | [In auto, a flagged command is refused before the owner is asked, and decision models are a second kind of model](0064-auto-refuses-first.md) | Accepted, amends 0034, 0054, 0063, amended by 0089, 0143 | 2026-12-22 |
| 0065 | [The trust fingerprint leaves out the repository's own linked worktrees](0065-trust-walk-skips-linked-worktrees.md) | Accepted, amends 0043 | 2026-12-23 |
| 0066 | [Compaction keeps the conversation and asks the summarizer directly](0066-compaction-keeps-the-conversation.md) | Accepted, amends 0019, 0029 | 2026-12-23 |
| 0070 | [A mermaid diagram is drawn only when every label survives](0070-mermaid-drawn-or-shown-as-source.md) | Accepted, amended by 0137, 0148 | 2026-12-23 |
| 0072 | [A linked worktree inherits its trusted checkout's trust](0072-linked-worktrees-inherit-trust.md) | Accepted, amends 0017, 0028, 0043, amended by 0097, 0131 | 2026-12-23 |
| 0073 | [A confirmed worktree removal may discard uncommitted work, including the session's own worktree](0073-confirmed-forced-worktree-removal.md) | Accepted, amends 0028, amended by 0094 | 2026-12-23 |
| 0074 | [A person's command carries no agent marker, and the session learns by name a secret the CLI prints](0074-person-commands-and-learned-secrets.md) | Accepted, amends 0030, amended by 0054, 0078 | 2026-12-23 |
| 0075 | [The manual is built into the binary from the site's own pages](0075-the-manual-is-built-in.md) | Accepted | 2026-12-23 |
| 0076 | [The system prompt states nothing that changes by itself](0076-the-prompt-states-nothing-that-changes-by-itself.md) | Accepted | 2026-12-23 |
| 0077 | [The config JSON Schema is generated from the key tree and from each plugin's own settings](0077-generated-config-schema.md) | Accepted | 2026-12-23 |
| 0078 | [A sandboxed command reads the arguments and environment of only its own processes](0078-a-command-reads-only-its-own-processes.md) | Accepted, amends 0015, 0074 | 2026-12-23 |
| 0079 | [A session writes in its own worktree under the Servo home](0079-a-session-writes-in-its-own-worktree.md) | Accepted, amends 0015, 0028, amended by 0080, 0108 | 2026-12-23 |
| 0080 | [A session directory that became a link is refused under the sandbox](0080-a-directory-that-became-a-link-is-refused.md) | Accepted, amends 0015, 0079 | 2026-12-23 |
| 0081 | [Release binaries are built in CI and updates are checked by checksum](0081-release-binaries-built-in-ci.md) | Accepted, amends 0014, amended by 0082, 0088, 0114, 0121 | 2026-12-24 |
| 0082 | [The Mac app is native, and every app reaches Servo through servo rpc](0082-native-mac-app-over-servo-rpc.md) | Accepted, amends 0005, 0050, 0081, amended by 0138 | 2026-12-24 |
| 0083 | [Automations run from a small service that holds no session](0083-automations-run-from-a-small-service.md) | Accepted, amended by 0104 | 2026-12-24 |
| 0084 | [The web interface signs in with a key, not a cookie](0084-the-web-interface-signs-in-with-a-key.md) | Accepted | 2026-12-24 |
| 0085 | [Pages and panels share one locked frame and one set of messages](0085-pages-and-panels-share-one-locked-frame.md) | Accepted | 2026-12-24 |
| 0086 | [A browser the model drives asks for each site](0086-a-browser-the-model-drives-asks-for-each-site.md) | Accepted, amended by 0112 | 2026-12-24 |
| 0087 | [A job may listen on a port that the owner allowed](0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md) | Accepted, amends 0015, amended by 0149 | 2026-12-24 |
| 0088 | [The Linux app is Electron, and starts servo rpc instead of a server](0088-the-linux-app-is-electron-and-needs-no-server.md) | Accepted, amends 0081, amended by 0112 | 2026-12-24 |
| 0089 | [Provider APIs are built into core](0089-provider-apis-are-built-into-core.md) | Accepted, supersedes 0004, amends 0063, 0064, amended by 0106 | 2026-12-23 |
| 0090 | [A hook may answer without reading its input](0090-a-hook-may-answer-without-reading-its-input.md) | Accepted, amends 0040 | 2026-12-24 |
| 0091 | [The macOS, Docs, Spec, and CodeQL checks are required on main](0091-more-checks-are-required-on-main.md) | Accepted, amends 0050, amended by 0145 | 2026-12-24 |
| 0092 | [A session is found from anywhere in its checkout](0092-a-session-is-found-from-its-checkout.md) | Accepted, amends 0027, amended by 0062, 0130 | 2026-12-24 |
| 0093 | [A headless run can be trusted without saving it](0093-a-run-can-be-trusted-without-saving-it.md) | Accepted, amends 0017 | 2026-12-24 |
| 0094 | [A closed session can be given another folder](0094-a-closed-session-can-be-moved.md) | Accepted, amends 0028, 0073 | 2026-12-24 |
| 0095 | [A link in an endpoint's error keeps only its site](0095-a-link-in-an-endpoints-error-keeps-its-site.md) | Accepted | 2026-12-24 |
| 0096 | [A wait longer than every retry left is not retried](0096-a-wait-past-every-retry-is-not-retried.md) | Accepted, amends 0050 | 2026-12-24 |
| 0097 | [The terminal draws before the project is trusted, and a start decides trust once](0097-draw-before-trust.md) | Accepted, amends 0017, 0043, 0072, amended by 0134, 0139 | 2026-12-24 |
| 0098 | [A workflow is a folder that Servo runs, and its steps are agents of the session](0098-a-workflow-is-a-folder-that-servo-runs.md) | Proposed, amends 0043, 0054 | 2026-12-25 |
| 0099 | [A GitHub reference is resolved through gh by a plugin, and its text is data](0099-github-references-resolve-through-gh.md) | Accepted, amends 0043, amended by 0110 | 2026-12-25 |
| 0100 | [A side question outlives its sidebar, in memory only](0100-a-side-question-outlives-its-sidebar.md) | Accepted, amends 0032 | 2026-12-26 |
| 0101 | [A config change made in a session applies at once](0101-a-change-made-in-a-session-applies-at-once.md) | Accepted, amends 0023, amended by 0142 | 2026-12-26 |
| 0102 | [A configured hook can give the model text and keep a turn going](0102-hooks-that-steer-the-model.md) | Accepted, amends 0003, 0040 | 2026-12-26 |
| 0103 | [Plugins are installed as packages in the formats of other agents](0103-packages-in-the-formats-of-other-agents.md) | Accepted, amends 0002 | 2026-12-26 |
| 0104 | [An automation can let a model decide permissions](0104-an-automation-can-use-auto.md) | Accepted, amends 0083 | 2026-12-26 |
| 0105 | [Trust covers every file of a project's skills](0105-trust-covers-whole-skills.md) | Accepted, amends 0043, amended by 0131 | 2026-12-26 |
| 0106 | [GitHub Copilot is asked through GitHub's own runtime](0106-github-copilot-through-its-own-runtime.md) | Accepted, amends 0089, amended by 0118 | 2026-12-26 |
| 0107 | [The title line and the status line are made of templates](0107-lines-are-templates.md) | Accepted | 2026-12-26 |
| 0108 | [A chat is a session in a folder of its own](0108-a-chat-is-a-session-in-a-folder-of-its-own.md) | Accepted, amends 0079 | 2026-12-26 |
| 0109 | [An edit that the owner makes in an app keeps the project's trust](0109-an-edit-in-an-app-keeps-trust.md) | Accepted, amends 0043, amended by 0124 | 2026-12-27 |
| 0110 | [Servo can sign in to GitHub itself, and only to read](0110-servo-signs-in-to-github.md) | Accepted, amends 0099, amended by 0122, 0144 | 2026-12-27 |
| 0111 | [Waiting is a command of its own, and a job's end is told once](0111-waiting-is-a-command-of-its-own.md) | Accepted, amends 0036, 0056 | 2026-12-26 |
| 0112 | [The browser is a part of the Mac app](0112-the-browser-is-a-part-of-the-mac-app.md) | Proposed, amends 0086, 0088 | 2026-12-27 |
| 0113 | [A configured hook can run without a session](0113-a-configured-hook-can-run-without-a-session.md) | Accepted, amends 0040 | 2026-12-27 |
| 0114 | [The release workflow publishes the crates](0114-crates-are-published-by-the-release-workflow.md) | Accepted, amends 0014, 0081, amended by 0121 | 2026-12-27 |
| 0115 | [Every request leaves a usage record, with an estimate when it was cut off](0115-every-request-leaves-a-usage-record.md) | Accepted, amends 0029, 0032 | 2026-12-27 |
| 0116 | [What a session used outlives it](0116-usage-outlives-its-session.md) | Accepted | 2026-12-27 |
| 0117 | [The experimental block mirrors the config, and a build ignores what it does not take there](0117-experimental-mirrors-the-config.md) | Accepted, amends 0011 | 2026-12-27 |
| 0118 | [A tool's parameters keep the order they are declared in](0118-a-tools-parameters-keep-their-order.md) | Accepted, amends 0106 | 2026-12-27 |
| 0119 | [A call that would leave a process behind is not run](0119-a-call-leaves-no-process-behind.md) | Accepted, amends 0036 | 2026-12-27 |
| 0120 | [A long command becomes a job](0120-a-long-command-becomes-a-job.md) | Accepted, amends 0036 | 2026-12-27 |
| 0121 | [Merging the release pull request starts the release](0121-merging-the-release-pull-request-releases.md) | Accepted, amends 0014, 0081, 0114 | 2026-12-27 |
| 0122 | [In auto-merge the model fixes, and Servo pushes and merges](0122-servo-pushes-and-merges-for-the-owner.md) | Superseded by 0147 | 2026-12-27 |
| 0123 | [Memory belongs to the owner, and the model keeps it](0123-memory-is-the-owners-and-the-model-keeps-it.md) | Accepted | 2026-12-27 |
| 0124 | [Reflection edits memory by itself, and proposes every other change](0124-reflection-edits-memory-and-proposes-the-rest.md) | Proposed, amends 0043, 0109 | 2026-12-27 |
| 0125 | [User-level context files come from the Servo home](0125-user-level-context-files.md) | Accepted | 2026-12-28 |
| 0126 | [A shared user config file at ~/.agents/servo.json](0126-shared-user-config.md) | Accepted, amends 0011 | 2026-12-28 |
| 0127 | [Read a project root .mcp.json for MCP interoperability](0127-project-mcp-json-interoperability.md) | Accepted, amends 0025 | 2026-12-28 |
| 0128 | [Subagent answers arrive by message; agent run is removed](0128-no-agent-run.md) | Accepted | 2026-12-28 |
| 0129 | [Web search starts as a keyless trial, and halts the session when the trial ends](0129-search-starts-as-a-trial-and-halts-at-its-limit.md) | Proposed, amends 0035 | 2026-12-27 |
| 0130 | [A session is found from anywhere in its repository](0130-a-session-is-found-from-its-repository.md) | Accepted, amends 0092 | 2026-12-27 |
| 0131 | [A trusted project's skills are trusted by name](0131-skills-are-trusted-by-name.md) | Accepted, amends 0043, 0072, 0105 | 2026-12-28 |
| 0132 | [Editors reach Servo through a translator that holds no session](0132-editors-reach-servo-through-a-translator.md) | Proposed | 2026-12-28 |
| 0133 | [The owner can have updates installed without being asked](0133-the-owner-can-have-updates-installed.md) | Accepted | 2026-12-28 |
| 0134 | [A start checks the files it knows first, and searches the project once it is ready](0134-a-start-checks-the-files-it-knows-first.md) | Accepted, amends 0043, 0097 | 2026-12-28 |
| 0135 | [A goal is met when a second model says so, asked only when the first one claims it](0135-a-goal-is-judged-by-a-second-model.md) | Accepted | 2026-12-28 |
| 0136 | [Terminals in the Mac app are the owner's, and Servo sees nothing of them](0136-terminals-in-the-mac-app-are-the-owners.md) | Proposed | 2026-12-28 |
| 0137 | [Servo draws the mermaid kinds that the renderer does not](0137-servo-draws-the-kinds-the-renderer-does-not.md) | Accepted, amends 0070 | 2026-12-28 |
| 0138 | [The terminal keeps drawing from events, and a test holds it to what apps show](0138-the-terminal-keeps-drawing-from-events.md) | Accepted, amends 0082 | 2026-12-28 |
| 0139 | [Menus look for a project's trust files where the last search found them](0139-menus-look-where-the-last-search-found-the-files.md) | Accepted, amends 0097 | 2026-12-28 |
| 0140 | [Servo refuses a few commands by itself, in every mode](0140-servo-refuses-a-few-commands-by-itself.md) | Accepted, amends 0054 | 2026-12-28 |
| 0142 | [A session keeps its system prompt and tells the model what changed](0142-a-session-keeps-its-prompt-and-is-told-what-changed.md) | Accepted, amends 0101 | 2026-12-28 |
| 0143 | [auto is the default permission mode, and a small model reviews when nobody chose one](0143-auto-is-the-default-mode.md) | Accepted, amends 0054, 0064 | 2026-12-28 |
| 0144 | [Servo's sign-in to GitHub can write, so that auto-merge needs no gh](0144-servos-sign-in-can-write.md) | Accepted, amends 0110, 0122, amended by 0147 | 2026-12-28 |
| 0145 | [A pull request may merge without the newest main, and CodeQL runs at night](0145-main-tests-what-was-merged-together.md) | Accepted, amends 0091 | 2026-12-29 |
| 0146 | [The model or the user acts, and Servo tells the model what it needs to know](0146-the-model-or-the-user-acts.md) | Accepted | 2026-12-29 |
| 0147 | [In auto-merge the model looks after the pull request, and Servo watches, guards, and merges](0147-the-model-looks-after-its-pull-request.md) | Accepted, supersedes 0122, amends 0144 | 2026-12-29 |
| 0148 | [A diagram's label with no room beside its line is listed under the drawing](0148-a-label-without-room-is-listed.md) | Accepted, amends 0070 | 2026-12-29 |
| 0149 | [A sandboxed command reads Servo's own files, and the network is open by default](0149-commands-read-servos-files-and-use-the-network.md) | Accepted, amends 0015, 0087 | 2026-12-29 |
