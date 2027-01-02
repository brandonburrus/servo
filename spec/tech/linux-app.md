---
type: Technical Spec
title: Linux app
description: "The Linux app, which is being built: the Mac app's Tauri shell and page on Linux, with notifications, a .deb package, and updates."
tags: [spec, tech, desktop, web, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Linux app

**Status**: Approved by the owner on 2027-01-01, being built. The owner approved how the window looks. The window, its notifications, the package, and its updates are built. The release files are still to come · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F160`) · **Decisions**: [ADR-0189](../adr/0189-the-linux-app-is-the-mac-app-s-shell.md), [ADR-0088](../adr/0088-the-linux-app-is-electron-and-needs-no-server.md), [ADR-0150](../adr/0150-the-mac-app-is-a-tauri-app.md)

The [Mac app](mac-app.md) built for Linux: the same page in `app/page`, and the same [Tauri](https://tauri.app) shell in
`app/shell`, with code of its own only where the Mac app calls macOS. This document has what differs. Where it says
nothing, the Mac app's spec holds.

## How it is connected
```
page  <-- Tauri -->  shell  <-- stdin and stdout -->  servo rpc  <-->  a host for each session
```

- **The shell starts `servo rpc` by itself**, one for each window, and passes its messages to the page unchanged. There is no
  `servo web`, no address, and no sign-in. [`servo web`](web.md) can run beside the app, and both show the same sessions.
- **The system's WebKitGTK draws the page.** It is the engine in which the page's [window tests](mac-app.md#testing) run.
- **All that calls a system is in one module for each**, `mac` and `linux` in the shell. The rest of the shell is for both, and
  neither system compiles the other's packages.
- **The page asks the shell which system it is on**, and names keys and places by that: `Ctrl+N`, `Show in Files`, `this
  computer`. In a browser it goes by the browser's own system, so `servo web` on Linux has the right keys too.

| What the page asks for | On the Mac | On Linux |
|---|---|---|
| Sessions, the login shell, terminals, drafts, settings, chosen and dropped files | Shared code | The same |
| The window | The title bar of macOS with its buttons | No title bar of the system. The page draws the buttons that the desktop has (`gtk-decoration-layout`), at the end where it has them |
| Menus | The menu bar | None. Every command is in the page, with its key |
| Files that were copied | `NSPasteboard` | GTK's clipboard |
| Show a file, or open it as text | `open -R`, `open -t` | The file manager over D-Bus, or else the folder. The desktop's app for plain text |
| The fonts of the settings | AppKit | GTK |
| Dictation | The microphone of macOS, with the page of its settings when it is refused | `parecord` or `arecord`, which the package recommends. Nothing has to be allowed first |
| [Canvases](#canvases) | A tab of the panel | Not in the first version |
| The [browser](browser.md), the item in the menu bar, the quick window, Finder and Services, files dragged out | There | Not there, and the page does not offer them |

## The window
- **Its keys are those of the Mac app with `Ctrl` for `⌘`**: `Ctrl+N` starts a session and `Ctrl+Enter` sends. In a
  terminal of the panel `Ctrl` belongs to the shell, so there the app takes only what it has with `Shift`, such as
  `Ctrl+Shift+C` to copy.
- **One window and the settings**, as on the Mac.
- **It starts once.** A second start, also through [`servo app`](#carrying-servo) with a folder, goes to the window that is open.
  The first one is found over the session's D-Bus. Without that each start is an app of its own.
- **Closing the window ends the app and no session.** It asks only when a command runs in one of its terminals, which ends with it. The sessions go on in
  their hosts, which then [notify by themselves](detached-sessions.md#while-nobody-is-attached), and
  a question is treated as `session.on_ask_detached` says. The first time, a notification says so.
- **It comes back** with its size. Wayland does not let an app choose its place.
- **Whether it comes to the front** is the desktop's choice on Wayland, which may only mark it.
- **No icon in the panel.** GNOME, the desktop of Ubuntu, shows one only through an extension.

## Notifications

They come from the app itself, through the desktop's own service (`org.freedesktop.Notifications`). The events, the
delays, and one for each session at a time are those of the [Mac app](mac-app.md#notifications). While
the app runs, the sessions' hosts [leave this to it](detached-sessions.md#while-nobody-is-attached).

```
+--------------------------------------+
| Servo                                |
| Fix the parser                       |
| Needs you: permission                |
|                                      |
|   [ No ]   [ Open ]                  |
+--------------------------------------+
```

- **They hold the fixed line and the session's title**, and never a command, since a desktop may show
  them on a locked screen. Some desktops read marks in the text as links or bold. So those are written
  as plain text, and the title is one line.
- **`No` is offered for a permission only.** It refuses that one question. Everything else has `Open`.
  **Nothing can be approved from one**: no desktop on Linux promises to show the whole text, or that
  the owner is there.
- **A click opens the session.** On Wayland the desktop decides whether a window may come to the
  front, and may only mark it.
- **Where a desktop shows no buttons**, the click is left. The app asks the service what it can do.
- **A `No` that comes too late**, or in the first second, changes nothing.

## Carrying Servo

- **The package holds a `servo` of its own version**, the static one of the
  [release](distribution.md#what-a-release-holds), and puts `servo` and `servo-app` in `/usr/bin`.
  It uses the same `~/.servo` as the terminal. A `servo` that comes earlier on `PATH` goes on being
  the one for the terminal, and the app names it.
- **What [the Mac app does](mac-app.md#carrying-servo) holds here too**: two versions that meet, and
  the environment that is read from the login shell once, because a program started from a menu may
  lack it.
- **`servo app`** starts the `servo-app` beside this `servo`, or else the first on `PATH`, with the current folder. It says how
  to get it when there is none, and what to use instead where there is no desktop. Both are refused
  for the agent. Until the owner makes the app public, the help leaves it out, as [on the Mac](mac-app.md#servo-app).
- **WebKitGTK is the system's**, so the package asks for it and the system keeps it current.
- **A host that the app starts** has to live on when the app ends or is ended for its use of memory.
  On systemd it gets a scope of its own for that, which has to be tried.

## Security
Whoever holds the page's channel to the shell can approve commands. So this is part of the contract:

- **WebKit's sandbox is always on.** Tauri leaves it off on Linux and has no setting for it. WebKit has one for its environment, so the app
  starts itself once more with `WEBKIT_FORCE_SANDBOX=1`, and without the variables that turn the sandbox off or let an inspector in. Before the
  window opens it tries a sandbox, and then it looks whether the page's process has one. Where it can't start, the app says
  what is missing and ends. It never runs without it, and never as `root`.
- **Only the page can call the shell**, and only what `capabilities/` lists, as on the Mac. What Linux does not have is not in its list.
- **The window has no network.** Its policy is that of the Mac app, and its proxy refuses everything.
- **No other page is ever loaded in it**, no page opens a window, and a release has no developer tools.
- **The program takes one argument, a folder**, and ends on any other.
- **What the app keeps** is in `~/.local/share/dev.getservo.app`, readable only by the owner.

**WebKitGTK gets its security fixes late.** Ubuntu keeps its stable releases on the version 2.52 while
WebKit is at 2.54, and [says](https://ubuntu.com/security/CVE-2026-135055) that it can no longer move them. Servo can't change that. What the app can
do is show WebKit little that others wrote: a reply is drawn from a list of allowed tags, nothing is loaded from the network, and
no script but the app's own runs.

### Canvases
A [canvas](canvases.md) is a page with scripts that a model wrote. In WebKitGTK its locked frame runs in the same process as the app's
page (tried on Ubuntu 24.04). A hole in WebKit that is known and not yet fixed there would let it speak to Servo as the owner,
and the sandbox does not help against that.

So the first version has no canvases: the app does not tell Servo that it can show them, and then a session
[has no command for them](canvases.md). For the same reason the views of MCP servers are a line with the tool's name, as in the terminal. They follow once each has a web view and a process of its own with no way to the shell. Whether Tauri
can place such a view inside the window on Wayland has to be tried.

## Getting and updating it

| File | For |
|---|---|
| `servo-agent-app_<version>_amd64.deb`, `servo-agent-app_<version>_arm64.deb` | Ubuntu 24.04 and later, Debian 13 |

- **They are in each [release](distribution.md#what-a-release-holds)**, with their lines in
  `SHA256SUMS` and an attestation, built from the tag like the rest, as soon as the Mac app is
  public too. About 40 MB each, most of it `servo`, which is estimated from a try.
- **There is no `.rpm`.** RPM refuses packages without a signature since its version 6, and Fedora
  planned the same for its version 45. The owner chose not to keep a key.
- **Installing needs the administrator's password**, `sudo apt install ./servo-agent-app_...deb`.
- **The package brings a rule for AppArmor** that lets the app start WebKit's sandbox (`bubblewrap`), which Ubuntu
  blocks since 23.10 for programs without one. It is the rule that Ubuntu has for other WebKit browsers. The rule names one path. Another program of the
  owner's can still start the app in a way that uses its permission, as with every program that has
  such a rule.
- **A release candidate** has the version `0.15.0~rc.1` inside the package, or `apt` would take it for
  newer than `0.15.0`.
- **GNOME and KDE, on Wayland and X11**, are what it is tested on. Others may work.

**Updating:**

1. The app looks once a day with `servo update --check --json` of its own `servo`, by the rules of the
   [daily check](distribution.md#the-daily-check), and shows a line over the message field with `Install`, among the others
   [that wait for the owner](mac-app.md).
2. `Install` asks for the administrator's password through the system's own window (`pkexec`).
3. A small program that does only this, `/usr/lib/servo-agent-app/update`, then runs as `root`. It
   takes no argument. It is a short script, so that it can be read whole. It finds the newest stable release by itself, downloads the package and
   `SHA256SUMS` into a folder that only `root` can write, checks them, and gives the file to `apt`.
4. The line then has `Restart`. Until then the app works on. Sessions go on, as with the
   [Mac app](mac-app.md#getting-and-updating-it).

- **It installs only this package, for this processor, and newer than the one that is there.** Nothing
  comes from the owner's side. A program that ran as the owner could otherwise swap the file or name
  another one, and become `root`.
- **`servo` itself is never what runs as `root`** here. The
  password is asked for each time, and only in a session at this computer.
- **It keeps the rules of [`servo update`](distribution.md#servo-update)** for where a download may
  come from, with a limit of 200 MiB and 10 minutes.
- **It trusts what [`servo update`](distribution.md#what-this-trusts) trusts**, and here that weighs
  more: a package runs its scripts as `root`. Someone who takes over the GitHub account could do
  anything on the computer of whoever installs the update.
- **`servo update` leaves the app's `servo` alone** and says to update the app.
- **Without `pkexec`** the app shows the command, `sudo /usr/lib/servo-agent-app/update`, which is
  just as safe. Behind a proxy the update fails, since `root` does not have the owner's settings,
  and the app says to download the file by hand.

**Tauri's own updater is not used.** It wants a signing key, which the owner chose not to have.

## Failure modes

| What happens | What is seen |
|---|---|
| WebKit's sandbox can't start | A window of the system says so, names the AppArmor rule, and says to install the package again. The app ends |
| `servo rpc` ends or does not answer | As in the [Mac app](mac-app.md#failure-modes) |
| The page crashes | It is loaded again. What was in the field is there |
| The page hangs | The window closes after 3 seconds without an answer, and the app ends |
| No notification service | The app works and says in the settings that there are none |
| The password is refused, `apt` is busy, or the checksum differs | The old version stays, and the reason is shown |
| No keyring | Keys for models come from variables, as in [provider setup](provider-setup.md) |
| A graphics driver draws nothing, as [Tauri describes for NVIDIA](https://v2.tauri.app/develop/debug/linux-graphics/) | `WEBKIT_DISABLE_DMABUF_RENDERER=1` before `servo-app` helps, which the docs of the app say. Whether the app can find this out by itself is open |
| It is started over SSH or without a desktop | It ends with a line that names `servo` and [`servo web`](web.md#ssh) |

## Performance targets

None of these is measured yet.

| Metric | Target | Measured by |
|---|---|---|
| Opened to the list of 2,000 sessions | p95 at most 1.5 s | Interface test |
| Added to each piece of a reply, against `servo rpc` alone | p95 at most 2 ms | Interface test |
| Memory with one long session open | At most 400 MB, Servo's processes left out | Interface test |
| Processor use with nothing working | At most 0.5% | Interface test |
| A package | At most 60 MB | The release workflow |

## Testing

The page's tests are those of the [Mac app](mac-app.md#testing), and run in WebKitGTK already. A part of them runs once more as
the page sees Linux.

| Area | Cases | Where |
|---|---|---|
| Shell | Format, lint, and unit tests on Linux, beside those on a Mac | CI |
| The real app | On a virtual screen, driven through WebKit's own driver with a real `servo rpc` and a scripted model: a folder, a message, an answer, a terminal, the settings, a second start with and without a folder, closed while a session works | CI |
| Security | The sandbox's processes are there; no network from the page; a call that is not on the list; any argument but a folder; started as `root`; no `bubblewrap`; the variables that turn the sandbox off | CI |
| Notifications | Against a stand-in for the desktop's service: each event; `No` in time, too late, and for a question that is not a permission; a desktop without buttons; a title with marks, line breaks, and direction characters | CI |
| Packages | Installed, used, and purged on Ubuntu 24.04 and 26.04. On 24.04 it is checked first that no program gets a sandbox without a rule | CI |
| Packages | The same on Debian 13 and on ARM | By hand, before the first public release |
| Updating | The updater as `root` against a stand-in for the releases: from a candidate to its release; a wrong checksum; an older version and another package in the release; another site; an argument; variables that it must not read | CI |
| Updating | `Install` and `Restart` in the real app, with a stand-in for `pkexec`; a closed window for the password | CI |
| Updating | The real window for the password; a refused one; no `pkexec`; from one release to the next | By hand, before the first public release |
| Real desktops | GNOME and KDE on Wayland and X11, an NVIDIA card, two screens with different scales, Chinese and Japanese input, a screen reader (Orca) | By hand, before the first public release |

## Decisions

| Decision | Why |
|---|---|
| Tauri, as on the Mac | The owner's choice ([ADR-0189](../adr/0189-the-linux-app-is-the-mac-app-s-shell.md)). One shell for both, and a small package. The price is that WebKitGTK gets its fixes late |
| WebKit's sandbox through its environment | The owner's choice. Without it a hole in WebKit reaches the owner's files |
| No canvases at first | The owner's choice. They share a process with the page that can approve commands |
| The app starts `servo rpc`, and no server | A port and a sign-in protect against others who can reach the page. Here nobody can |
| A `.deb` from the release, and nothing else | The owner's choice. An installed package can bring the rule that WebKit's sandbox needs on Ubuntu. An `.rpm` and a repository would need a key that somebody keeps |
| `No` and `Open` in a notification | The owner's choice. Refusing is safe without seeing the command, and approving is not |
| The part that runs as `root` takes nothing from the owner's side | A file could be swapped between the check and the installation, and a version could be one with a known fault |
| The last window ends the app | The owner's choice. Sessions do not need it, and there is no place on GNOME to show that it still runs |

## Out of scope

- **The [browser](browser.md)**, which is a part of the Mac app ([ADR-0112](../adr/0112-the-browser-is-a-part-of-the-mac-app.md)).
- **`.rpm`, AppImage, Flatpak, Snap, and the AUR**, and a package repository. Fedora, Arch, and
  others have the terminal and [`servo web`](web.md).
- **Starting at login, a global shortcut, and a quick window.** Tauri's shortcuts work only on X11, and on Wayland support differs
  between desktops.
- **The app for Windows** (`F161`).
