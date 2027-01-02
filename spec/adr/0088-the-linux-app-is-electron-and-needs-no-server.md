---
type: Architecture Decision Record
title: "ADR-0088: The Linux app is Electron, and starts servo rpc instead of a server"
description: The page of the web interface runs in an Electron window that talks to servo rpc directly, ships as an unsigned .deb in each release, and updates itself through a small program that takes nothing from the owner's side.
tags: [spec, adr, desktop, release, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0088: The Linux app is Electron, and starts servo rpc instead of a server

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus
**Amends**: [ADR-0081](0081-release-binaries-built-in-ci.md)
**Amended by**: [ADR-0112](0112-the-browser-is-a-part-of-the-mac-app.md) · [ADR-0189](0189-the-linux-app-is-the-mac-app-s-shell.md)
**Builds on**: [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0084](0084-the-web-interface-signs-in-with-a-key.md)

## Context

[ADR-0082](0082-native-mac-app-over-servo-rpc.md) decided that Linux gets an app around the web interface, and not what
draws it. The page can run commands on the computer and shows text and pages that others wrote, so its web engine has to
be patched quickly.

On 2026-12-24 the state was:

- **WebKitGTK**, which Tauri 2 uses, comes from the distribution. Ubuntu's page for
  [CVE-2026-135055](https://ubuntu.com/security/CVE-2026-135055) lists 24.04, 26.04, and 26.10 as vulnerable with the fix
  deferred, and says that stable releases can no longer get newer versions. Debian 12
  [ended its support](https://lists.debian.org/debian-security-announce/2026/msg00142.html) in April 2026.
- **Tauri with Chromium** (CEF) is an alpha version.
- **Electron** maintains its three newest versions, each with a Chromium that it patches. The download is about 125 MB.
- **Ubuntu** since 23.10 lets a program use Chromium's sandbox only with a rule for AppArmor or a helper that belongs to
  `root`. Both need an administrator to install them.
- **RPM** since version 6 refuses packages without a signature, and Fedora
  [accepted that](https://fedoraproject.org/wiki/Changes/Enforcing_signature_checking_by_default) for its version 45. A local
  `.deb` needs none.

## Decision

1. **Electron draws the window**, always with Chromium's sandbox.
2. **The app starts `servo rpc` and gives the page its messages.** It needs no address and no sign-in, and does not use
   `servo web`. The only ports are those of the canvases' proxies, which ask for a password.
3. **It ships as a `.deb`** for both processors in each release, built and attested as the binaries are, without a signature.
   That adds two files to the release of ADR-0081.
4. **It updates itself after the administrator's password.** The part that runs as `root` is a small program of
   its own. It takes no argument, and finds, fetches, and checks the package by itself.
5. **The browser canvas follows**, on the Chromium that is already there.

## Alternatives Considered

- **Tauri with the system's web view.** Small, and in Rust. Its safety would depend on the distribution, which for the most
  common ones is no longer enough, and it has no Chromium for the browser canvas.
- **The owner's own Chrome or Edge in a window without a frame.** Nearly nothing to ship, and patched by its maker. It needs
  `servo web` and a sign-in, does not work with Firefox, and has no browser canvas.
- **AppImage as well.** One file for every distribution. On current Ubuntu it would run without Chromium's sandbox or not at
  all.
- **An `.rpm` as well, signed.** The owner first chose to have one, before Fedora's change was known. The key could sit beside
  the Apple certificate in the release workflow, and the update could check it too. The owner chose not to keep one.
- **An `.rpm` without a signature.** People would have to turn a safety check off.
- **A repository for `apt`.** Updates come with the system's. It needs a signing key, which the owner chose not to
  have for the binaries, and a place to host it.
- **A window on `servo web`.** The page would need no second way to be connected. The app would carry a port and a sign-in
  that protect nothing.

## Consequences

- **A duty that does not end**: a new Electron version about every two months, and a release of Servo whenever Chromium has
  an important fix.
- About 130 MB for each package, and a Chromium in memory.
- A third language runtime in the repository's builds. Its checks run only when the app, the page, or the protocol changes.
- **An update runs as `root`** and trusts GitHub and a checksum, as `servo update` does. Whoever takes over the account
  reaches further through it than through the binary.
- Fedora, Arch, and other distributions have the terminal and `servo web`.

## Revisit When

- WebKitGTK is updated again in Ubuntu's and Debian's stable releases, or Tauri with Chromium is stable.
- More people install the app than the owner knows, which makes a signing key worth keeping.
- The Windows app is started, which is meant to be the same one.

## Related

[ADR-0081](0081-release-binaries-built-in-ci.md) · [ADR-0082](0082-native-mac-app-over-servo-rpc.md) · [ADR-0084](0084-the-web-interface-signs-in-with-a-key.md)
