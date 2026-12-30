---
type: Technical Spec
title: Widgets
description: "The planned widgets: small programs that an owner asks Servo to make, which add an entry, a line, a page, or a command to the interface, and run in the sandbox without a say in permissions."
tags: [spec, tech, plugins, tui]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-30T00:00:00Z" }
---

# Widgets

**Status**: Planned, nothing built. The owner approved the direction, the name, and the [screens](https://claude.ai/artifact/8Y7DsK9hstq8T5HiAEdJxN) on 2026-12-30 · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F224`) · **Builds on**: [External plugin protocol](protocols.md#external-plugin-protocol), [Title line and status line](title-and-status-rows.md)

People want a small thing of their own on the screen: what the week has cost, whether the checks of a pull request passed, which files the last turn touched. A widget is a small program that adds one, and Servo can write it for them.

Claude Code solves the same problem with [mods](https://code.claude.com/docs/en/plugins/mods/overview). They run inside it with the rights of the user and without a sandbox. Servo's run apart from it, in the sandbox, and describe what to
show instead of drawing it.

## What a widget can do

| It can | It can't |
|---|---|
| Show an **entry** beside the title or status line's own, a **line** in one of [five places](#where-a-line-stands), or a **page** that a command opens | Change or cover what Servo draws, a permission question least of all |
| Add a slash command that answers without the model | Run a command as the model or the owner |
| Put text in the message field, for the owner to send. It counts as pasted, so a `!`, `/`, or `@` in it does nothing | Send a message, or change what the model reads |
| Follow the session: turns, the name and exit code of each command, files changed, tokens, and cost | Answer or see a permission question |
| Read the messages of the session and what its commands printed, when the owner said yes to that by itself | Read a secret, the environment, another session, or a file that git ignores or a `read` rule denies |
| Know this branch's pull request and its checks, and what sessions cost in total. Servo reads both itself | Get the owner's GitHub sign-in, or a list of the other sessions |
| Reach the sites it names, when the owner said yes to them | Reach any other site |

A [hook](plugin-system.md#hooks) stays the way to refuse a command or to tell the model something.

## How it works

- **It is a folder**, `~/.servo/widgets/<name>/`, with a `widget.json` that says what it shows, what it wants to know, which sites it reaches, and which program to start. The program can be in any language that is on the machine.
- **It speaks JSON-RPC over its input and output**, with the part of the [external plugin protocol](protocols.md#external-plugin-protocol) that it needs: `initialize`, `slash.run`, and `shutdown`, and in addition an event for what happens in the
  session and a call to show something. The rest of that protocol (`F53`) stays parked.
- **It describes rows.** A row has pieces of text with a [role for a color](title-and-status-rows.md#templates), a list, a bar, or a button that calls it back. Servo draws them, so one widget looks right in the terminal, in both themes, and later in the
  Mac app and the web interface. Escape codes are dropped.
- **It runs in the sandbox** with the narrow reads of `ReadScope::Only`: the system, what runs the program, its own files, and the project. It writes only to a state folder that is apart from its files, and has no network but its sites. Where Servo has no sandbox, widgets don't start.
- **One process for each session that is open on a screen**, started after the first frame, so it never holds up the start. None runs in `servo run`, in agents, or in a session that nobody looks at.
- **Limits.** 8 widgets, 1 line each and 5 on the screen, 4 rows in a line, and 4 redraws a second. One that uses more than 256 MB is stopped, which needs a measurement that Servo doesn't have yet. One that doesn't answer for 2 seconds keeps its last rows, and one that fails 3 times is off until `/reload`, with one warning.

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
- **Lines give way before the conversation does.** In a low terminal they go once fewer than 5 rows of it would be left.

## Making one

```
/widgets                       the list: turn on, turn off, look at, move, remove
/widgets new <what it should show>
```

- **`/widgets new` gives the session's model the task**, and tells it about [its command](#when-the-model-has-the-command). `/widget` is the same command. The model writes it in the project or the session's temporary folder, because commands can't write in
  `~/.servo`. It tries it with `widget check <folder>`, a command of Servo's that starts the program in the same sandbox as later, feeds it a recorded session, and prints what it would draw.
- **The model can't turn one on.** `widget add <folder>` copies the files to `~/.servo/widgets`, and Servo asks the owner, and shows a preview, what the widget wants to know, the sites it reaches, and the program it starts.
- **The answer holds for those files.** When one of them changes, the widget is off until the owner has seen the question again, as for a [package](agent-plugins.md#approval).
- **In the Mac app** the title is part of the window, so the two upper places both stand under it, in their order. A page is a tab in the side panel, and the list is a page in Settings.
- **Only the owner's own folder counts.** A project can't bring widgets.

## When the model has the command

`widget` is a command that the model runs with `bash`, and most sessions never need it. So it is not in the prompt's command list, and a session doesn't have it at first: a `widget` program of the user's own runs as usual.
A session gets it in two cases:

- **The user writes the word** `widget` or `widgets` in a message, in any case and as a word of its own. What the user typed counts. A file they mention, what a command printed, and a task that one agent gives another don't.
- **The user runs `/widgets new`.**

Servo then says so in a note after the user's message, once for each conversation and again after a compaction dropped it (`UserMessagePatch::with_reminder`). The system prompt stays as it is, so the prompt cache does too. The user often means a widget of
their own project, so the note says that first. Proposed text, for the owner to approve before it is merged:

> The user's message has the word "widget". They may well mean something else, such as a widget in their own project, so go by the rest of the message. If they mean a widget for Servo: that is a small program that adds an entry, a line, a page, or a slash command to Servo's own interface. Run `widget guide` with the `bash` tool to learn how to make one.

After `/widgets new` there is no doubt, so the note leaves out the first two sentences. `widget guide` prints the format and the other two commands, so that text costs nothing until the model asks for it. It isn't written yet, and the owner sees it before it is merged too.
Where widgets can't run, which is `servo run`, agents, and a system without the sandbox they need, a session never gets the command.

## Risks

- **What it reads can leave** through a site it was allowed. Every widget can read the project, so the question for one with a site always says both: "Reads this project and your messages, and reaches api.example.com".
- **What it shows can lie.** A line says whose it is, in the same place each time, and can't look like a question of Servo's.
- **The model writes the program**, perhaps after reading something hostile. The sandbox and the question are the guard, and neither depends on the model.

## Open

- Whether an [Agent Plugin](agent-plugins.md) may carry a widget. The answer is no until widgets have been in use for a while.
- Whether a page of a widget and a [panel](canvases.md#panels) of the Mac app become one thing. A panel is a web page, and a widget's page is rows.
- They start on macOS only at first. The [`linux` executor](executors.md) refuses a list of what may be read and a list of sites, and a widget needs both.

## Testing

A session where nobody says `widget` has no trace of it in its request, one where somebody does keeps its system prompt byte for byte, and `WidgetFactory` or a mentioned file doesn't count as the word. Each row of the first table as a test, in both directions; a widget that floods, hangs, crashes, or prints escape codes; one whose files change; a session with nobody watching; and keypress-to-render inside its
[target](quality.md#performance-targets) with 8 widgets that redraw as often as they may.

## Out of scope

- **Redrawing parts of Servo's own interface**, which mods can do.
- **Approving or refusing commands**, which hooks and the reviewer do.
- **A gallery.** People can share a folder.
