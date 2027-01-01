---
type: Technical Spec
title: Widgets
description: "Widgets: small programs that an owner asks Servo to make, which add an entry, a line, a page, or a command to the interface, and run in the sandbox without a say in permissions."
tags: [spec, tech, plugins, tui]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# Widgets

**Status**: Built in the terminal, the Mac app, and the web interface (`servo-agent-plugin-widgets`). Screens of [the terminal](https://claude.ai/artifact/8Y7DsK9hstq8T5HiAEdJxN) and [the app](https://claude.ai/artifact/VrDJN7yxQiCuro8o9ojsGC#page-p35) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F224`) · **Builds on**: [External plugin protocol](protocols.md#external-plugin-protocol), [Title line and status line](title-and-status-rows.md)

People want a small thing of their own on the screen: what the week has cost, whether the checks of a pull request passed, which files the last turn touched. A widget is a small program that adds one, and Servo can write it for them.

Claude Code solves the same problem with [mods](https://code.claude.com/docs/en/plugins/mods/overview). They run inside it with the rights of the user and without a sandbox. Servo's run apart from it, in the sandbox, and describe what to
show instead of drawing it.

## What a widget can do

| It can | It can't |
|---|---|
| Show an **entry** beside the model on the status line, a **line** in one of [five places](#where-a-line-stands), or a **page** that a command opens | Change or cover what Servo draws, a permission question least of all |
| Add a slash command that answers without the model | Run a command as the model or the owner |
| Put text in the message field, for the owner to send. It counts as pasted, so a `!`, `/`, or `@` in it does nothing | Send a message, or change what the model reads |
| Follow the session: turns, the name and exit code of each command, files changed, tokens, and cost. Read the project's files. Each is a word in `reads` | Answer or see a permission question |
| Read the messages of the session and what its commands printed, when the owner said yes to that by itself | Read a secret, the environment, another session, or a file that git ignores or a `read` rule denies |
| Know this branch's pull request and its checks, and what sessions cost in total. Servo reads both itself | Get the owner's GitHub sign-in, or a list of the other sessions |
| Reach the sites it names, when the owner said yes to them | Reach any other site |

A [hook](plugin-system.md#hooks) stays the way to refuse a command or to tell the model something.

## How it works

- **It is a folder**, `~/.servo/widgets/<name>/`, with a `widget.json` that says what it shows, what it wants to know, which sites it reaches, and which program to start. The program can be in any language that is on the machine. `widget guide`
  ([`words.rs`](../../plugins/widgets/src/words.rs)) prints the whole format, and is the reference for it.
- **It speaks JSON-RPC over its input and output**, with the part of the [external plugin protocol](protocols.md#external-plugin-protocol) that it needs: `initialize`, `slash.run`, and `shutdown`, and in addition an event for what happens in the
  session and a call to show something. What a [harness plugin](plugin-system.md#plugins-that-are-programs) can do beyond that, a widget cannot.
- **It describes rows.** A row has pieces of text with a [role for a color](title-and-status-rows.md#templates), bars, marks that turn, and buttons that fill in the message field or call it back. The surface draws them (`ShownWidget` in the
  [session protocol](protocols.md)). Escape codes are dropped.
- **It runs in the sandbox** with the narrow reads of `ReadScope::Only`: the system and its programs, its own files, and the project when `reads` has `project`. What git ignores and what a `read` rule denies is closed, and is looked at again after each turn
  and every 10 seconds. A project with more than 1000 closed places isn't given at all. It writes only its state folder, and has no network but its sites. Where Servo has no sandbox, or it is off, widgets don't start.
- **The files that run are a copy.** After a yes, Servo keeps what the owner agreed to in `~/.servo/widget-state`, which no command can read or write, and starts that. Its state folder and the list of what is on are there too.
- **One process for each session that is open on a screen that draws widgets** (`Hello.widgets`), started after the first frame, so it never holds up the start. None runs in `servo run`, in agents, or in a session that nobody looks at.
- **Limits.** 8 widgets, 1 line each and 5 on the screen, 4 rows in a line, and 4 redraws a second. One whose processes use more than 256 MB, measured every 5 seconds, is stopped. One that doesn't answer for 2 seconds keeps its last rows, and one that
  fails 3 times is off until `/reload`, with one warning.
- **Costs** come from the logs of all sessions. A day starts at midnight UTC, and a week on Monday.

## Where a line stands

| Place | In the terminal |
|---|---|
| Very top | Above the title line |
| Below the title line | Between it and the conversation |
| Above the message field | Below the readout |
| Below the message field | Above the attention line |
| Very bottom | Below the status line |

- **The widget suggests a place, and the owner decides.** `/widgets` moves a line, and Servo keeps that place when the widget changes.
- **Lines in the same place** stand in the order in which they were turned on.
- **Lines give way before the conversation does.** In a low terminal, and while a long message is typed, those turned on last go once fewer than 5 rows of it would be left. An entry goes before anything else on the status line.
- **They are quiet while Servo asks something.** Lines and entries lose their colors and their buttons until the question is gone.

## In the Mac app

The web interface shows the same page, so all of this holds there too. The app gets what is shown [over the session's connection](rpc.md#what-the-session-connection-gains), and the owner's list [over `servo rpc`](rpc.md#about-widgets).

- **The title is part of the window**, so the two upper places both stand under it, in their order. A line has the app's icons in place of `✓`, `✗`, and marks that turn, and two spaces in a row become room. What doesn't fit is cut.
- **A page is a tab in the side panel**, which the widget's command opens. The app reads it when it is shown, and again when it changed.
- **The question has buttons**: `No`, `Show the program` or `Show the changes`, and `Turn it on`. It can be answered only on its card, and not from the sidebar or a notification, which have no room for what the widget does.
- **`Widgets` in the settings** turns them on and off, moves their lines, and removes them after a question. `Look at it` tries one that is new or changed, and asks the same question. `New widget` begins a message with `/widgets new`.
- **A session with no message yet shows none.** A stored one that is in view is opened for its widgets, which changes nothing in it.

## Making one

```
/widgets                       the list: turn on, turn off, look at, move, remove
/widgets new <what it should show>
```

- **`/widgets new` gives the session's model the task**, and tells it about [its command](#when-the-model-has-the-command). `/widget` is the same command. The model writes it in the project or the session's temporary folder, because commands can't write in
  `~/.servo`. It tries it with `widget check <folder>`, a command of Servo's that starts the program in the same sandbox as later, feeds it a recorded session, and prints what it would draw.
- **The model can't turn one on.** `widget add <folder>` copies the files to `~/.servo/widgets`, and Servo asks the owner, and shows a preview, what the widget wants to know, the sites it reaches, and the program it starts.
- **The question can be answered without the messages.** A widget that wants to read messages or output can be turned on without them.
- **The answer holds for those files.** When one of them changes, the widget is off until the owner has seen the question again with what is different, as for a [package](agent-plugins.md#approval). `/widgets` says so, and nothing interrupts them.
- **In the Mac app** the list is a page of the settings. [In the Mac app](#in-the-mac-app) says more.
- **Only the owner's own folder counts.** A project can't bring widgets.

## When the model has the command

`widget` is a command that the model runs with `bash`, and most sessions never need it. So it is not in the prompt's command list, and a session doesn't have it at first: a `widget` program of the user's own runs as usual.
A session gets it in two cases:

- **The user writes the word** `widget` or `widgets` in a message, in any case and as a word of its own. What the user typed counts. A file they mention, what a command printed, and a task that one agent gives another don't.
- **The user runs `/widgets new`.**

Servo then says so in a note after the user's message, once for each conversation and again after a compaction dropped it (`UserMessagePatch::with_reminder`). The system prompt stays as it is, so the prompt cache does too. The user often means a widget of
their own project, so the note says that first.

After `/widgets new` there is no doubt, so the note leaves out the first two sentences. `widget guide` prints the format and the other two commands, so that text costs nothing until the model asks for it. A check runs without the sites, so a widget that shows nothing there is told off only when it names none.
Where widgets can't run, which is `servo run`, agents, and a system without the sandbox they need, a session never gets the command.

## Risks

- **What it reads can leave** through a site it was allowed. The question for one that reads something and names a site says both in one sentence.
- **What it shows can lie.** A line says whose it is, in the same place each time, and can't look like a question of Servo's.
- **The model writes the program**, perhaps after reading something hostile. The sandbox and the question are the guard, and neither depends on the model. On the page with the whole program, the yes can be taken only after its end was on the screen.

## Open

- Whether an [Agent Plugin](agent-plugins.md) may carry a widget. The answer is no until widgets have been in use for a while.
- Whether a page of a widget and a [canvas](canvases.md#the-canvas-of-a-plugin) of the Mac app become one thing. A canvas is a web page, and a widget's page is rows.

## Testing

A session where nobody says `widget` has no trace of it in its request, one where somebody does keeps its system prompt byte for byte, and `WidgetFactory` or a mentioned file doesn't count as the word. Each row of the first table as a test, in both directions; a widget that floods, hangs, crashes, or prints escape codes; one whose files change; a session with nobody watching; and keypress-to-render inside its
[target](quality.md#performance-targets) with 8 widgets that redraw as often as they may.

## Out of scope

- **Redrawing parts of Servo's own interface**, which mods can do.
- **Approving or refusing commands**, which hooks and the reviewer do.
- **A gallery.** People can share a folder.
