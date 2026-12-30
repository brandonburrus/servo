---
type: Architecture Decision Record
title: "ADR-0164: Bubblewrap holds commands on Linux"
description: The Linux sandbox runs each command under the system's bubblewrap, with a Landlock scope and a system call filter for what mounts leave open. It is off by default at first.
tags: [spec, adr, sandbox, security, linux]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# ADR-0164: Bubblewrap holds commands on Linux

**Status**: Accepted
**Date**: 2026-12-30
**Deciders**: @brandonburrus
**Amends**: [ADR-0007](0007-sandbox-as-pluggable-executor.md), which left the choice for Linux to `F39`

## Context

On Linux a command has all the rights of the owner. The macOS rules hold much inside of what is writable: `.git/hooks` in the
project, `~/.ssh` in a home that can be read. Linux has no one mechanism for that. The candidates were tried with the same
break-out attempts on GitHub's Ubuntu 22.04, 24.04, and 26.04.

## Decision

1. **Each command runs under the `bwrap` that the system installed**, from a fixed list of paths and never from `PATH`. It gets
   a read-only view of the files with the writable places mounted into it, and processes and devices of its own.
2. **Landlock closes abstract sockets**, which no mount covers, on kernels from 6.12 on.
3. **A system call filter** takes away what would undo the view (new user namespaces) or reach around it (virtual machine
   sockets, `io_uring`, the kernel's keys, typing into a terminal).
4. **It is a mode of the existing `sandbox` plugin, `linux`, off by default** until it also holds host rules and can ask to run a
   refused command again. What it cannot hold it refuses at the start, rather than leaving it open.
5. **Once it is the default, a computer where bubblewrap cannot run starts without a sandbox** and says so in one line with the
   fix. An explicit `linux` stays an error there.
6. **Two libraries are added**, `landlock` and `seccompiler`. Both are safe wrappers, which `unsafe_code = "forbid"` needs.

## Alternatives Considered

- **Landlock alone.** Nothing to install, but its rules only add rights: it cannot close a file inside of an open folder, so
  `.git/config`, `.servo.json`, and keys stayed open, and neither does it cover sockets in the file system.
- **Namespaces that Servo makes itself, or a `bwrap` it brings.** AppArmor on Ubuntu 24.04 and later refuses both, because it
  goes by the program's path.
- **Docker.** It needs a daemon and an image, and the project's tools would not be in it. It stays `F40`.
- **Refuse to start without bubblewrap.** Most Linux systems would need a package first, for a protection they never had.

## Consequences

- Ubuntu 24.04 needs an AppArmor profile for `/usr/bin/bwrap` once, with `sudo`. In a default Docker container bubblewrap cannot
  run.
- A mount names a file that exists. What macOS refuses by pattern is looked up before each command here, and a protected name
  that a command makes is reported after it, not refused.
- A command costs about 5 ms more, and more with many guarded files.

## Related

- [Linux containment](../tech/executors.md#linux-containment), [security](../SECURITY.md), `F39`,
  [ADR-0015](0015-macos-containment-policy-and-egress.md), [ADR-0149](0149-commands-read-servos-files-and-use-the-network.md)
