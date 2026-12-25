---
type: Technical Spec
title: Mac app
description: "The planned native Mac app: its window, how a conversation is shown and driven, approvals, notifications, the menu bar and quick window, how it carries and updates Servo, and what comes in the release after the first."
tags: [spec, tech, desktop, macos]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Mac app

**Status**: Approved by the owner on 2026-12-24, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F66`, `F67`, `F86`, `F158`) · **Decisions**: [ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md), [ADR-0062](../adr/0062-a-session-has-its-own-host.md)

The terminal shows one session well. It cannot keep every session in view, tell the owner about one
while they work elsewhere, or show changes and pictures as a window can. This app does, and is
complete enough to work in all day. The terminal stays, and both show the same sessions at the same
time.

It is written in Swift for macOS 26 and later, and reaches Servo only through [`servo rpc`](rpc.md).

The owner approved what the first release holds, how it asks, what a notification can do, and how it
is released, as below. A change to one goes back to the
owner before it is built.

## The window

```
+--------------+---------------------------------+--------------+
| Needs you    |  Fix the parser        model v  |  Changes     |
|  Billing     |  ~/servo  main      $1.84  auto |  Agents      |
| Working      |                                 |              |
|  API     12m |   conversation                  |              |
| Finished     |                                 |              |
|  Docs        |                                 |              |
| ~/web        |                                 |              |
|  Login test  |  +---------------------------+  |              |
|              |  | message                   |  |              |
+--------------+--+---------------------------+--+--------------+
```

- **The sidebar** has every session: `Needs you`, `Working`, `Finished`, and `Idle` across projects,
  then each project with its saved ones. The groups, their order, and each row's line are those of
  the [sessions screen](sessions-screen.md). A search field at its top finds sessions, and what was
  said in them once `F23` ships. A context menu renames, archives, keeps, stops, marks as seen, and
  deletes. A project shows its 10 latest saved sessions, and the rest on a click. Rows do not move
  while the pointer is over the sidebar.
- **`Cmd+N` starts a session**, in the project of the one in view or in a folder that is chosen. So
  does the button over the sidebar. Nothing is stored before the first message, as in the terminal.
- **The conversation** is drawn from [blocks](rpc.md#the-conversation-as-blocks).
- **The panel** on the right shows `Changes` and `Agents`, and can be closed. `Inspector` and
  [canvases](canvases.md) join it later.
- **The toolbar** has the title, folder, branch, model, effort, permission mode, and cost. Each
  opens its choices.
- **Windows and tabs** are the system's own. A session can be open in several windows. The app opens
  where it was left.
- **Closing a window stops nothing.** Quitting while sessions work names them and asks: `Leave them
  working`, which `Return` gives, `Stop them`, or `Cancel`. A session that is also open in a
  terminal is always left. Logging out and restarting for an update leave everything without asking.
- **When the window is narrow**, the panel goes first, then the sidebar, each with a button that
  brings it over the conversation. Long titles are cut in the middle and shown whole under the
  pointer.

**The first start** shows one page in place of the conversation: `Choose a folder`, then the trust
question for it, then the [guided setup](provider-setup.md) when no model is configured. Each step
says what is next, and a setup that is closed unfinished comes back to this page. The trust question
has no button on `Return`. While the app reads the shell's environment, below, it says so.

## The conversation

- **The newest 200 blocks are shown first**, and older ones load as the owner scrolls up. The view
  stays at the end while it is there, and stays put when the owner has scrolled away, with a button
  that says how much is new.
- **Work is folded**: commands, thoughts, and skills next to each other are one line until a click
  opens it, a command, or its full output. A setting shows everything.
- **Looking starts nothing.** A saved session is read from its log, and its host starts with the
  first message or command.
- **Text can be selected across blocks and copied** as Markdown or plain. Code has a copy button and
  colors. A picture is shown, a `mermaid` diagram is drawn as text shows it in the terminal, and a
  link opens in the browser after the app shows where it leads when the text says otherwise.
- **`Cmd+F` finds text** in the whole conversation, older blocks included.
- **The field** grows to half the window. `Return` sends, `Shift+Return` starts a new line, and
  `Cmd+Return` does the other of steering and queueing while a turn runs. Undo, spelling, and
  dictation are the system's own. A draft is kept for each session, also through an update or a
  crash.
- **`Esc` does one thing at a time**, the first that applies: ends what an input method is
  composing, closes a list, the search, or a sheet, refuses on a card that has the keyboard, then
  stops the turn. `Cmd+.` always stops the turn. `Return` while an input method is composing never
  sends.
- **`@` and `/` complete** files, skills, and commands. Every slash command works, and what one
  shows is drawn as a sheet, a list, or a page of text. `/help`, `/copy`, `/new`, `/sessions`,
  `/detach`, `/quit`, and `/changelog` act on the app. `/theme` and `/keybinds` say that they are
  the terminal's. `/inspect` is a list without actions until the inspector ships.
- **Files are attached** by dropping or pasting them, or with a button. They are shown as small
  pictures that can be removed. The limits and the paths that are never read are those of [terminal
  attachments](terminal-attachments.md).
- **Waiting messages** are listed above the field, and can be edited or taken back.
- **Prompts are recalled** with the up arrow in an empty field, and on through older ones while the
  recalled text is unchanged, from the history that the terminal shares.

## Being asked

A question, a permission, or a sandbox rerun is a card. **It has a fixed place**, between the
conversation and the field, so nothing that is written above can move its buttons. One card is
shown, the oldest first, with `1 of 3` when more wait.

- **Nothing on a card can be pressed for 500 ms** after it appears, changes, or takes the place of
  another.
- **The whole command is on the card**, in a fixed-width font and never cut, with its folder, the
  agent that asks if it is one, and the rule or mode that raised the question, which is marked in
  it. A long one scrolls inside the card. Until its end has been reached, only `No` works. Reading
  it to the end with VoiceOver counts.
- **The choices are those of [permissions](permissions.md#asking-the-owner)**, in its words. `No` also refuses
  a sandbox rerun, which the terminal calls `Deny` today.
- **A card never takes the keyboard by itself.** `Cmd+J` moves there, to `No`, and `Tab` and `Space`
  go on from it. VoiceOver announces a new card. No choice answers to `Return`.
- **While the model waits for an answer to its question**, the field says `Answering: Which
  database?`, and what is sent there is the answer. A button switches it to an ordinary message.
- **The card is safe to look at**: control characters are spelled out, and text that reverses
  direction is made visible.
- **Whoever answers first wins**, here, in the terminal, or from a notification. The others show the
  answer and who gave it.

## Changes and agents

- **`Changes`** has the views of [`/diff`](visibility.md): the last turn, uncommitted, the session,
  and the branch. Files are in a list, with changes in one column or two, colored, and pictures side
  by side. The owner selects lines and comments, and the comments go to the field as they do in the
  terminal. It changes no file.
- **`Agents`** has the tree of [`/agents`](subagents.md) with what each does and costs. One opens in
  the place of the conversation, where it can be messaged and stopped. Background jobs are listed
  under it, each with its output and a button that stops it.
- **A changed file opens in the owner's editor** from its row, at the line in view.

## Outside the window

### Notifications

The app replaces the terminal's [notifications](visibility.md#notifications) while it runs, for
sessions it does not have in front: the same events and delays, and one for each session at a time.
A new one is posted after the old one is withdrawn, and never changes in place. Each belongs to one
question, is withdrawn when that is answered anywhere, and takes no answer in its first second.

| Notification | What can be done from it |
|---|---|
| A question with choices, or one that wants text | Answer it |
| A command to approve that fits whole in the closed banner with its folder, and would stay in the sandbox | `Yes, once`, `No`, and `Open` |
| Any other command: longer, outside the sandbox, for a guarded file, or with a hidden or direction character in it | `No`, and `Open` |
| Finished or failed | `Reply`, and `Open` |

- **What fits is measured**, not assumed: the text is laid out as macOS 26 and 27 draw a closed
  banner, and a prototype has to show that the two agree before this ships. If they do not,
  approving is left to the app.
- **Approving needs an unlocked Mac.** macOS asks for that first. A longer-lived answer is never
  offered here.
- **When previews are hidden**, the text is only the session's title and the fixed line that the
  terminal would show, and `Yes, once` is not offered. With previews on, the command is in the
  notification, which the terminal's never are. That is a change to
  [visibility](visibility.md#notifications) for this app only.
- **An answer that comes too late**, because the question was answered elsewhere or the turn was
  stopped, changes nothing, and the app says so.

### The menu bar and the quick window

- **The menu bar item** shows how many sessions need the owner, and a mark while any works. Its menu
  lists those sessions, and opens one with a click. It can be turned off.
- **A shortcut that works in every app** opens a small window. The owner chooses it the first time,
  because every likely default belongs to macOS, VoiceOver, or another app.
- **The quick window always says where a line will go**: a new session in the folder used last, or a
  session picked from the list that `Down` opens. `Return` sends and closes it, and `Cmd+Return`
  also opens the session. When something is in the way, such as a folder that is not trusted or no
  model, it stays open with the text and says what to do. A session that waits for an approval
  offers `Open` there, and cannot be approved from it.
- **The app stays in the menu bar** when its last window closes, so both go on working. A setting
  changes that, and another starts it at login. Neither is on by itself.

## Carrying Servo

- **The app holds a signed `servo` of its own version** and starts `servo rpc` from it, so it needs
  nothing else installed. It uses the same `~/.servo` as the terminal: config, sessions, history,
  and keys are one set.
- **A menu item adds `servo` to the terminal**, as a link from `~/.local/bin` to the program in the
  app. When another `servo` is on `PATH`, it is named and left alone.
- **Two versions can meet.** A session that an older `servo` started stays on that version, by the
  rules of [versions and updates](detached-sessions.md#versions-and-updates).
- **`servo update` leaves the app's copy alone** and says to update the app, since changing a file
  in it would break its signature.
- **`servo app`** opens the app on the current folder, and says where to get it when there is none.
- **The environment of a terminal** is missing in an app that Finder starts, so tools could not be
  found and keys in variables would be gone. On its first start, and when asked, the app runs the
  owner's login shell once, for at most 10 seconds, to read its environment. It keeps it in memory
  only. What it could not read is named in the settings.

## Getting and updating it

- **`Servo-<version>.dmg`** is a sixth file in each [release](distribution.md#what-a-release-holds),
  with its line in `SHA256SUMS`. It works on both processors. Installing is dragging the app to
  Applications.
- **It is signed and notarized**, and so are the two macOS `servo` binaries of a release. That
  happens in the release workflow, in a protected environment that waits for the owner's approval
  ([ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)).
- **It updates itself** with [Sparkle](https://sparkle-project.org), once a day by default and only
  after the owner says yes, from the same releases. An update has to have the owner's Apple
  signature and Sparkle's own. `update.check` in config turns the daily check off here too.
- **Sessions that work go on through it.** When the new version cannot talk to them, the question
  says so first, with their number: they finish their work, and have to be stopped before they can
  be opened again.
- **Started from the disk image**, the app offers to move itself to Applications, since links to it
  would break later.
- **On macOS `servo update` checks the Apple signature as well**, now that there is one. This
  closes, for macOS, the gap that [distribution](distribution.md#what-this-trusts) names.

## Permissions of the system

- **The app asks for notifications** in its window, the first time a session works for 30 seconds,
  and says why. When the answer was no, the settings say so and open the place to change it. Nothing
  else is asked for up front.
- **Folders that macOS protects**, such as Documents, are asked for when a session first opens one.
  A session that outlives the app belongs to `servo` in the eyes of macOS, which can ask once more
  in its name. The stable signature is what makes the answer last. This has to be tried on macOS 26
  and 27 before the first release.
- **It needs no Accessibility permission.**

## Privacy

The app sends nothing anywhere but to the update address. It has no analytics and no crash
reporting. A crash leaves a report on the Mac, and a menu item shows it.

## The release after the first

| Feature | What it adds |
|---|---|
| Widgets (`S727`) | The sessions that need the owner, and what is working, in three sizes. A tap opens one. macOS lets a widget refresh every 15 minutes or so, so it says when it was last right |
| Shortcuts, Spotlight, Siri (`S728`) | Start a session, send a message, ask what is running, and stop one, as actions for Shortcuts. Titles in Spotlight, never what was said. Speaking to Siri is offered where macOS supports it |
| Finder and other apps (`S729`) | `New Servo session here` on a folder, a share extension for text, links, and pictures, a Service for selected text, and files that can be dragged out of `Changes` |
| Inspector (`F67`) | Every event with the block it made, the prompt and its parts, each request with its check, and the [edits of `/inspect`](inspect-editing.md) |
| [Canvases](canvases.md) (`F68`, `F164`, `F165`) | Pages that the model makes, a [browser](browser.md) that it drives, and panels from plugins, as tabs of the panel |
| Later | The terminal's themes, keys, vim editing, [title and status rows](title-and-status-rows.md), and [voice](voice.md) |

A widget and a share extension run in Apple's sandbox. They read a small file that the app keeps up
to date in a folder the two share, with titles, states, and times and nothing from a conversation,
and act only by opening the app.

## Failure modes

| What happens | What the app does |
|---|---|
| `servo rpc` ends or does not answer for 10 seconds | Starts it again up to 3 times in a minute, then says so with a button. Sessions go on. The field keeps its text, and sending waits |
| No network | The turn retries and fails as in the terminal, and the conversation says so. Everything stored can still be read |
| A project's folder is gone | Its sessions can be read. A message to one says which folder is missing |
| A dropped file cannot be attached | It is not added, and the reason of [terminal attachments](terminal-attachments.md#failure-modes) is shown at the field |
| A session's host crashes | Says so in the conversation, and opens it again on a click |
| No model is configured | Opens the guided setup of [provider setup](provider-setup.md) as a window |
| A project is not trusted | Shows the question with the files it is about, before anything of the project loads |
| Servo's home belongs to a newer Servo | Says which version is needed, and offers the update |
| The shell does not answer | Goes on with macOS's own environment, and says which tools may be missing |

## Performance targets

Measured on an M1 with 8 GB, with the app's own signposts, in a test that runs for each release.

| Metric | Target |
|---|---|
| Opened to the sidebar with 2,000 sessions | p95 at most 800 ms |
| A click on a session to its newest blocks, when its host runs | p95 at most 200 ms |
| Scrolling through 10,000 messages | No frame over 16 ms at the 99th percentile |
| A key to its letter in the field while a reply is written | p95 at most 16 ms |
| Memory with one long session open | At most 250 MB, Servo's processes left out |
| Processor use with nothing working | At most 0.1% |

The list of blocks is AppKit's table with SwiftUI inside each row, because SwiftUI's own lists guess
the height of rows they have not drawn, and a reply that grows makes them jump. A prototype has to
meet the scrolling target before the rest is built on it.

## Testing

| Area | Cases |
|---|---|
| Window | Each group and its order; a session open in two windows and in the terminal; quitting with work going, each choice; restored after a restart |
| Conversation | Every kind of block, and an unknown one; 10,000 messages; staying at the end and staying put; select across blocks; find in older ones; a reply of 1 MB |
| Field | Send, steer, queue, take back, recall; every slash command and each `ui.*` call; drop and paste of each kind; a denied path; input methods for Chinese and Japanese |
| Being asked | Each kind; a command of 10,000 characters; hidden characters; answered elsewhere; typing on when a card appears; a click in the first 500 ms; two cards at once; text that arrives above a card; the whole way by keyboard, and with VoiceOver; an answer typed in the field |
| Notifications | Each row; a command that just fits and one that just does not, on macOS 26 and 27; previews hidden; locked; too late; a second question for the same session; a session in front; permission denied |
| Quick window | From a full-screen app; no shortcut chosen; a new session and an old one; an untrusted folder; a session that waits for an approval |
| First start | No provider, no folder, both; setup closed halfway; from the disk image |
| Carrying Servo | No other `servo`, an older one, a newer one; the link; a login shell that hangs, prints, or fails |
| Release | Both processors; a notarized app opened on a Mac that never saw it; an update from the version before; an update with a wrong signature is refused |
| Access | Everything by keyboard; VoiceOver; larger text; more contrast; reduced motion; light and dark |

Unit tests run the recorded sessions of [`servo rpc`](rpc.md#testing) through the app's own types.
Interface tests run against a real `servo rpc` with a scripted model. The app's checks run in CI
only when the app or the protocol changes, within the 10 minute cap.

## Decisions

| Decision | Why |
|---|---|
| Native, for macOS first | The owner's choice. The integrations are the reason for an app |
| The first release is for sessions and conversations, complete | The owner's choice. It can be worked in all day, and the rest is added to something in use |
| A short, sandboxed command can be approved from a notification, once | The owner's choice. It is offered only when all of it is in view, and macOS makes sure that the owner is there |
| A card has a fixed place and is slow to press | New output would otherwise move a button under the pointer |
| The keyboard reaches a card only on purpose | Typing goes on when a card appears |
| No default for the global shortcut | `Ctrl+Option+Space` and its like are taken by VoiceOver and by switching keyboards |
| macOS 26 and later | One look and one set of system calls. The owner's Mac runs it |
| Its own `servo` inside | Nothing to install first, and an app and a protocol that always fit |
| Released with every Servo version | One version to think about |
| Sparkle for updates | It is what Mac apps outside the store use, and checks both signatures |

## Out of scope

- **The Mac App Store**, and an app for iPhone or iPad
  ([ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)).
- **Editing files**, and accepting or rejecting changes (`F115`).
- **A terminal inside the app.** A `!` line runs a command, and `Open in Terminal` opens the folder.
- **Sessions on another machine.** `servo rpc` over SSH makes that possible later (`F137`).
