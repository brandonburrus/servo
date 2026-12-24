---
type: Architecture Decision Record
title: "ADR-0078: A sandboxed command reads the arguments and environment of only its own processes"
description: The macos profile denies reading process arguments, environments, and details outside the command's own sandbox, silently, so a command cannot take provider keys or a person's command token from another process.
tags: [spec, adr, sandbox, secrets]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0078: A sandboxed command reads the arguments and environment of only its own processes

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus
**Amends**: [ADR-0015](0015-macos-containment-policy-and-egress.md) · [ADR-0074](0074-person-commands-and-learned-secrets.md)

## Context

Servo keeps provider keys out of a command's environment. On macOS a command under
the `macos` executor could still read them from Servo's: the `KERN_PROCARGS2`
sysctl returns the arguments and environment of any process of the same user. The
same read gave a model that looked for it the `SERVO_TOKEN` of a running `!`
command, a known limit of ADR-0074. `launchctl print` also listed the variables
`launchctl setenv` had stored. Another process's memory was never a second way in:
a sandboxed command is refused its task port, so `lldb` cannot attach.

Apple documents none of what governs this, so it was found by experiment on macOS
26.6.2:

- `(deny default)` does not cover the read. It is answered with no `sysctl-read`
  or `process-info` rule at all.
- The kernel answers when either `sysctl-read` of the name or
  `process-info-pidinfo` on the target allows, so both have to be denied.
- The name carries the pid (`kern.procargs2.<pid>`), so only a prefix matches.
- Denying `(target others)` refused nothing. Denying all and allowing
  `same-sandbox` does.
- Each spawn is a sandbox of its own.

## Decision

The `macos` profile adds, on every spawn:

```
(deny sysctl-read (sysctl-name-prefix "kern.procargs"))
(deny process-info-pidinfo)
(allow process-info-pidinfo (target same-sandbox))
```

A command reads the arguments, environment, and process details of the processes
it started, and of no others. The refusal is silent: it raises no rerun question.
There is no config key; `sandbox.mode = "none"` and an approved rerun without the
sandbox are the ways out, as for every other rule.

## Alternatives Considered

- **Also ask to rerun without the sandbox when a lookup is refused.** Rejected by
  the owner. Tools look through processes as a matter of course, so the question
  would follow unrelated failures, and saying yes lifts the whole sandbox.
- **A config key that turns the rules off.** A new contract whose use is to reopen
  the leak.
- **Have Servo hide its own environment.** Covers Servo's process only, not a `!`
  command's token or the person's other programs. Of the ways tried, only the
  `restrict` code-signing flag hid it, which `cargo install` cannot set, and
  overwriting the startup environment needs `unsafe`, which the workspace forbids.
- **Refuse the arguments and keep process details.** Not possible: allowing the
  details answers for the arguments.

## Consequences

- `lsof`, `fuser`, and anything else built on `proc_pidinfo` see only the
  command's own processes, with no error. A server started by an earlier command,
  by a background job, or by the person is missing, so **a model checking who
  holds a port may conclude that nothing does**. `netstat -anv` still names the
  process. The person's own `!lsof` is limited the same way.
- `launchctl print` is refused.
- `ps`, `top`, and `pgrep` did not run in the sandbox before and still do not.
- The limit ADR-0074 listed is closed: a sandboxed command cannot take a `!`
  command's token from its environment.
- The rules rest on undocumented behavior. The end-to-end test
  `a_sandboxed_command_cannot_read_the_environment_of_servo` and the plugin's
  tests run in the macOS CI job to catch a change.
- This keeps keys from being read out of processes, not out of files: a key in a
  file the sandbox may read is still readable.
- Without a sandbox nothing changes. Under `none`, in an approved rerun without the
  sandbox, and in hooks and MCP servers, a process can still read the others.
- Linux has no sandbox, so a command there can read Servo's `/proc/<pid>/environ`
  (from how the kernel works, not reproduced). Linux containment (`F39`) has to
  close it, for example with a process namespace for the command.

## Revisit When

- Apple changes how these rules are matched.
- A workflow cannot work without the process details of another command.

## Related

[ADR-0015](0015-macos-containment-policy-and-egress.md) ·
[ADR-0074](0074-person-commands-and-learned-secrets.md) ·
[Tech spec: Executors](../tech/executors.md#macos-containment)
