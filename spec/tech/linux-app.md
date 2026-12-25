---
type: Technical Spec
title: Linux app
description: "The planned Linux app: the page of the web interface in an Electron window that starts servo rpc by itself, with notifications, a .deb package, updates, and later the browser canvas."
tags: [spec, tech, desktop, web, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Linux app

**Status**: Approved by the owner on 2026-12-24, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F160`, `F167`) · **Decisions**: [ADR-0088](../adr/0088-the-linux-app-is-electron-and-needs-no-server.md), [ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)

The [web interface](web.md) in a window of its own: an entry in the menu, notifications that open the
right session, files that can be dropped in, and nothing to start or sign in to first.

It is the same page, built once. This document has only what the app adds. The owner chose Electron, a
`.deb` package without a signature, what a notification can do, and that the browser canvas comes as a
second step.

## How it is connected

```
page  <-- message port -->  app  <-- stdin and stdout -->  servo rpc  <-->  a host for each session
```

- **The app starts `servo rpc` by itself**, as the [Mac app](mac-app.md) does, one for each window,
  and passes its messages to the page unchanged. The page knows two ways to be connected, a
  WebSocket and this one, and everything after that is the same. One more is for the app itself,
  which watches the sessions for its notifications.
- **There is no `servo web`, no address, and no sign-in.** The page is not on a port, so what
  [guards the web interface](web.md#security) against other sites and other accounts has nothing to
  do here.
- **The page comes from the app's own files**, at the address `servo-app://page/`.
- **`servo web` can run beside it**, for a phone. Both show the same sessions.
- **A session is opened with `on_lost: "detach"`**, as the web interface does, and the app says
  `bye` when it is closed or ended by the system. So no way of losing the app stops a session.
- **The page asks the app for a few things**, and nothing else is passed on:

| The page asks for | What the app does |
|---|---|
| A folder | The system's own dialog, in place of `folders.list` |
| A link | Opens `http`, `https`, and `mailto` in the owner's browser, after the page's own rules |
| A file or folder of a session | Shows it in the file manager |
| A window | Opens one more, on a session or empty |
| A canvas | Makes its view, places it, hides it, closes it, and passes on its messages |
| How things are | An update that was found and `Install`, whether notifications work, and what the login shell did not give |

What the page has for browsers only is hidden: signed-in browsers and push.

## The window

- **It behaves as the web interface on a wide screen.** What the browser keeps for itself there
  belongs to the app here, so its keys are those of the Mac app with `Ctrl` for `Cmd`: `Ctrl+N`
  starts a session and `Ctrl+J` goes to a card.
- **Several windows** can be open, each on a session. The app opens where it was left.
- **It starts once.** A second start, also through [`servo app`](surfaces.md) with a folder, opens a
  window in the one that runs.
- **Closing the last window ends the app and no session.** It does not ask. The sessions go on in
  their hosts, which then [notify by themselves](detached-sessions.md#while-nobody-is-attached), and
  a question is treated as `session.on_ask_detached` says. The first time, a notification says so. A
  session is stopped with its own menu.
- **A window has a session in view while it has the keyboard.** After 60 seconds hidden, or 10
  minutes without the keyboard, it becomes a [preview](web.md#what-the-server-does). The second is
  there because Wayland does not say when a window is hidden.
- **It comes back** with its windows, their sizes, and their sessions. Wayland does not let an app
  choose their places.
- **No icon in the panel.** GNOME, the desktop of Ubuntu, shows one only through an extension.
- **Files** are attached by dropping and pasting, with the kinds and limits of [terminal
  attachments](terminal-attachments.md#what-can-be-attached), as in the web interface.

## Notifications

They come from the app itself, through the desktop, and not through a push service. The events, the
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
- **Where a desktop shows no buttons**, the click is left.
- **A `No` that comes too late**, or in the first second, changes nothing.

## Carrying Servo

- **The package holds a `servo` of its own version**, the static one of the
  [release](distribution.md#what-a-release-holds), and puts `servo` and `servo-app` in `/usr/bin`.
  It uses the same `~/.servo` as the terminal. A `servo` that comes earlier on `PATH` goes on being
  the one for the terminal, and the app names it.
- **What [the Mac app does](mac-app.md#carrying-servo) holds here too**: two versions that meet, and
  the environment that is read from the login shell once, because a program started from a menu may
  lack it.
- **`servo app`** starts `servo-app`, and says where to get it when there is none. Both are refused
  for the agent.
- **A host that the app starts** has to live on when the app ends or is ended for its use of memory.
  On systemd it gets a scope of its own for that, which has to be tried.

## Security

Electron gives a page more than a browser does unless it is told not to, so this is part of the
contract:

- **Only the page itself can speak to Servo.** Whoever holds that channel can approve commands. The
  app gives it once for each load to the top frame of `servo-app://page/`, and checks for each
  message which view, frame, and address it came from. A canvas gets another channel, for its own
  messages only, and cannot load anything from `servo-app://`.
- **Every page runs in Chromium's sandbox**, with no Node in it. The app never starts without the
  sandbox, and never as `root`. It says what is missing instead.
- **The app's window has no network.** Its policy is that of the [web interface](web.md#security)
  without any connection. A policy alone does not stop names from being looked up or connections
  from being prepared, so its proxy refuses everything as well, also for this computer, and no name
  is looked up.
- **Every permission is refused**, which Electron would grant by itself: camera, microphone, location,
  screen, and the rest. Writing to the clipboard after a click is allowed.
- **No other page is ever loaded in it**, no window is opened by a page, and there are no developer
  tools in a release.
- **It takes one argument, a folder**, and ends on any other before Chromium starts. Chromium knows
  an argument that opens a port with full control of the page. The switches of the build that turn
  the app into a plain Node, or read options from the environment, are off.
- **What the app keeps** is in `~/.servo/app/`, mode `0700`: window sizes and Chromium's own files.
  The sandbox denies commands reading and writing it, once there is one.

**Until Servo has a sandbox on Linux (`F39`), the model's commands run with all of the owner's
rights.** They can control this app as they can everything else the owner runs, and could catch a
password that is typed on this desktop. [Permissions](permissions.md) are the only limit then, and
the first start says so.

### Canvases

[Pages and panels](canvases.md) are there from the start, since the page has them. In the app each
gets a view of its own, as in the Mac app and unlike in a browser: its own store that is thrown
away, and a proxy that refuses what was not allowed, this computer included. Chromium is told to
connect directly to nobody (WebRTC). So the two gaps that the web interface has should be closed
here. This is not tried yet, and the [frame's test](canvases.md#testing) has to show it before the
app says so.

## Getting and updating it

| File | For |
|---|---|
| `servo-agent-app_<version>_amd64.deb`, `servo-agent-app_<version>_arm64.deb` | Ubuntu 24.04 and later, Debian 13 |

- **They are in each [release](distribution.md#what-a-release-holds)**, with their lines in
  `SHA256SUMS` and an attestation, built from the tag like the rest. About 130 MB each, which is not
  measured yet.
- **There is no `.rpm`.** RPM refuses packages without a signature since its version 6, and Fedora
  planned the same for its version 45. The owner chose not to keep a key.
- **Installing needs the administrator's password**, `sudo apt install ./servo-agent-app_...deb`.
- **The package brings a rule for AppArmor** that lets the app use Chromium's sandbox, which Ubuntu
  blocks since 23.10 for programs without one. The rule names one path. Another program of the
  owner's can still start the app in a way that uses its permission, as with every program that has
  such a rule.
- **A release candidate** has the version `0.15.0~rc.1` inside the package, or `apt` would take it for
  newer than `0.15.0`.
- **GNOME and KDE, on Wayland and X11**, are what it is tested on. Others may work.

**Updating:**

1. The app looks once a day with `servo update --check --json` of its own `servo`, by the rules of the
   [daily check](distribution.md#the-daily-check), and shows a line with `Install`.
2. `Install` asks for the administrator's password through the system's own window (`pkexec`).
3. A small program that does only this, `/usr/lib/servo-agent-app/update`, then runs as `root`. It
   takes no argument. It finds the newest stable release by itself, downloads the package and
   `SHA256SUMS` into a folder that only `root` can write, checks them, and gives the file to `apt`.
4. The app says that it has to start again. Until then an open window works on, and a new one, or one
   that crashed, asks for that first. Sessions go on, as with the
   [Mac app](mac-app.md#getting-and-updating-it).

- **It installs only this package, for this processor, and newer than the one that is there.** Nothing
  comes from the owner's side. A program that ran as the owner could otherwise swap the file or name
  another one, and become `root`.
- **`servo` itself is never what runs as `root`** here, and refuses to be started that way. The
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

**Chromium has to be kept current.** Each Electron version is maintained for about half a year, and
a new one comes about every two months. The app uses the newest or the one before. A workflow looks
once a day for a new version with security fixes and tells the owner, since only a release of Servo
brings it to anyone. A release fails when its Electron is no longer maintained.

## The browser canvas

`F167`, after the app and after the [browser canvas](browser.md) of the Mac app. The plugin with all
the rules is the same. The app does the part that the Mac app does:

- **A tab is a view of its own** in the window, with Chromium's developer protocol through Electron
  and without a port.
- **Each profile has its own store and its own proxy**, as [there](browser.md#how-it-is-held-to-this),
  with the exception for this computer taken away.
- **Sign-ins last until the app ends**, until `F39`. Without a sandbox a command could read them
  from the disk, so they are not written there. After that they are kept as on the Mac, encrypted
  with a key in the desktop's keyring, which Electron does only when a switch of the build is on.
- **Nothing is downloaded for it**, and Chromium is updated with the app. The mark for an old one
  counts from the date of the Electron version.

## Failure modes

| What happens | What is seen |
|---|---|
| Chromium's sandbox cannot start | A window of the system says so, names the AppArmor rule, and says to install the package again. The app ends |
| `servo rpc` ends or does not answer | As in the [Mac app](mac-app.md#failure-modes) |
| The page crashes | It is loaded again. What was in the field is there |
| No notification service | The app works and says in the settings that there are none |
| The password is refused, `apt` is busy, or the checksum differs | The old version stays, and the reason is shown |
| No keyring | Keys for models come from variables, as in [provider setup](provider-setup.md) |
| A graphics driver draws nothing | After two crashes of the graphics process the app starts without it, and says so |
| It is started over SSH or without a desktop | It ends with a line that names `servo` and [`servo web`](web.md#ssh) |

## Performance targets

None of these is measured yet.

| Metric | Target | Measured by |
|---|---|---|
| Opened to the list of 2,000 sessions | p95 at most 1.5 s | Interface test |
| Added to each piece of a reply, against `servo rpc` alone | p95 at most 2 ms | Interface test |
| Memory with one long session open | At most 400 MB, Servo's processes left out | Interface test |
| Processor use with nothing working | At most 0.5% | Interface test |
| A package | At most 150 MB | The release workflow |

## Testing

The page's own tests are those of the [web interface](web.md#testing), and run once more with the
app's connection.

| Area | Cases |
|---|---|
| Journey | Installed on a clean system, opened from the menu, a folder, a provider, a message, an answer, a file dropped in, notified and opened from that, closed while it works, and opened again from the menu |
| Shell | A second start, with and without a folder; several windows at once, each with a question; ended by the system and killed, for each `on_disconnect` and `on_ask_detached`; a window hidden and one without the keyboard; no network from the page by any way of the [frame's test](canvases.md#testing); each permission; the channel asked for by a canvas, by a frame, and by another address; each message that is not on the list; the switches of the build; any argument but a folder; started as `root` |
| Notifications | Each event; `No` in time, too late, and for a question that is not a permission; a desktop without buttons; two at once; a title with marks, line breaks, and direction characters; one and not two for a session that nobody has open; GNOME and KDE, on Wayland and X11, by hand for each release that changes it |
| Packages | Each file on each system it names, both processors; the sandbox on with Ubuntu's rule in force; purged, with nothing left but `~/.servo` |
| Updating | From the version before, and from a candidate to its release; a wrong checksum; an older version and another package in the release; the program started with an argument; `servo` started through `pkexec`; a refused password; no `pkexec`; a proxy; a new window before the restart; sessions that work go on |
| Servo inside | Another `servo` on `PATH`, older and newer; a login shell that hangs |
| Input | Chinese and Japanese input, on Wayland as well; two screens with different scales; a screen reader (Orca) |
| Browser canvas | The table of the [browser canvas](browser.md#testing), with this app; nothing of a sign-in on the disk |

## Decisions

| Decision | Why |
|---|---|
| Electron | The owner's choice. It brings a Chromium that its maker patches. The system's own web view (WebKitGTK) is no longer updated in time: Ubuntu says it cannot move its stable releases to new versions, and Debian 12 ended support in April 2026 |
| The app starts `servo rpc`, and no server | A port and a sign-in protect against others who can reach the page. Here nobody can |
| A `.deb` from the release, and nothing else | The owner's choice. An installed package can bring the rule that Chromium's sandbox needs on Ubuntu. An `.rpm` and a repository would need a key that somebody keeps |
| `No` and `Open` in a notification | The owner's choice. Refusing is safe without seeing the command, and approving is not |
| The browser canvas as a second step | The owner's choice. The window is of use without it |
| The part that runs as `root` takes nothing from the owner's side | A file could be swapped between the check and the installation, and a version could be one with a known fault |
| The last window ends the app | Sessions do not need it, and there is no place on GNOME to show that it still runs |

## Out of scope

- **`.rpm`, AppImage, Flatpak, Snap, and the AUR**, and a package repository. Fedora, Arch, and
  others have the terminal and [`servo web`](web.md).
- **Starting at login, a global shortcut, and a quick window.** On Wayland a program may ask for a
  shortcut only through the desktop, and support differs.
- **The app for Windows** (`F161`), which is meant to be this one.
- **Checking spelling.** Electron would load its word lists from Google.
