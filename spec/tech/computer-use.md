---
type: Technical Spec
title: Computer use
description: "The planned computer command: how the model opens, reads, and uses a Mac app or an iOS app that the session built, where that app runs, how the owner turns it on and stops it, what the owner is asked, which macOS permissions it needs, and what a prototype showed and has yet to show."
tags: [spec, tech, desktop, security, permissions]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# Computer use

**Status**: Proposed. The owner chose on 2026-12-30 what it is for first, that only `/computer-use` turns it on, that `Esc` twice stops it, that pictures are small unless the model asks for more, and that the spec comes before a prototype. Nothing is built. Of the screens, the owner chose the mark on the window on 2026-12-31. A [prototype](#what-the-prototype-showed) answered some of the [open questions](#what-a-prototype-has-to-show), and the others can still change the design · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F225`) · **Decision**: [ADR-0169](../adr/0169-the-model-uses-the-apps-that-a-session-builds.md) (proposed) · **Builds on**: [Browser canvas](browser.md), [Executors](executors.md), [Permissions](permissions.md)

The model changes a Mac app and cannot see what came of it. With this it starts the app that it built, reads its window, clicks through it, and
sees the mistake. It does for apps what [`browser`](browser.md) does for pages.

**The first version is for what a session builds**: an app below the project, and an app in the iOS Simulator. Every other app is refused.

## Turning it on

**The owner types `/computer-use` in each session that should have it.** No session has it by itself, and no setting changes that.

- **From the next request on** the model has the `computer` command, in [a message after the owner's](agent-loop.md#a-command-that-comes-and-goes), as with `browser`. Before that
  the model does not know of it, and it costs nothing.
- **`/computer-use off`** takes it away again and closes the session's apps. So does the end of the session. One that is resumed or forked starts without it.
- **Only the owner can type it.** The model cannot, and neither can a skill, a hook, or a workflow. When a task needs it, the model does not know to ask.
- **The first time** it explains the two [permissions of macOS](#how-it-is-built) and opens the right place for each. Nothing is asked for before that.
- **In the terminal and the web interface** it says that this works in the Mac app.

## Stopping it

**`Esc` twice stops Servo at once, whichever app is in front.** It works from the first `computer` step of a turn until the turn ends.

- **The turn ends**, as when it is interrupted in the Mac app: the step is broken off, what is left of the line does not run, and a key or a mouse button that is held down is let go.
  Nothing more is sent to the app after 100 ms.
- **Servo then waits for the owner's next message.** The session keeps the command, and the app stays open.
- **Twice means within half a second.** The app in front gets both keys as well, since Servo only listens. It notices `Esc`, and neither keeps nor passes on any other key.
- **What the model presses does not count**, or it could not close two dialogs in a row.
- **No step runs while Servo cannot hear the keys.** macOS hides them from other programs while a password is being typed anywhere. Steps wait for that to end, and are refused
  when Servo may not listen at all.
- **While an app is in use** the Mac app says which one, that `Esc` twice stops it, and has a button for the same.
- **The window itself is marked** while Servo uses it, so that the owner sees at a glance which one it is, also when several apps are open. The mark follows the window, is not in the
  model's pictures, lets clicks through, and goes when the turn ends.
- **The mark is a light on the window's edge**, the one that moves around the [message field](mac-app.md) while Servo works, and stands still when macOS is set to reduce motion. A bar below the window says what Servo just did,
  that `Esc` twice stops it, and has `Take over`. While the owner has the app, the edge is amber and the bar has `Give back`.

## The command

One line for the model, in a session where the owner turned it on.

```text
computer open <path> [--simulator [DEVICE]] [-- ARGS]   start an app that was built here
computer apps                          the apps that this session started, and their windows
computer read [--all] [--find TEXT]    the window as text, with a short name for all that can be used: e1, e2
computer click <ref> [--right|--double]
computer type <ref> <text> [--clear] [--enter]
computer press <key>                   such as Enter, Escape, Command+S
computer scroll <ref>|up|down
computer menu <item> ...               choose from the app's menu, such as: computer menu File Export
computer wait --text T | --gone T [--timeout S]
computer picture [<ref>|--area X,Y,W,H] [--full]
                                       the window or one part of it, small, or in full resolution
computer click --at <x>,<y>            a place in the last picture
computer size <width>x<height>
computer hand-over <why>               let the owner do something, and wait
computer close
```

- **Text comes first.** macOS describes a window as a tree of buttons, fields, and labels, the one that VoiceOver reads. Reading it costs less than
  a picture, is exact, and works for a model that cannot see.
- **A picture is for how a window looks**, and for what the tree leaves out, such as a drawing area or a game. How large it is, is [below](#pictures). A model that cannot see gets an
  error that names `computer read`.
- **`--at` is a place in the last picture**, in its pixels, from the top left, whether it was small, full, or of one part. Its answer said how large it is. Servo converts the place to the
  screen, and refuses it when the window has moved, changed its size, or changed what it shows there.
- **Every step answers with what changed**, in at most 300 tokens. `read` is at most 4,000 tokens unless `--all` is given.
- **Several steps fit into one line** with `&&`, and the first that fails stops the rest.
- **A short name is good until the window changes under it.** After that the step fails and says to read again. It never clicks something else.
- **What it prints is [redacted](visibility.md)**, and its first line says that the text is the app's and not the owner's.
- **Exit codes**: `0` done, `1` failed, refused, or answered with no, `2` used wrongly.
- **Its help names better ways first**: the project's own tests, and `browser` for a web page.

It is a command of Servo's own and no vendor's tool, so that every provider has the same one. Why is in the
[decision](../adr/0169-the-model-uses-the-apps-that-a-session-builds.md#alternatives-considered).

### Pictures

A picture stays in the conversation, so it is paid for again with every request, at the lower price of the cache. The model needs few details to find its way, and many to judge a small one.

| | What the model gets | About, for Claude |
|---|---|---|
| `computer picture` | The window, at most 800 pixels on its longer side | 600 tokens |
| `computer picture --full` | The window, at most 1,568 pixels | 2,100 tokens |
| `computer picture e7 --full`, or with `--area` | That part in all its pixels, up to the same size | What its size costs |

- **The numbers are for a window of three to two.** The 800 is a first guess, to be [measured](#what-a-prototype-has-to-show): too small, and the model asks twice or misses what it clicks.
- **The answer says how much smaller the picture is than the window**, and names `--full` and `--area` when it is.
- **`--area` is in the pixels of the last picture**, as `--at` is, so the model can look closer at what it just saw.
- **A window larger than 1,568 pixels has its full resolution only in parts.** The answer says so.
- **No step sends a picture by itself.**
- **Pictures are never taken out of the conversation** to save tokens. That would lose the provider's cache, and Claude's current models refuse their earlier thinking after it.
- They are [handed over](browser.md#pictures-for-the-model) as the browser's are, at most 4 for each `bash` call.


## Where it works

- **In the [Mac app](mac-app.md) only.** A session has the command while the app has it open and the owner has [turned it on](#turning-it-on).
- **`servo run`, automations, and agents do not have it.**
- **Only the model's own line can use it** (`Command::model_only`), so a script or a package in the sandbox is refused. As [with `browser`](permissions.md#how-a-command-is-decided), one can at most use up the call that the model wrote, word for word.
- **It works in the background.** It never brings an app to the front, moves the pointer, or takes the keyboard's focus. What an app does only in
  front fails, and the answer says so.
- **While the screen is locked** every step fails and says so.
- **One step at a time** on the whole Mac, whichever session it is from.

## Which app

`open` takes the path of an app or a program below the project, or below the session's worktree, with links followed first. Nothing else can be opened, and
a session can use only what it opened. An app is known by its process, and by when that started, so another copy of the same app is out of reach.

**What Apple signed and Servo itself are refused**, wherever they lie. That catches a mistake and is no boundary, because a copy can be signed anew.

**`open` is decided by the [permission rules](permissions.md) as well**, as if the model had run that program itself, whether it runs contained or not.

### Where it runs

An app that the model built is a program that the model wrote. macOS would give it all of the owner's rights, and the
[sandbox](executors.md#macos-containment) would mean nothing if one command could start it like that. So `open` starts it contained, and asks before anything else.

| | The app | The owner |
|---|---|---|
| **Contained** | Runs under the limits of the session's commands for files and the network, and can also show windows | Is not asked |
| **Outside** | Runs with the owner's rights, as a double click would | Is asked |

- **Contained works for native apps, and not yet for apps that draw with web pages**, such as Tauri's: [their controls could not be read reliably](#what-the-prototype-showed). An app that brings Apple's App Sandbox along probably cannot run inside another one, and one that needs
  the keychain will not find it.
- **Any program below the project can get these limits**, so they are held as narrow as the others. Nothing is opened that reaches the clipboard, other programs' windows, or keys that are
  typed elsewhere, or that has macOS start a program. An app that needs one of these is not contained.
- **Only an app can run outside**, and never a script or a plain program. One that is signed by a stranger is refused there, since a copy may keep what the owner once allowed the original.
- **The Simulator counts as outside**, because an app in it is an ordinary program of this Mac. Servo makes a device for the session, and the model reaches only that device's screen: not the
  Simulator's menus, and no other device.
- **Without a sandbox** (`sandbox.mode: "none"`) every app runs outside. The permission rules still apply, and there is no further question.

```
  Run Notes.app outside the sandbox?

  build/Debug/Notes.app --demo, built 2 minutes ago
  It cannot start inside: it uses the App Sandbox.
  The model wrote this app or could have. It gets your rights: your files, your network, your keychain.
  It can also load code that is not in this build.

    No
    Yes, this build
```

- **It is asked in every permission mode**, `all` and `auto` included. No rule about commands, no hook, and no reviewer can answer it with yes.
- **"This build" is the content of the app and its arguments**, for this session. When either changes, it is asked about again.
- **What the owner allows is what starts.** Servo first copies the app to a place that no command can write, refuses links that lead out of it, and asks about the copy. It checks the copy again before every start,
  because an app that runs outside could change it.
- **What such an app starts or changes stays** after the session, and `/undo` does not bring it back.
- **An owner who never types `/computer-use`** is never asked.
- **While nobody is there** it follows [`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached).
- **A project's config can turn the command off**, and never allow anything.

## What stays with the owner

| Step | What happens |
|---|---|
| Any key while a password field has the focus | Refused. The model is told to hand over |
| A question of macOS, such as for the camera or a folder, or for a password | Not read, not shown, and not answered. The step says that one is open |
| The panels to open and save a file | The owner's in the first version. They belong to macOS and can reach any file |
| Copying, cutting, and pasting, with keys or from the menu | Refused, as the clipboard is the owner's. An app outside can still read it by itself |
| The Apple menu and Services | Refused. They act in other programs |
| Any other window, also behind or in front of the app's | Not in a picture |

- **The owner takes over** by clicking or typing in the app's window, or with a button in the Mac app. The model waits, and can neither read nor take a picture, until it is given back
  as in the [browser](browser.md#taking-over).
- **`computer hand-over`** asks for it, with the model's words.
- **The app gets what the owner types into it**, and the model may have written that app. The hand-over says so, and advises against a real password.
- **When the session ends** its apps are closed.

**This limits, and does not prevent.** A field that does not say that it is for a password is an ordinary one, and text in a window can try to lead the model. An app that the model
wrote can show any text at all.

## How it is built

```
model -- bash -- session's host -- Mac app -- helper -- the app
                 decides, asks,                 holds the macOS
                 starts it contained            permissions
```

- **The host decides and asks**, as for the browser, and starts a contained app through the executor. The [`canvas` plugin](canvases.md) carries the
  command to the app, with calls like `browser.offer`, `browser.run`, `browser.cancel`, and `browser.ask`. The host names the process that a step may use, and the
  helper checks it before each step.
- **A helper of its own holds the permissions**: a small program inside `Servo.app` with its own name and signature. macOS counts what a program starts as
  part of that program, so a permission of the Mac app could reach the commands of its sessions.
- **The helper starts nothing.** An app outside is started so that macOS counts it as a program of its own, and never as a part of the helper or of Servo.
- **The helper obeys only the Servo app.** It checks that the main program of `Servo.app` is calling, by what macOS says about
  the connection, and not by a process number or the signing team alone: `servo` is in the same bundle, and commands can run it. It holds each step to the process, and its start, that `open`
  registered. No command in the sandbox can reach it, and it goes when the app goes.
- **It needs two permissions**: to control apps, and to record the screen. It also has to notice `Esc`, which may need a third.
- **The first picture is taken while the owner sets it up.** macOS shows a second question then, on top of the permission in System Settings, and it comes to the front.
- **The rest of the app gets no permission by it**, and no command of the model does.

### macOS 27.3

From this version on the first permission is under `System & App Protection Override`, for chosen apps or for the whole Mac.

- **Servo asks for chosen apps** where that works, so that macOS holds it to them as well.
- **It may not work well enough.** Claude Code's documentation [says](https://code.claude.com/docs/en/computer-use) that it cannot click or type reliably that way. A
  developer [reports](https://developer.apple.com/forums/thread/866283) that an app in Apple's sandbox could not read the one app it was allowed.
- **An app that is built again** may count as a new one. Then the owner would have to choose it each time, and the whole Mac would be the only way that is usable.
  **That is the owner's decision**, once the prototype has shown it.

### What drives an app

Not decided. Either way it needs packages that the owner has to approve.

| | [Cua Driver](https://github.com/trycua/cua/tree/main/libs/cua-driver) | Our own |
|---|---|---|
| What it is | An open source driver in Rust, under MIT, made for this | The parts that this page needs |
| For it | Works in the background, and follows each new macOS | Small, and nothing in it that Servo does not use |
| Against it | Large and quick to change. Its program has telemetry, which must not come along. It takes calls from any program of the same user, so the helper needs a check of its own in front of it | Needs a second exception to the rule against [`unsafe` code](../adr/0157-the-mac-app-has-one-crate-with-unsafe-code.md), and clicking in the background needs parts of macOS that Apple does not document |

## What it does to Servo's promises

[Servo security](../SECURITY.md) changes in the pull request that builds this, with the owner's approval:

1. **The promises for the sandbox hold for a contained app**, which is one more program that a command of the model starts. Showing windows opens more of macOS, to any program
   that the model starts this way. What that lets it reach is part of the prototype.
2. **An app outside is not held by them.** This is a new exception, for one build in one session, by the owner's answer only.
3. **It adds one question**, `Run this app outside the sandbox?`. It survives the list there: the app is contained first, and asked about only when that fails.
4. **With nobody there** no app gets out that the owner had not already allowed.

## What the prototype showed

Tried on 2026-12-31 on the owner's Mac with macOS 26.6.2 and Cua Driver 0.87.0, in code that is not in this repository. Two test apps with the same controls, one in SwiftUI and one with a page in
WebKit, which is what Tauri draws with, ran under a copy of the main rules that commands have.

| | Outside the sandbox | Contained, SwiftUI | Contained, WebKit |
|---|---|---|---|
| Shows its window | Yes | Yes, with more services of macOS open. With the rules of today it ends at the start | Yes, with `com.apple.nsurlsessiond` open as well |
| A picture of it, in the background | Yes | Yes | Yes |
| Reading its controls | Yes | Yes, once `com.apple.tccd.system` is open | **Not reliably.** The same rules worked once and failed once |
| Clicking and typing by name | Yes, about 0.1 s each | Yes, 0.1 to 0.15 s each | Not tried without the controls |
| Reads the clipboard, writes to the home folder, starts another program | Yes | No | No |

- **A contained app sees that other windows exist**, and the titles of two to four of them. The services that a window needs open this, and it is to be closed or accepted.
- **`Esc` twice was heard** each of five times, in Finder, a browser, a terminal, and Claude, 147 to 175 ms apart, with the permission to control apps alone. The one that came while the driver ran
  ended it. A press that the driver sent to a window did not reach the listener.
- **Servo's own identity must not hold the permissions.** macOS counts an app that Servo starts as part of Servo.
- **Any program outside the sandbox could use the driver** through its socket, without a permission of its own. One in the sandbox could not reach it.
- **The app believes it is in front** when it gets a click, although another one is.

**Not known**: why the controls of a contained web page come and go. Each set of rules has to run about ten times, beginning with none and with a page outside the sandbox, to tell
whether the rules, WebKit, or the driver is the cause. `nsurlsessiond` downloads for other programs from outside the sandbox, and whether an app can get around the rules for files
and the network through it, or through WebKit's own processes, is not tried either.

## What a prototype has to show

Before anything is built, in code that is thrown away. Each says what is left of it:

1. Can an app run contained and show a window, and what can it reach through that? **Yes for SwiftUI.** Left: reading the controls of a web page as in Tauri, an app in Electron, and what gets out
   through `nsurlsessiond` and WebKit's processes.
2. Do reading, clicking, typing, and pictures work in the background? **Yes, with permission for the whole Mac.** Left: with chosen apps, which needs macOS 27.3.
3. Does the permission outlast a new build of the app? Open, and needs macOS 27.3.
4. Do the helper's permissions stay with it? **In the sandbox, yes. Outside, only with a check of our own.**
5. Does the Simulator show an iOS app's own buttons and labels as text, and can an app be put into it and used without coming to the front? Open.
6. Can the helper tell the owner's `Esc` from its own, and hear it in every app? **Yes in the four that were tried.** Left: while a password is typed, and the owner's click in the window.
7. How small can a picture be before models miss what they click or ask for it again? Open. It is tried at 640, 800, and 1,024 pixels.
8. How often do models of three vendors do a set of 20 tasks right, by name and by `--at`? Open. This costs money, so the owner approves it first.

For an app that cannot be used contained, the question comes for every new build. The owner then decides whether that is worth having, or whether one answer may cover every build in a session. That
would let the model run anything outside the sandbox until then, against two rules in [Servo security](../SECURITY.md).

## Failure modes

| What happens | What is seen |
|---|---|
| A permission is missing or was taken back | The step fails and names it. The Mac app shows how to give it |
| The Mac app is not running, or quits | The command fails and says so. Contained apps are closed |
| The app crashes | The step says so, with the last lines of what it printed, and where the crash report is |
| A window has no tree, or an empty one | `read` says so and names `picture` |
| The app hangs | A step waits up to 10 seconds, then answers with what is there and says that it hangs |
| Two windows, or a dialog over one | `read` lists them and takes the one in front. A step on another names it |
| The build changes between the question and the start | Refused, and asked again |

## Testing

A small app of the tests' own, with every kind of control, runs on GitHub's Mac if the permissions can be given there. The rest is tried by hand and noted.

| Area | Cases |
|---|---|
| Journey | An app is built, opened, and clicked through, a wrong label is found and corrected, and the new build shows it |
| Which app | Below the project, in a worktree, through a link that leads out, a copy of Terminal, Servo, a plain program, one that another session started, a process number that was used again |
| Contained | Each promise of the sandbox, tried by the app itself: files, keychain, other windows, the clipboard, a program that it starts |
| Turning it on | A new session, a resumed one, and a fork; typed by a skill, a hook, and the model; off during a step; the first time, with each permission refused; in the terminal and on the web |
| Stopping | `Esc` twice with each kind of app in front, during each step, in a line of several, with a key held down, and while an app hangs; pressed by the model; once; too slowly; while a password is typed elsewhere |
| The mark | On the right window, while it moves, under another window, on a second screen, and in full screen; not in a picture; gone after `Esc` twice, a crash, and the end of the turn |
| Pictures | A small, a large, and a very narrow window; `--full` and `--area` of each; `--at` after each kind; a screen with double resolution |
| The question | Every permission mode; a rule, a hook, and a reviewer that allow; each answer; other arguments; a new build; a link that leads out of the app; a file changed after the answer; nobody there; a project's config |
| Steps | Each on ordinary, covered, disabled, and hidden controls; stale names; `--at` after the window moved; an empty tree; text that tells the model what to do |
| The owner's | A password field, a question of macOS, both file panels, the clipboard by key and by menu, taking over during a step |
| Helper | A stranger's connection, one from a command, an app that was not allowed, quitting |

## Out of scope

- **Other apps of the owner's.** They come later, if this works well, with a question for each app. Terminals, editors, Finder, browsers, password managers, and System Settings
  stay refused then too, because using one gets around the sandbox or the browser's rules.
- **A virtual Mac.** It would be the strongest limit, and takes tens of gigabytes.
- **The terminal and the web interface.** In a terminal the permission would belong to the terminal, and so to all that runs in it.
- **Coming to the front**, the whole screen, dragging, and recording steps to repeat them.
- **Linux and Windows.**
