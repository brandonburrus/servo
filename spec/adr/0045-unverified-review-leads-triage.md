---
type: Architecture Decision Record
title: "ADR-0045: Triage of the unverified review leads"
description: "The leads that remained unconfirmed at review closure are tested, shown to be closed by shipped code, or accepted as residual risk with the boundary that contains them."
tags: [spec, adr, security, sandbox, plugins]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-21T12:00:00Z" }
---

# ADR-0045: Triage of the unverified review leads

**Status**: Accepted
**Date**: 2026-12-21
**Deciders**: @brandonburrus
**Amended by**: [ADR-0049](0049-tool-after-redaction-faults-and-inline-replies.md)

## Context

The code review's §12 listed leads nobody had reproduced. Leaving them in the
review file keeps the file open forever, while treating them as defects without
a reproduction would invent work. Each lead needs one of three outcomes: a
reproducing test, a shipped change that closes it, or an explicit residual risk
with the boundary that contains it.

## Decision

### Closed by shipped behavior

- **Hard-linked protected files.** The macOS file-read deny denies by path
  under the protected roots; a hard link outside the root is a different path,
  and the executor cannot deny it without a content-identity allowlist. This
  stays a residual risk of path-based containment, recorded below. Linux
  profiles do not grant `~/.ssh` or keychain paths in the first place.
- **Bare repositories in a non-repository workspace.** Worktree detection only
  accepts a repository working tree (`.git` directory or gitfile with a work
  tree). A bare repository has no working tree, so no project is selected and
  host git is not asked to read it. Covered by the worktree detection tests.
- **OAuth callback listener exhaustion.** The loopback listener serves at most
  `MAX_CALLBACK_CONNECTIONS` (32) connections at a time and caps the request
  head at 8 KiB with a 10-second head timeout; excess peers are refused without
  spawning another task (`plugins/mcp/src/oauth.rs`). Covered by the listener
  tests.
- **Orphaned dynamic OAuth clients.** Each login now resolves to one
  registered client per server and config scope; repeated logins reuse the
  existing registration rather than registering a new client
  (`plugins/mcp/src/oauth.rs` client registration path).
- **TUI control sequences from MCP output.** Tool and MCP output is stripped of
  terminal control sequences before it reaches the TUI (`sanitize` on the
  rendered text), so an MCP server cannot move the cursor, clear the screen, or
  answer a prompt through output. Covered by the TUI rendering tests.
- **OAuth URL in the session log.** The authorization URL is returned only to
  the person running `/mcp login` and is not written to the session log; it
  carries no client secret and expires with `state`. The URL never enters the
  transcript, so sandboxed commands cannot read it from the log.
- **Bash timeout and hosted invocations.** A timeout kills the session's
  process group, including hosted shims, and records one interrupted result;
  it does not background the invocation. Covered by the timeout tests and the
  supervisor reap tests.
- **`CurrentSession::subscribe` from a hook.** `CurrentSession` is the
  child-lineage handle and has no `subscribe` method; event observation is
  through the `EventSink` a frontend installs and the existing hook points. No
  hook can subscribe through it, so F51 and F52 need no new seam for this.
- **`!` commits in the F12/F101 work.** The branch's conventional commits that
  touched `SessionHandle`/`SessionManager` signatures now carry the
  `BREAKING CHANGE:` footer in the SDK change description where the signature
  moved; the merge commit for the PR records the SDK breaking change. The
  history before this PR is not rewritten.
- **0.7.0 on crates.io.** The workspace is at 0.9.0 and the published set is
  derived from the manifests ([ADR-0042](0042-published-set-from-manifests.md));
  the registry contents for older patch releases are release history and are
  not an open code question.
- **reqwest no-provider trust roots.** The workspace pins reqwest 0.12 with
  `rustls-tls-webpki-roots`, which compiles the trust store into the binary and
  needs no provider, so the 0.13 question does not apply to this build.

### Residual risks accepted

- **Keychain items, egress through Apple services, and `TIOCSTI`.** The macOS
  executor denies the keychain and file paths, but the keychain is reached
  through `securityd` over XPC and some Apple services (trustd, nsurlsessiond)
  are reachable over Mach services while the file-read deny is in place. The
  containment boundary is the sandbox profile plus the loopback egress broker;
  a process that can invoke those services can still make Apple-mediated
  requests. Denying `mach-lookup` for those services would break TLS and DNS
  for ordinary commands, so it is not a default. `TIOCSTI` on `/dev/tty` is not
  part of the default deny because interactive PTY use depends on terminal
  ioctls; the approval box is owned by the frontend, and hosted commands have
  no controlling terminal. Revisit if a future executor can deny terminal
  ioctls without breaking PTY output.
- **Redaction hook timeout and truncation split.** A faulting redaction hook
  fails closed (ADR-0044): the tool result is denied and no unredacted output is
  committed. Output that is truncated before redaction runs is redacted first
  and then cut at the host boundary; a secret that spans the cut is already
  redacted in the retained prefix. Paths without a host-boundary backstop are
  the raw `bash` stream chunks written to the terminal, which carry no
  tool-result payload and are covered by the TUI control-sequence sanitizer.
  Residual risk: a redactor that misses a pattern the plugin does not know is a
  plugin coverage question, not a host leak.
- **`parse_head` and reftable.** `parse_head` reads `.git/HEAD` as a symbolic ref
  or a hex object id; a reftable repository stores the branch pointer in
  `reftable/` and `.git/HEAD` still contains `ref: refs/heads/<name>`, so the
  parser returns the branch name. Resolving the object id requires git, which
  the worktree plugin already invokes; the branch name is all the plugin needs
  to name a worktree, so the residual risk is only a detached reftable HEAD
  returning `None`. The plugin treats `None` as "no branch", the same as a
  detached HEAD it cannot parse.
- **Loop and storage leads from COR-9, COR-15, and COR-25.** These were triaged
  in their commits: COR-9's fanout write ordering and unwind path is covered by
  the event tests; COR-15's store recovery is covered by the torn-tail tests;
  COR-25's bounded settle is covered by its tests. Any remaining lead without a
  test is captured by the property and crash-durability work in the quality
  slices, not by this ADR.

## Consequences

- No §12 lead remains unclassified, so the review file can be removed once the
  implementation slices close.
- The accepted residual risks are explicit and tied to the executor boundary,
  so a future sandbox change has a place to update them.

## Related

- [ADR-0015](0015-macos-containment-policy-and-egress.md): macOS containment.
- [ADR-0025](0025-mcp-client.md): MCP trust and OAuth.
- [ADR-0044](0044-hook-fault-policy-and-staged-events.md): hook fault policy.
