---
type: Technical Spec
title: Mac app
description: "The planned native Mac app: its window, how a conversation is shown and driven, approvals, notifications, the menu bar and quick window, how it carries and updates Servo, and what comes in the release after the first."
tags: [spec, tech, desktop, macos]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Mac app

**Status**: Draft for review, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F66`, `F67`, `F86`, `F158`) · **Decisions**: [ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md), [ADR-0062](../adr/0062-a-session-has-its-own-host.md)

The terminal shows one session well. It cannot keep every session in view, tell the owner about one while they work
elsewhere, or show changes and pictures as a window can. This app does, and is complete enough to work in all day. The
terminal stays, and both show the same sessions at the same time.

It is written in Swift for macOS 26 and later, and reaches Servo only through [`servo rpc`](rpc.md).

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

- **The sidebar** has every session: `Needs you`, `Working`, `Finished`, and `Idle` across projects, then each project
  with its saved ones. The groups, their order, and each row's line are those of the
  [sessions screen](sessions-screen.md). A search field at its top finds sessions, and what was said in them once `F23`
  ships. A context menu renames, archives, keeps, stops, and deletes.
- **The conversation** is drawn from [blocks](rpc.md#the-conversation-as-blocks).
- **The panel** on the right shows `Changes` and `Agents`, and can be closed. `Inspector` and canvases join it later.
- **The toolbar** has the title, folder, branch, model, effort, permission mode, and cost. Each opens its choices.
- **Windows and tabs** are the system's own. A session can be open in several windows. The app opens where it was left.
- **Closing a window stops nothing**, and neither does quitting. Quitting while something works asks once, with the choices
  of [`/quit`](detached-sessions.md#quit): leave it working, stop it, or cancel.

## The conversation

- **The newest 200 blocks are shown first**, and older ones load as the owner scrolls up. The view stays at the end while it is
  there, and stays put when the owner has scrolled away, with a button that says how much is new.
- **Commands are folded** into the groups that Servo makes. A click opens a group, a command, or its full output.
- **Text can be selected across blocks and copied** as Markdown or plain. Code has a copy button and colors. A picture is
  shown, a `mermaid` diagram is drawn as text shows it in the terminal, and a link opens in the browser after the app shows
  where it leads when the text says otherwise.
- **`Cmd+F` finds text** in the whole conversation, older blocks included.
- **The field** grows to half the window. `Return` sends, `Shift+Return` starts a new line, and `Cmd+Return` does the other of
  steering and queueing while a turn runs. `Esc` stops the turn. Undo, spelling, and dictation are the system's own.
- **`@` and `/` complete** files, skills, and commands. Every slash command works, and what one shows is drawn as a sheet, a
  list, or a page of text. `/help`, `/copy`, and `/new` act on the app. `/theme` and `/keybinds` say that they are the
  terminal's.
- **Files are attached** by dropping or pasting them, or with a button. They are shown as small pictures that can be removed.
  The limits and the paths that are never read are those of [terminal attachments](terminal-attachments.md).
- **Waiting messages** are listed above the field, and can be edited or taken back.
- **Prompts are recalled** with the up arrow in an empty field, from the history that the terminal shares.

## Being asked

A question, a permission, or a sandbox rerun is a card at the end of the conversation, and waits there however often the
owner looks elsewhere.

- **The whole command is on the card**, in a fixed-width font and never cut, with the part that raised the question marked. A long
  one scrolls inside the card, and its buttons work only after its end has been shown.
- **The choices are those of [permissions](permissions.md#asking)**, with `Refuse` as the one that `Esc` gives. No choice has the
  `Return` key, so typing on cannot approve anything. A new card does not take the keyboard from the field.
- **The card is safe to look at**: control characters are spelled out, and text that reverses direction is made visible.
- **Whoever answers first wins**, here, in the terminal, or from a notification. The others show the answer and who gave it.

## Changes and agents

- **`Changes`** has the views of [`/diff`](visibility.md): the last turn, uncommitted, the session, and the branch. Files are in a
  list, with changes in one column or two, colored, and pictures side by side. The owner selects lines and comments, and the
  comments go to the field as they do in the terminal. It changes no file.
- **`Agents`** has the tree of [`/agents`](subagents.md) with what each does and costs. One opens in the place of the
  conversation, where it can be messaged and stopped.

## Outside the window

### Notifications

The app replaces the terminal's [notifications](visibility.md#notifications) while it runs, for sessions it does not have in front:
the same events, the same delays, and one for each session at a time.

| Notification | What can be done from it |
|---|---|
| A question with choices, or one that wants text | Answer it |
| A command to approve, of at most 200 characters on at most 4 lines, that would stay in the sandbox | The whole command is shown, with `Approve once` and `Refuse` |
| Any other command: longer, outside the sandbox, or for a guarded file | `Refuse`, and `Open` |
| Finished or failed | `Reply`, and `Open` |

- **Approving needs an unlocked Mac.** macOS asks for that first. `Always` and `this session` are never offered here.
- **When previews are hidden** the text is only the session's title and the fixed line that the terminal would show. The command is
  never in it.
- **An answer that comes too late**, because the question was answered elsewhere or the turn was stopped, changes nothing, and the
  app says so.

### The menu bar and the quick window

- **The menu bar item** shows how many sessions need the owner, and a mark while any works. Its menu lists those sessions, and opens
  one with a click. It can be turned off.
- **A shortcut that works in every app** opens a small window: `Ctrl+Option+Space` unless changed, and none when another app
  has it. A line typed there goes to a new session in the last folder used, or to a session chosen with `Tab`. `Return` sends
  and closes it. `Cmd+Return` also opens the session.
- **The app stays in the menu bar** when its last window closes, so both go on working. A setting changes that, and another starts it
  at login. Neither is on by itself.

## Carrying Servo

- **The app holds a signed `servo` of its own version** and starts `servo rpc` from it, so it needs nothing else installed. It uses the same
  `~/.servo` as the terminal: config, sessions, history, and keys are one set.
- **A menu item adds `servo` to the terminal**, as a link from `~/.local/bin` to the program in the app. When another `servo` is on
  `PATH`, it is named and left alone.
- **Two versions can meet.** A session that an older `servo` started stays on that version, by the rules of
  [versions and updates](detached-sessions.md#versions-and-updates).
- **`servo update` leaves the app's copy alone** and says to update the app, since changing a file in it would break its signature.
- **`servo app`** opens the app on the current folder, and says where to get it when there is none.
- **The environment of a terminal** is missing in an app that Finder starts, so tools could not be found and keys in variables would
  be gone. On its first start, and when asked, the app runs the owner's login shell once, for at most 10 seconds, to read its
  environment. It keeps it in memory only. What it could not read is named in the settings.

## Getting and updating it

- **`Servo-<version>.dmg`** is a sixth file in each [release](distribution.md#what-a-release-holds), with its line in
  `SHA256SUMS`. It works on both processors. Installing is dragging the app to Applications.
- **It is signed and notarized**, and so are the two macOS `servo` binaries of a release. That happens in the release workflow, in a
  protected environment that waits for the owner's approval ([ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)).
- **It updates itself** with [Sparkle](https://sparkle-project.org), once a day by default and only after the owner says yes, from
  the same releases. An update has to have the owner's Apple signature and Sparkle's own. Sessions that work go on. `update.check`
  in config turns the daily check off here too.
- **On macOS `servo update` checks the Apple signature as well**, now that there is one. This closes, for macOS, the gap that
  [distribution](distribution.md#what-this-trusts) names.

## Permissions of the system

- **The app asks for notifications** the first time a session is left working, and says why. Nothing else is asked for up front.
- **Folders that macOS protects**, such as Documents, are asked for when a session first opens one. A session that outlives the app
  belongs to `servo` in the eyes of macOS, which can ask once more in its name. The stable signature is what makes the answer last.
  This has to be tried on macOS 26 and 27 before the first release.
- **It needs no Accessibility permission.**

## Privacy

The app sends nothing anywhere but to the update address. It has no analytics and no crash reporting. A crash leaves a report on the Mac,
and a menu item shows it.

## The release after the first

| Feature | What it adds |
|---|---|
| Widgets (`S727`) | The sessions that need the owner, and what is working, in three sizes. A tap opens one. macOS lets a widget refresh every 15 minutes or so, so it says when it was last right |
| Shortcuts, Spotlight, Siri (`S728`) | Start a session, send a message, ask what is running, and stop one, as actions for Shortcuts. Titles in Spotlight, never what was said. Speaking to Siri is offered where macOS supports it |
| Finder and other apps (`S729`) | `New Servo session here` on a folder, a share extension for text, links, and pictures, a Service for selected text, and files that can be dragged out of `Changes` |
| Inspector (`F67`) | Every event with the block it made, the prompt and its parts, each request with its check, and the [edits of `/inspect`](inspect-editing.md) |
| Later | The terminal's themes, keys, vim editing, and [voice](voice.md) |

A widget and a share extension run in Apple's sandbox. They read a small file that the app keeps up to date in a folder the two share, with
titles, states, and times and nothing from a conversation, and act only by opening the app.

## Failure modes

| What happens | What the app does |
|---|---|
| `servo rpc` ends or does not answer for 10 seconds | Starts it again up to 3 times in a minute, then says so with a button. Sessions go on |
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

The list of blocks is AppKit's table with SwiftUI inside each row, because SwiftUI's own lists guess the height of rows they have not drawn,
and a reply that grows makes them jump. A prototype has to meet the scrolling target before the rest is built on it.

## Testing

| Area | Cases |
|---|---|
| Window | Each group and its order; a session open in two windows and in the terminal; quitting with work going, each choice; restored after a restart |
| Conversation | Every kind of block, and an unknown one; 10,000 messages; staying at the end and staying put; select across blocks; find in older ones; a reply of 1 MB |
| Field | Send, steer, queue, take back, recall; every slash command and each `ui.*` call; drop and paste of each kind; a denied path; input methods for Chinese and Japanese |
| Being asked | Each kind; a command of 10,000 characters; hidden characters; answered elsewhere; typing on when a card appears; VoiceOver reads the whole command |
| Notifications | Each row; previews hidden; locked; too late; a session in front; permission denied |
| Quick window | From a full-screen app; a shortcut that is taken; a new session and an old one |
| Carrying Servo | No other `servo`, an older one, a newer one; the link; a login shell that hangs, prints, or fails |
| Release | Both processors; a notarized app opened on a Mac that never saw it; an update from the version before; an update with a wrong signature is refused |
| Access | Everything by keyboard; VoiceOver; larger text; more contrast; reduced motion; light and dark |

Unit tests run the recorded sessions of [`servo rpc`](rpc.md#testing) through the app's own types. Interface tests run against a real
`servo rpc` with a scripted model. The app's checks run in CI only when the app or the protocol changes, within the 10 minute cap.

## Decisions

| Decision | Why |
|---|---|
| Native, for macOS first | The owner's choice. The integrations are the reason for an app |
| The first release is for sessions and conversations, complete | The owner's choice. It can be worked in all day, and the rest is added to something in use |
| A short, sandboxed command can be approved from a notification, once | The owner's choice. All of it is in view, and macOS makes sure that the owner is there |
| No key approves | Typing goes on when a card appears |
| macOS 26 and later | One look and one set of system calls. The owner's Mac runs it |
| Its own `servo` inside | Nothing to install first, and an app and a protocol that always fit |
| Released with every Servo version | One version to think about |
| Sparkle for updates | It is what Mac apps outside the store use, and checks both signatures |

## Out of scope

- **The Mac App Store**, and an app for iPhone or iPad ([ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)).
- **Editing files**, and accepting or rejecting changes (`F115`).
- **A terminal inside the app.** A `!` line runs a command, and `Open in Terminal` opens the folder.
- **Sessions on another machine.** `servo rpc` over SSH makes that possible later (`F137`).
