---
type: Technical Spec
title: Mac app
description: "The Mac app, which is being built: its window, sessions by workspace, how a conversation is shown and driven, files, voice, the inspector, settings, approvals, notifications, the menu bar and quick window, how it carries and updates Servo, and what comes in the release after the first."
tags: [spec, tech, desktop, macos]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Mac app

**Status**: Approved by the owner on 2026-12-24 and, as changed since, on 2026-12-28. Being built in `app/`, and not released: [what comes first](#what-comes-first) says which part is there · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F66`, `F67`, `F86`, `F158`) · **Decisions**: [ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md), [ADR-0150](../adr/0150-the-mac-app-is-a-tauri-app.md), [ADR-0062](../adr/0062-a-session-has-its-own-host.md), [ADR-0108](../adr/0108-a-chat-is-a-session-in-a-folder-of-its-own.md), [ADR-0109](../adr/0109-an-edit-in-an-app-keeps-trust.md), [ADR-0110](../adr/0110-servo-signs-in-to-github.md), [ADR-0136](../adr/0136-terminals-in-the-mac-app-are-the-owners.md)

The terminal shows one session well. It cannot keep every session in view, tell the owner about one
while they work elsewhere, or show changes and pictures as a window can. This app does, and is
complete enough to work in all day. The terminal stays, and both show the same sessions at the same
time.

It is a [Tauri](https://tauri.app) app for macOS 26 and later, in `app/` of this repository: a page in TypeScript and React, which the system's web view draws, and a small Rust
program that owns the window, the menu bar, and the process ([ADR-0150](../adr/0150-the-mac-app-is-a-tauri-app.md)). It reaches Servo only through [`servo rpc`](rpc.md).

The owner approved what the app holds, how it asks, what a notification can do, and how it
is released, as below. A change to what the owner sees or does goes back to them
before it is built. The app does everything the terminal does with a session. Only what is
about the terminal itself stays there: `/theme`, `/keybinds`, the title and status rows, and
`servo run`.

The [canvas](https://claude.ai/artifact/VrDJN7yxQiCuro8o9ojsGC) shows how it looks, and this spec says what it does.

## What comes first

The first release is small: setup, the sidebar, and working sessions. The rest of this page follows in releases of its own.

| Release | What it brings |
|---|---|
| 1, sessions (`S967`, built) | The sidebar with the sessions of the workspaces that the owner opened in the app, and those of the terminal when asked for. Starting, opening, steering, stopping, and leaving one. The conversation with its Markdown and colored code. Drafts and waiting messages. Permissions, sandbox reruns, and questions on cards. Model, effort, and mode, with cost and context shown |
| 1, setup (`S182`, `S726`) | The first start (built): a folder, trust, a provider, a model, and who checks commands. The app's own `servo`, signed and notarized, in a disk image that updates itself |
| 2, changes (`S323`, built) | The panel with `Changes`: the tree, one or two columns, the whole window, lines that are attached or commented on, and undo |
| 2, commands (`S1017`, built) | The list of commands behind the message field, every slash command with its pages and forms, side questions in a panel, and shell commands with `!` |
| 2, files in a message (`S188`, built) | Files, folders, agents, issues, and pull requests after `@` and `#`; files that are dropped, pasted, or chosen; pictures in sent messages |
| 2, files and branches (`S870`, built) | The files of a workspace, with lines of one attached; the branch menu, new sessions in a worktree, and moving one there |
| 2, reading (`S1021`, built) | All that a command printed, `⌘F` in a conversation and in an output, and `mermaid` diagrams |
| 2, notifications (`S724`, built but for approving) | What the owner is told and with which words and answers, their settings, and the offer in the window. |
| 3, finding and managing sessions (`S1022`, `S979`, `S872`, built) | Pinning, renaming, archiving, exporting, and deleting a session, how the sidebar is grouped, sorted, and filtered, the card beside a row, the page with all sessions, `⌘K`, and a workspace's name, icon, and color |
| 2, everyday work (`S358`, built) | [`servo app`](#servo-app) |
| 2, agents and jobs (`S1014`, built) | The tree of agents in the panel, the conversation of one with messages and stop, and the background jobs with their output |
| 3, chats and projects (`S871`, built) | [Chats](#chats) without a workspace, making one a project, and [new projects](#a-new-project) |
| 3, pull requests (`S883`, `S978`, `S1067`, built) | The pull requests of a workspace in the panel, their state in the sidebar and the branch menu, new sessions that start from one, and signing in to GitHub |
| 4, settings | The rest of the settings window, whose pages `General`, `Appearance`, `Models`, `Providers`, `Permissions`, `Budgets`, `Notifications`, `Widgets`, `GitHub`, `Agents`, `Plugins`, `MCP servers`, and `Storage` are built |
| 5, the menu bar (`S725`, built) | The item in the menu bar and the quick window, without starting the app at login |
| 5, outside the window | Approving a command from a notification |
| 6, widgets (`S1063`, built) | [Widgets](widgets.md#in-the-mac-app) in the window, the question before one is on, and their page in the settings |
| 6, the inspector (`S184`, built) | Each step of a session with its records, what was sent for it, and the exact request |
| 6, other apps (`S729`, built) | [Folders of the Finder and selected text](#from-other-apps) in the quick window, and files that are dragged out of `Changes` |
| 6, everything else | Cost and budgets, forks, storage, and what is new |

Until it carries its own, the app takes the `servo` beside it in its bundle, and without one that which the login shell finds.
Until the rest of the settings, forks, and storage have their own places, each of their commands opens its page in a dialog, and `/cost` opens the inspector at `Cost and time`. `/branch` and `/worktree` open the branch menu, or their page where there is no branch. `/config` opens the settings window.
Of the changes, pictures side by side are not there, nor the way from a file to the step that changed it. A file opens in the editor at its start.
Of the pull requests, the files of one commit alone are not there. The sidebar has the bolt of Auto-Merge only for sessions that were opened since the app started. A file that `⌘K` finds opens in `Files`, or in the editor while no session is in view, and a match in a conversation opens the session there. A workspace's page in the settings has its look, its folder, and its agents and MCP servers. `Skills` has no page yet, since `servo rpc` has no calls about them.
A turn that failed offers `Try again`, `Compact and try again` when the conversation no longer fits the model, or `Fix key…` when the provider refused the key. That one opens the provider's form over the session. The other buttons that lead to the settings come with them.

## The window

```
+---------------+-----------------------------------+------------------+
| Needs you     | Public API > Rate limiter  main v |  Changes  Files  |
|  Export     ? |                             2 jobs|  Agents  ...     |
| Pinned        |                                   |  3 files  +46 -2 |
|  Store rewrite|   conversation                    |   limit.rs       |
| Projects      |                                   |   router.rs      |
| Chats         |                                   |------------------|
| Public API    |  +-----------------------------+  |                  |
|  Rate limiter |  | +  message              mic |  |  the changes     |
| Billing       |  +-----------------------------+  |  in limit.rs     |
| Settings      |  model  effort  mode   $1.84  38% |                  |
+---------------+-----------------------------------+------------------+
```

- **The sidebar** has the sessions of the app's workspaces, below.
- **`⌘N` starts a session**, in the workspace of the one in view. So does the button over the
  sidebar. [A new session](#a-new-session) says what it shows.
- **The conversation** is drawn from [blocks](rpc.md#the-conversation-as-blocks).
- **[The panel](#the-panel)** on the right shows `Changes`, `Files`, `Agents`, `Terminal`, and `Pull requests`, each with an icon, the pages of [widgets](widgets.md#in-the-mac-app), and [canvases](canvases.md#where-canvases-are). It
  can be closed, made wider, and shown in the whole window. While it is narrow only the chosen one keeps its name.
- **The toolbar** has the way to what is in view, one group of buttons at the right, and, while the panel is closed, the button that opens it.
  The group has the background jobs with how many run, the branch, and `More`: what the context menu of the session has, how to create or show its pull request, and the options of that. The way starts with the workspace, then the session, then each
  agent that was entered or the inspector, and a click on a part goes back to it. An agent has its diamond before its
  name. When there is no room for the whole way, a button in its middle lists the parts that are left out. The branch is an icon with its name in the tip, and written out only in a new session. It opens [a
  menu](#the-branch-menu) to switch, to start a new one, and to move into a worktree.
- **Buttons that stand together look alike.** Every button with words is a pill, and those of a dialog or the settings are 28 points high. Those at the top of the sidebar and in the toolbar have icons of one size and
  weight on one line, and no ground of their own until the pointer is on them. In the toolbar, those that belong together share one
  soft ground.
- **Back and forward** stand before the way, also as `⌘[` and `⌘]`. They go through what this window showed: sessions, agents, the
  inspector, [all sessions](#all-sessions), and the page for a new session. A session that was deleted is passed over. Like the choice of a session, they stop nothing.
- **Model, effort, and permission mode** are under the message field, at its left. Cost and how full
  the context is are at its right. Each opens its choices.
- **A model is named without its provider.** In a menu, models stand under the name of their provider, and its logo is beside that name, not
  beside each model. Under the field it is beside the model in use. A provider without a logo has a plain server. Once a session has messages, the menu
  says for each other model what reading the conversation again costs, once. A provider's name is beside the model
  only when two usable models read the same.
- **These menus are Servo's own**, with an icon that is on the line of each name and says something, such as the bars of an effort. The arrows, `Return`, and `Esc`
  go to an open one, and a click beside it only closes it. They open below their button, and above it when there is no room, lined up with its left edge or, at the right end, its right edge. The menu bar is the system's.
- **Each of the three has a skeleton** until Servo has said what it is. What was found in a folder the last time shows at once, and is read again.
- **Each permission mode says what it does** in its menu. `Auto` also has a button that opens [its
  settings](#settings), where the reviewer is chosen.
- **The context is a ring** that fills. Its color goes from green, up to 30%, over yellow at 50% and orange at 70% to
  red from 90%. A click shows what takes the space: one bar with a colored segment for each part, where those under 0.5% of the window share a grey one, and a row for each with its color, its size, and its share of the window, the largest first. The parts are the conversation, the output of commands, the system prompt, the tools, the commands, the MCP servers (their lines in the command list, and all that their commands printed, such as instructions, tools, and answers), the skills, the agents, the workflows, and the context files. `Compact` and `Open inspector` are below. What another
  plugin adds to the prompt has that plugin's name, and what takes nothing is left out. The
  [session's budget](#cost-and-budget) is planned below them.
- **Windows and tabs** are the system's own. A session can be open in several windows. The app opens
  where it was left. The window is as large as the screen lets it be until the owner gives it another size or place, which is kept.
- **Every click and key shows something within 40 ms**, a skeleton where the rest takes longer. That holds for windows, pages, menus, folders, sessions, and commands,
  and however slow Servo is. An answer that comes within 20 ms has no skeleton before it.
- **The main window appears empty, in its own color**, and with the logo when its sessions take longer than 0.12 s. It is seen once that is painted, and after 5 s at the latest.
- **The windows of the settings and of the quick window are made before anybody asks for them**, since macOS needs most of the time to make one. That of the settings is made a second after the main window is there,
  opens without a movement, and stays ready when it is closed. The first time it shows the shape of its page while its `servo rpc` starts. That one goes on, so later all of it is there at once. Closing the
  settings takes them back to their first page and drops what was typed. They load only what they draw, not the whole app.
- **Closing a window stops nothing.** Quitting while sessions work names them and asks: `Leave them
  working`, which `Return` gives, `Stop them`, or `Cancel`. A session that is also open in a
  terminal is always left. Logging out and restarting for an update leave everything without asking.
- **When the window is narrow**, the panel goes first, then the sidebar, each with a button that
  brings it over the conversation. A long title fades out at the end. Under the pointer it
  slides by until its start comes round again, and with reduced motion it is shown whole beside the pointer.

### The sidebar

- **It is there once there is a session.** Until then the window has no sidebar, and the button for the settings
  is at its bottom left.
- **It shows what belongs to the app**: the workspaces that the owner opened in it, and in those the sessions that were started or
  continued there, or by an [automation](automations.md). A folder is opened with `Open folder…`, on the first start, or by [`servo app`](#servo-app).
- **A workspace is called `Project`** wherever the app names one.
- **The terminal's sessions are hidden at first.** `Show terminal sessions` in the [settings](#settings) shows them in the same
  workspaces. Nothing else in the app says that there are some. What is hidden is also left out
  of `Needs you`, [all sessions](#all-sessions), the search, the menu bar, and notifications. One that the owner
  continues in the app is shown from then on. A session whose [source](rpc.md#about-sessions) is `run`, or that has none, counts as the terminal's.
- **A workspace can leave the sidebar** with `Remove from Sidebar` in its context menu. Nothing of it is deleted, and opening the folder brings it back.
- **Its right edge drags**, from 200 to 480 points wide, as long as the conversation keeps its room. The width stays for the next start, and a double click goes back to the usual 272.
- **The conversation slides with it** when it opens or closes, and with the side panel too, in line with the message field. It is laid out once before it moves, so a long one slides as evenly.
- **At the top are the button for a new session**, a pen on a square, and under it a field that searches the sidebar.
- **The search leaves what fits as the owner types**: each session with every word in its name or in that of its project, the cards at the top included, and each project that is called so. What is folded
  is open meanwhile. `Return` opens the first, `↓` goes to the list, and `Esc` or the `×` empties the field. It stays until then, but not for the next start. What was said, files, and commands are found with [`⌘K`](#search-everything).
- **At the bottom are `Settings` and, across from them, one button, `⋮`, by owner decision.** Its menu has `Automations`, `Workflows`, `Memory`, `Reflection`, and `Usage`. `Settings` always has its row. Under the pointer each has a pin, which gives it a row over `Settings` and takes it out of the menu. The same place on that row puts it back. At first nothing is pinned. The order is always that of the menu, and once all are pinned there is no button.
  What waits is a quiet number at each, drawn alike for all. While automations that need the owner are in the menu, their number stands beside the `⋮` too, by owner decision. The app keeps what is pinned.
- **The button for a new session opens a menu**: `New Session` (`⌘N`), `New Project…` (`⇧⌘N`), and `Open Folder…` (`⌘O`). It is the same while the sidebar is hidden.
  The `+` of a workspace starts a session there at once. A new session never opens the panel when it was closed.
- **A double click on a session's name changes it in place**, here and in the toolbar, with `Return` and `Esc` as above. The first click opens the session at once.
- **The keyboard goes through the list**: `↑` and `↓` open the session above and below, and the list keeps the keyboard. `Return` renames the one in view, and `⌘Delete` archives it, which `Undo` takes back. From anywhere, `⌥⌘↓` and `⌥⌘↑` go to the
  next and the previous one.
- **A session with a message that was not sent has a small pencil**, while another one is in view.
- **Sessions that call the owner are first**, whatever their workspace and however the rest is grouped, and without a heading. Those that wait for an
  answer come before those that stopped, and among each the one that is there longest. The session is only there meanwhile, and goes back to its place once it
  is answered or seen. A filter does not hide it. The workspace says at its name how many of its sessions wait for an answer.
- **Three of them are shown**, and under them a line says how many more there are. A click on it shows them all.
- **Each is a card with the icon of its kind, the name of the session, quiet, and under it in bold what it is about.** It has no details: no command, no
  tasks, and no reasons. They are in the session, which a click on the card opens. A chevron marks a card that only leads there, and a button is for what
  can be done on the card.

  | Kind | Looks | Says | On it |
  | --- | --- | --- | --- |
  | Question, also of a goal that needs input | Blue sign | The question | Its choices, if they are short |
  | Plan | The plan's sign in the accent color | The title of the plan | A chevron |
  | Permission | Violet key | What the command is for, in the model's words | A chevron |
  | Warning: Auto-Merge is paused | Amber sign, ground, and outline | `Auto-Merge is paused` | A chevron. It leads to the pull request |
  | Error: a turn failed | Red sign, ground, and outline | What went wrong | `Try again`, where that can help |

  Only the last two are trouble, so only they have a color beyond their sign. They have an `×` too, and go by themselves once their session was opened.
- **The sign of each kind is the same wherever a session is named**: in [the search](#search-everything), on the page of [all sessions](#all-sessions), on the card beside a
  row, in [the attention line](#the-attention-line), in [the menu bar and the quick window](#the-menu-bar-and-the-quick-window), and on [notifications](#notifications).
  The words beside it have the color of text, so amber is left for warnings.
- **An automation that failed has no card.** Its page says so, and the mark in its line.
- **A short question is answered on that card**, without opening the session: one of up to 160 characters on one line, with two or three short choices.
  Anything else opens the session. The card doesn't show a command, so a command is approved only in the session, where all of it is in view.
- **`Pinned` is next**, with the sessions that the owner pinned. Then come all others, under `Projects` and grouped by
  workspace. A workspace is a project as the [sessions screen](sessions-screen.md#the-screen) has it:
  a repository with all of its worktrees, or a folder.
- **`Chats` stands between them**, with the [chats](#chats), which belong to no workspace. It stays a section of its own however the sessions are grouped, folds with a click on its icon, and starts a chat with the `+` that shows under the pointer. `Pinned`, `Chats`, and `Projects` each have an icon before their name.
- **A row is a title with its marks at the right.** The last one says whether the session needs
  the owner, works, is finished, or has failed, and is not there when it has nothing to do. Before it is the one of
  [its pull request](#pull-requests). Under the headings nothing stands before a title. A name has the whole width, until the time shows under the pointer, and then [a card](#a-card-about-a-session).
- **A workspace shows its 10 latest sessions**, with one that works always among
  them, and the rest on a click. One without a session is its name alone.
- **A workspace's name opens [its sessions](#all-sessions)**, its icon folds it, and a double click on the name changes it in place, with the conversation still in view: `Return`
  keeps the new one, and `Esc` the old. The heading `Projects` opens those of every workspace, and so does `Sessions`, which it is called without groups.
  The icon of `Projects` folds all of them, and stays a chevron while they are folded.
- **Under the pointer a workspace has two buttons**: [its settings](#settings), and a `+` for a new session.
  A click on the `+` opens its menu: `New Session`, or one that starts from a branch, a pull request, or a worktree that exists. A double click
  begins a plain session at once.
- **One menu groups, sorts, and filters.** Its button is on the line of that heading, and the menu opens below it. Groups are by workspace, by status, or none. The order is
  by last activity, name, status, or the state of the pull request: open, draft, merged, closed, and then none. The filters are status, branch, the state of its pull request (draft, open,
  merged, closed, or none), and where a session was started: the app, an automation, or, when they are shown, a terminal. Each filter takes several
  choices, such as draft and open. The same menu closes or opens every group, and marks everything as read. These choices
  belong to the app, not to Servo.
- **`Show` in that menu adds to every row**: the repository and the branch, on a second line, and the time. It also has `Archived`, which adds those.
- **A context menu** on a session pins, renames, inspects, stops, exports, marks as seen, archives, and
  deletes it, copies its ID, and opens its pull request. Pinning is only there, and not on the row. Keeping a session whole is on
  the page for [storage](#storage).
- **No workspace has more room below it than its rows have.** The sections are 16 apart.
- **Rows do not move** while the pointer is over the sidebar.
- **Its rows are 32 points high with text of 13**, whatever icon size the system is set to, and a name fills the row from the
  same place. `↑` and `↓` go from session to session.

What the context menu does:

- **`Inspect` opens the [inspector](#the-inspector) of that session**, whichever is in view. Back leads to what was.
- **`Archive` hides a session at once**, with a line above the rows at the bottom of the sidebar that can undo it for 6 seconds. The
  menu's `Show` has `Archived`, which lists them dimmed, and [using one brings it back](session-library.md#archiving). A
  session that runs has no `Archive` and no `Delete…`.
- **`Export…` asks for the form**, [Markdown or JSON](session-library.md#exporting), and for Markdown whether to include
  thinking. It says that keys which Servo does not know may still be in it. macOS then asks where to save. A file that the owner replaces stays until the new one is whole.
- **`Delete…` says what goes and what stays** before it does anything: the messages and agents, the size, the cost that leaves the
  totals, and the branch or worktree that is kept. `Cancel` has the keyboard. When it would lose [the only copy of some
  work](session-library.md#deleting), the dialog says that first.

### A card about a session

A card beside a row says what the session is about without opening it. It has at most three parts:

1. The title, when it was last active, and what it does now: the question it asks with its command, the step that runs, how long
   the last turn took, or why it failed. Under that are the first two lines of its last answer, or of the owner's message while it works.
2. A line for each of these that it has: the workspace, the branch and whether it is a worktree, the pull request and its state, the
   files with the lines added and removed, the agents and jobs that run, and where it was started when that was not the app.
3. The model, the effort, what it cost, and how full the context is.

- **It comes after half a second**, and at once on the next row while one is open. It goes when the pointer leaves the row and the card, and
  on a click, a scroll, `Esc`, or an open menu. The keyboard on a row shows it too.
- **It only informs.** It takes no focus and has no buttons, so nothing is approved from it by accident.
- **Looking changes nothing.** The card is read from [the row and the stored log](rpc.md#about-sessions). It starts no host and does not mark
  the session as seen.

### Pull requests

A session with a pull request on GitHub shows that at the left of its row, with an icon for each
state: draft, open, merged, and closed. It is one of a [branch that holds its work](github.md#the-branches-of-a-session): the session or an agent of it committed there, pushed it, or opened the
pull request, or the session was started from it. The branch that its folder is on does not count, since others work there too. When several have one, the last branch counts, and the newest one of it. The number and state are on
[the session's card](#a-card-about-a-session).

Servo [asks GitHub](github.md#pull-requests-by-branch) for them, for trusted projects only, once the owner has
[signed in](github.md#signing-in). Signing in is a choice, on the [first start](#how-it-looks-and-moves) or later in the settings.

- **Without it nothing about pull requests is shown**: no icon, no filter, and no order by them. The menu of the `+` has `Sign in to
  GitHub…` in the place of its pull requests, and that is the only reminder.
- **A lookup that fails shows nothing** in the sidebar. The [page for GitHub](#github) says why.
- **An existing `gh` login does as well.** Servo uses it when the owner has not signed in, and needs no `gh` otherwise.

### All sessions

A page in the place of the conversation and the panel, for finding one session among many. It opens from the name of a workspace, in the sidebar
or in the toolbar, with only the sessions of that one, and from the heading `Projects`, `⌘K`, or `⇧⌘A` with all.

- **At the top are a search**, in names and messages, the workspace, the state, and the grouping: by state, workspace, or date. The workspace it was
  opened from is one of these filters, with a button that takes it away.
- **`Needs you` and `Working` are cards**, with what the session does or asks, the last message, and what [its card](#a-card-about-a-session) says. A
  command can be allowed with `Once` or refused there, under the rules of [the card in the conversation](#being-asked), when it is one short line that Servo asks about as a whole. Any other question opens the session.
- **`Finished` and `Idle` are rows**, with the workspace, the branch or pull request, the changes, the cost, and the time. A click opens one, and the
  context menu is that of the sidebar.
- **Several can be selected**, to stop, archive, export, or delete them. Deleting says once what goes and what stays, for all of them.
- **It stops nothing**, and is a step for back and forward. `Esc` leaves the search, and then the page.

### Workspaces

A workspace has a name, an icon, and a color, and the owner can change each on [its page of the
settings](#settings). The name starts as the
folder's, the icon as a folder, and the color as gray. The color is on the icon, here and in
the toolbar, and never on the name. A setting turns icons and colors off.

- **14 colors**, gray among them, each with a shade for light and for dark that has a
  contrast of at least 4.5 to 1 on the sidebar.
- **310 icons** from [Lucide](https://lucide.dev), in 15 categories such as `Code`, `Business`, and `Nature`. The categories stand beside the icons, and a click on one goes there. A
  field finds an icon by its name, by another word for it, such as `money`, or by its category. An icon that was offered once stays, since a workspace may have it.
- **[Servo keeps them](rpc.md#about-workspaces)**, by the project's root, in the owner's
  Servo home and never in the repository. So they are personal, and every surface can show them.

### Chats

A chat is a session without a workspace, to ask or try something. It has the same field, model, and
inspector, and no branch, files, changes, or pull requests. Its panel has the browser, agents, a workflow, the pages of widgets, [canvases](canvases.md), and, once it has
a folder, the terminal. A file that it names opens in the owner's editor. It works in an
empty folder of its own under `~/.servo/app/chats/`, without Git, which Servo makes and deletes with it
([ADR-0108](../adr/0108-a-chat-is-a-session-in-a-folder-of-its-own.md)).

**A chat can become a project.** `Make a project` stands beside its name in the toolbar,
and is in [search](#search-everything) too.

- **It asks for three things**, each with a default, so `Return` is enough: the name, which starts as the
  chat's title; the folder, which starts as that name in the folder last used for a project, or `~/Projects`, or beside the workspace in view when there is neither; and
  `Set up git`, which is on.
- **The chat goes on in the new project** with its whole conversation, and the files that it made. Its row
  moves from `Chats` to the new workspace, and the panel opens on its files.
- **Git starts without a commit**, so those files show as new and the owner makes the first one.
- **It waits for the turn to end.** The button is off while the chat works or has a job running.

### A new project

`New project…` (`⇧⌘N`) stands in the menu of the button for a new session, in the one that picks a workspace, below those there are, in [search](#search-everything), and in the menu `File`. It opens a dialog, which asks for the same three things as a
chat that becomes a project, with the same defaults, and the name is empty. The folder is new and stays empty, and the
session that is being written starts there, or else a new one opens. [`workspaces.create`](rpc.md#about-workspaces) makes it.

### The light of the message field

Two cyan lights are on the rim of the message field, half a turn apart, and say what goes on. They go around clockwise:

| State | They |
|---|---|
| The field is empty | Rest at the middle of its upper and lower edge, dim |
| Text is in it, with the keyboard or without | Drift, a turn in about 33 seconds, brighter |
| The owner types | Go a little faster, until about half a second after the last key |
| Servo works | Go around in about 4 seconds, bright, each with a faint tail in teal, blue, purple, pink, and amber |

- **Servo's work counts most**, then typing, then the text. While Servo waits for an answer, it does not work.
- **In light mode all of it is fainter**, because it stands out more on a pale ground.
- **Nothing jumps.** Speed and brightness ease from state to state. When all is quiet again, the lights roll on to the next middle and dim.
- **With `Reduce motion` they stay in the middle**, and only their brightness and color change.
- **A draft that waits in a window without the keyboard does not move them**, so it costs no power.

### The branch menu

The branch's button in the group at the right says in its tip which branch the session works on, with another icon in a worktree. Without a repository there is none.

- **It lists the current branch first**, with how many files have changes, then the others, the newest commit first. One that only `origin` has says so. From nine on they can be searched.
- **A click switches the folder.** Servo refuses while files have changes or a session is at work there, and the reason stands above the message field.
- **`New branch`** asks for a name in its row, makes the branch, and keeps what is not committed.
- **`Work in a new worktree`**, in a session that has not begun, gives it one with its first message. Choosing a branch then says where the worktree starts, and switches nothing.
- **`Move to a new worktree`**, in one that has begun, [moves it](rpc.md#about-sessions) with the changes that are not committed. The folder it leaves stays as it is.
- **The session's pull request is there too.** While it has an open one, a row opens its page and a switch turns Auto-Merge on or off, with what the owner has to agree to first under it. Otherwise
  the menu has `Create PR` and `Create PR with Auto-Merge`, when [there is something to create one for](#the-pull-requests-view).
- **While Servo does one of these**, the button says so and can't be pressed.

### A new session

The message field is in the middle of the conversation, under `New session in` and the workspace's name, and moves to
its place with the first message.
Under it, where cost and context will be, the owner picks the workspace, `Chats`, [a new project](#a-new-project), or another folder.
The branch button says where the work will happen, such as `New worktree from main`. The panel is closed. Once the
owner opens it, it shows the files of the chosen workspace, so lines can be attached before the first message. Nothing is
stored before that, as in the terminal.

**One tip is at the bottom**, of the kind that the terminal shows in an empty conversation, with the app's
own shortcuts. Each new session shows the next one, and a setting turns them off.

### Automations

The [menu at the bottom of the sidebar](#the-sidebar) opens the page, with a number when some [automations](automations.md) need the owner. The rows that are pinned there are as wide as those of the list and answer the pointer as they do.

- **The list** has what all of them cost today, and the automations in three groups: `Needs you`, `On`, and `Off`. A row says when it runs, in which workspace, and what it did last. It has a switch, or `Look at it` for one that is no longer what the owner approved.
- **The page of one** has its task or workflow, its scripts, its last runs, and beside them the facts that `/automation` shows. `Run now` asks first when a limit of the day is reached. `Test it` says what its checks find, and starts nothing.
- **One that changed** says so at the top of its page, with what is different and the hosts that are new. Only from there, or from the sheet with all of it, can it be turned on again.
- **`New automation` opens a form**: what Servo should do, when (at a time, on GitHub, for new commits, or when files change), in which project, in a worktree or not, and what one run may cost. It writes the file with [`automations.create`](rpc.md#about-automations-and-workflows). `Save and turn on` is the owner's yes to what the form says, `Save, but leave it off` only writes it. The ideas on the empty page fill the form.
- **`Ask Servo instead`, and changing one**, begin a message to Servo in plain words. Servo proposes it on a card. Scripts, workflows, and limits that the form has no field for are made this way.
- **A run** is a session that begins with a card: which automation started it, what set it off, and what it asked for. That is never drawn as a message of the owner's. What the last run said stands folded below it.

### Workflows

The same menu opens the [workflows](workflows.md), by the folder that they are in. The page of one has its steps as a diagram, and below it what each step does, or its file. `Start…` asks for its inputs and its project, and starts it in a new session.

While one runs, its line in the conversation is a card with a bar for each step. The tab `Workflow` of the [panel](#the-panel) has the diagram over every step, with the chosen one in full. In the narrow panel the steps that run for each entry are drawn once, and a click on a step chooses the entry that is there now. In the whole window the diagram has a row for each entry. Lines, frames, and finished steps are gray, and a step at work has a border in the accent color. A step that failed can run again or be skipped there, and the run can be stopped, continued, and saved. `Save` asks whether it is for this project or only for the owner. In a chat, which has no project, it is for the owner.

A step at work shows the last things that its agent did and what it does now, a line for each, from the agent's own conversation. Over the message field a chip has the name of the workflow and how far it is, beside the one for the agents. Both look alike, stay for as long as something runs, and end with a spinner, or begin with a dot when one needs the owner.

When a group [ends early](workflows.md#choosing-among-many), the entries that it left out are one box in the diagram, and none of them counts as done.

**A question of a step** that is long has the sentence that asks as its title, with what the file says after it. All that stands before it is below, as Markdown in normal weight, and scrolls. Servo names that sentence (`asks`) and takes it only from the file, so no step can write what the owner is asked. A field takes the comment that goes with the choice.

**The task of a step** opens the conversation of its agent as a card of the workflow, not as a message of the owner. What earlier steps gave stands below it by name, and opens. The lines that hold it apart are only for the model, which gets the same text as before.

While it works, a button with its name and how far it is stands over the message field, left of `Agents`. What an agent said is drawn as the Markdown that it is. A question of a step is a card over the message field, as every question is.

### Memory, reflection, and usage

The [menu at the bottom of the sidebar](#the-sidebar) has these three pages too, the first two with the number of what waits for the owner. `/memory`, `/reflect`, and `/usage`, `⌘K`, and the line over the message field open them too. Each is about all projects in the sidebar.

- **Memory** has what waits for the owner's yes, then the [memories](memory.md) of each project and those for every project. One opens in its place, to edit, mark, move, or remove it, and its text is drawn as Markdown that keeps its lines. A search looks in all their words.
- **Usage** has the cost by model and by day, for one project or all, and for a span of days.

#### Reflection

- **The list** has what [reflection](reflection.md) cost today, the suggestions to decide on, the accepted ones with what became of them, the memories that it changed with `Undo`, and behind one line the sessions that it read. While it is off and has nothing to show, the page says what it does, with `Turn on`.
- **One suggestion** is a page of its own: what it changes, or for a workflow its diagram with its steps or its file, and beside it what the owner said, what happens on a yes, and which model wrote it. The same words said several times are one line with their number.
- **It can be accepted once its end was on the screen**, and the buttons stay at the top. The button names the place, `Accept in a new branch`, and the arrow beside it has the [others](reflection.md#where-an-accepted-change-goes) and `Create PR right away`, which is off at first. `Accept` and `Decline` can be undone from the sidebar for 6 seconds.
- **`Create PR`** is on the first accepted row of a branch that has none, and then its number is there.
- **`Review with Servo`** starts a read-only [review](reflection.md#reviewing-with-a-model) with a first message begun. Nothing is sent before the owner does.
- **`Set up`** has the settings of `/reflect setup`.

### Search everything

`⌘K` opens a field over the window that finds sessions, files of
the workspace in view, commands, and settings. With nothing typed it lists the sessions that call the
owner, in the order of their cards and with what each is about, its project, and [its sign](#the-sidebar), and those used last. From three letters on it also finds what was said in a session, and a match shows its line and
opens the session there, with the field of `⌘F` open on the longest word that was typed. `Return` never takes a result of what stood in the field before. The arrows and
`Return` choose, and `Esc` closes it.

The words of a name can come in any order. A file is also found by letters of its name with others between them, after all that have what was typed as it is, and so it is for `@`. Every action of the menus that can be used now is among the
commands, with its shortcut.

### How it looks and moves

- **It follows Apple's Human Interface Guidelines** for macOS 26, but without Liquid Glass.
- **Nothing lets through what is behind it** ([ADR-0183](../adr/0183-nothing-in-the-mac-app-is-see-through.md)): no window, sidebar, menu, or dialog. Only around the quick window, which has a shape of its own, there is nothing.
- **Only the message field has a rim and a lit edge.** Its ground is one flat color, in dark mode that of the sidebar. Every button is one flat color, without a rim or a shadow. Menus, cards, and widgets have the thin plain outline of the sidebar.
- **`Send` has the color of what it does:** teal to send, and while a turn runs blue to steer and orange to queue, as in the terminal. Holding `⌘` turns it to the other of the two. The messages that wait over the field are marked in the same colors.
- **Two grounds carry everything**: that of the window, and one step beside it for the sidebar, the panel, and cards. A control on them is one step further, and what is chosen one more. In dark they are cool grays, without the purple of the brand, and in light they are cream and sand.
- **Code stands out from the side panel.** Code, changes, files, and terminals have the ground of the conversation, set into the panel with a small edge. In dark mode that is a step darker. The browser's first page stands on the panel itself. Lines that did not change have no tint.
- **Code in a message has an outline** and no ground of its own, with its language in the top line, as in the terminal. The button that copies it shows under the pointer and with the keyboard.
- **Code has the terminal's own colors**, the same values in dark and in light, unlike the rest of the app, whose colors are softened. The same part of it has the same color in both, and words of the language lean. That
  holds in messages, files, the editor, and changes. Words in Markdown and HTML have the color of text. The terminal writes `app/page/test/code-colors/`, samples in 21 languages with the color of each character, and a test holds each of the two to them.
- **Each line that Servo says of the session has an icon** for its subject, such as the model, the name, or what was allowed, and it is the one that the subject has elsewhere in the app.
- **Text has two tones**, and only headings, titles, and buttons are heavier. Icons have lines of 1.5 points at any size, and those of the projects in the sidebar and of the work in the conversation 1.25, by owner decision.
- **Finished work is one sentence with one icon**, such as `Thought for 4.2s, ran 3 commands`, with its arrow after the words.
- **The icons of workspaces have strong colors of their own.** Those that tell states and code apart are softer in dark.
- **Color says something.** It is on a workspace's icon, a state, code, and the button to press next.
  Buttons that are on, folders, what the owner wrote, and the settings have none, and the settings look like
  those of macOS. In dark, a chosen row and every button that is not the one to press next are gray.
- **The app's icon is `docs/brand/servo.icon`**, which the project uses from there, so there is one of it.
- **The title bar has no ground of its own**: no band and no line. The conversation fades out below it.
- **`⌘+` and `⌘-` zoom every window as a browser does**, from 75% to 200%, and `⌘0` goes back. `⌘=` zooms in too. The
  app remembers it. The window's own buttons keep their size, so what is beside them stays clear of them
  and level with them at any zoom: from 125% on, what is in the top strip grows only as far as it has room there. In full screen macOS hides the buttons, and their gap closes: the sidebar's button then stands over the icon of the search, also while the sidebar is hidden.
- **A menu stands 6 points from its button**, or from the group that the button is in, and at one line with a side of it. Where the window ends it moves in.
  Its lines and what its rows begin with are 16 from its edge, and a small button in a row has the same room above, below, and beside it. A test measures that in every menu.
- **Everything answers the pointer.** What can be clicked has the hand and a hover state, text and the message field have the text cursor, and an
  edge that can be dragged has the arrows for it. What cannot be used now has the plain arrow.
- **A menu goes to what is typed**, to the entry whose name begins with it, and with `Home` and `End` to its ends, as the system's do.
- **Menus have an icon for each entry**, except for models, whose provider has its logo where it is named.
- **One row of a menu is lit**, the one that the mouse or the keyboard came to last.
- **Nested corners have one center.** The outer radius is the inner one and the gap between them. macOS rounds a window with a toolbar by 26, so Servo's
  windows have an empty one, and the sidebar and the panel, 8 inside them, have 18. In full screen it is gone. A menu has 16, and its rows, 6 inside it, have 10.
- **A button that is only an icon has corners of about a third of its height**: 10 at 32 points, 9 at 26, 8 at 22, and 7 at 20. Round are the buttons
  in the header over a conversation, those in the message field, and the `+` after the tabs of the panel, which is 26 wide.
- **Shortcuts use Apple's symbols** — `⌘`, `⇧`, `⌥`, and `⌃` — in Apple's order
  (`⌃⌥⇧⌘`) and without `+`: `⌘K`, `⇧⌘Z`, `⌥⌘Esc`. Menus, hints, settings, and the
  quick window draw them that way, never `Cmd+K` or `Shift+Command+K`.
- **The app brings its fonts**: Geist for the interface and the conversation, and JetBrains Mono for code, inline code, commands, changes, files, and
  the terminal. Code has no ligatures, so `->` and `!=` look as they were typed. Characters that a font lacks come from the system's. Both are under the SIL Open Font License 1.1, and
  the license of each ships with it.
- **Text is as heavy as its font**: the app turns off the smoothing with which macOS makes text heavier, by about a third in dark mode.
- **The colors have the terminal's hues** ([DESIGN](../DESIGN.md)), adjusted for a window, which has large areas and small icons that a terminal has not. In dark they are
  a little calmer, and in light a little stronger, on a paler page. Text has a contrast of at least 4.5 to 1, and an icon of 3 to 1. The main
  button, a switch that is on, and a ticked box are a deeper teal than the accent, with light text. A switch is flat, on and off, and so is the button. Under the pointer it gets a little lighter, and pressed it sinks in. The theme is
  light, dark, or the system's.
- **Nothing waits for an animation.** A click or key takes effect in the first frame, each movement
  can be interrupted, and none is longer than 280 ms, except for the logo while the app starts, the light on what was copied, and the
  [light of the message field](#the-light-of-the-message-field). With `Reduce motion` nothing travels.

- **A spinner says that a session works**, or something that belongs to one, such as a job or a program in a terminal. It is three dots in the quiet gray of the icons,
  which bob one after the other and brighten as they rise. With `Reduce motion` they stand still. What loads has a skeleton instead: gray bars in the shape of what comes,
  which fade a little in and out. It shows after 20 ms, so what is there at once doesn't flash, and `Reduce motion` keeps it still. What is read again stays as it is
  while the arrows of its button fade in and out, and a wait for somebody, such as GitHub's answer to a sign-in, is said in words that do. The checks of a pull request run on GitHub, so one that runs has a still icon.

**While the app starts, the window is empty**, without the shape of what comes. After 0.12 s it shows Servo's logo in dots with a little depth, as
[the terminal draws it](../DESIGN.md): white, or in the text's color in light mode, fading to teal at the lower right.
It is as large, as dim, and as slow as there: 384 points, one sway in 16 seconds, and one turn in 60. `Loading` pulses below it, until the sessions are there. With `Reduce motion` both are still.

**The first start** shows one page in the whole window, without a sidebar: `Choose a folder`, then the trust
question for it, then the [guided setup](provider-setup.md) when no model is configured. Each step
says what is next, and a setup that is closed unfinished comes back to this page. The trust question
has no button on `Return`. While the app reads the shell's environment, below, it says so.

How these pages work:

- **`Folder`, `Trust`, `Provider`, `Model`, and `Permissions`** stand at the top as breadcrumbs, and each one behind the owner can be
  opened again. A step that is not needed is left out, such as the provider when one is configured. `Provider` stands until its key
  is answered, and `Model` after that.
- **The first page also has `New project…` and `Just chat`**, which need no trust question.
- **The trust page lists what the folder brings**: its `.servo.json` and what that changes, MCP servers, skills, and agents.
- **Providers whose key is in the shell, or that answer on this Mac, come first** and say so. A key can also be pasted. The app
  checks it with a request that costs nothing, and lists the models that the provider answers with. An address from the public
  catalog is shown whole and needs a yes before a key is asked for.
- **[Who checks commands](provider-setup.md#who-checks-commands)** comes after the model: a model, with what 100 checks cost, or none. One whose
  provider gets no commands today says who will receive them, and asks for its key there. Nothing is written before this page is done.
- **The last step offers GitHub**, with `Sign in to GitHub…` and `Not now` as equals. It says what signing in
  is for, and that only [Auto-Merge](auto-merge.md) changes anything on GitHub. The app shows a short code, copies it, and opens the page on GitHub that asks for it. Then it
  says who is signed in, and whether Servo can see the chosen folder's repository. If not, `Choose repositories…` opens
  GitHub. `Start` works either way. The step is left out when `gh` is signed in already.
- **It ends at the field for a new session**, with the folder and the model chosen.

## The conversation

- **All of it is one column**, at most 820 points wide and with 24 at each side. Messages, cards, code, and the message field have the same left and right
  edge. The text under the field stands on solid ground, so nothing shows through it.
- **The newest 200 blocks are shown first**, and older ones load as the owner scrolls up. The view
  stays at the end while it is there, and stays put when the owner has scrolled away, with a button
  that says how much is new.
- **It scrolls past its end**, as [in the terminal](../DESIGN.md), until a little of the last message is left at the top. What comes next fills the
  room below, and the view moves up again once that is full. Sending a message keeps the room, and `Go to the End` gives it back.
  When something folds at the end, what is above it stays where it is.
- **While the view follows the end, text only ever moves up** (`S1021`). A command that goes into its fold, a card that closes, and
  a message field that gets lower leave room, which what comes next fills. When a row in the middle grows, what is above it moves up.
  A card that opens takes the text up with it, so it never covers the last line.
- **Sending a message moves nothing**, wherever the owner has scrolled to.
- **The view glides** as a reply grows, and does not go down line by line. The owner's own scrolling always wins: the first small turn up leaves the end, and
  the view is not moved again until they are back there.
- **A word stays on its line** while a reply grows. Only its last parts are read and drawn again, however long it is.
- **A conversation opens at its end.** Nothing scrolls there, also when its messages, pictures, or diagrams come a moment later.
- **The scroller reaches from below the title to the bottom of the window**, whatever room there is past the end. Its knob is
  8 points wide, 11 under the pointer, and never shorter than 56. It shows while the owner scrolls and while the pointer is at
  the right edge, or always when the system's setting says so.
- **Work is folded**: commands, thoughts, skills, and answered questions next to each other are one line until a click
  opens it. A command that failed or was stopped folds and counts like any other, and is red only in the open fold. The line says how many were refused, since those did not run. A setting shows everything. How long it took is at the right under the pointer.
- **Each step in an open fold has a row of its own** (`S1151`): its icon, what it was, and in quieter letters the command. A row opens in place to the thought, or to the
  command and its output. Its icon turns into an arrow under the pointer and while it is open, and a thin line down the side says what belongs to it. A thought is in italics.
- **Finished work says what changed in files** (`S1148`): the line ends with `Changed 5 files +29 −6`, or `Created` or `Deleted` when that is all of them. A file counts
  once, and the lines are those of each command added up. A command that changed one file has the name of the file beside its description, and one that changed more has their number, each
  with its lines and an icon for a new, a changed, or a deleted file. What changed [comes from the checkpoints](visibility.md#sdk-additions), so a command that they no longer keep
  shows as any other, and so does one of an agent or a chat, and one whose call has the same id as another, since a provider may use an id again.
- **Such a row opens to the diff**, in a box at most 420 points high with [unchanged lines folded](#the-panel), or to a row for each file that opens the same way. The last row in it
  has the command and its output. A button on the row of a file shows it in Changes, which says so when the file is not different any more. Looking at a stored session reads all of this without starting it.
- **Each kind of work has the icon that the docs have for it**: a dashed bubble for thoughts, a prompt for commands, and those of jobs, questions, skills,
  memories, MCP, agents, and hooks. A folded line has one before each of its parts, and its arrow after the last.
- **A thought is at most 240 points high**, and a longer one scrolls in that room, fading out where there is more. One that goes
  on follows its newest line until the owner scrolls away from it.
- **How much shows is a setting**: [`app.bash_verbosity` and `app.transcript_verbosity`](config.md), with the values that the terminal's have.
  By default a command has its first line beside its description. With `output` its output is open from the
  start, in as much room as a thought has. With `full` nothing folds. The app reads them again when the owner comes back to it.
- **What goes on now is one line that stays** (`S1151`), from the first step until there is something to read or to answer. It always has the same height, and only its
  words change, which fade into each other. A step shows for at least 1.2 seconds, and then the newest takes its place. One that is over stays until another comes. Its time
  shows after two seconds.
- **What is short or not ready does not show there**: a thought of less than 0.8 seconds between two commands, and a command while the model writes it, which is
  `Writing a command` once that takes longer than 1.2 seconds.
- **A thought that goes on** is `Thinking` and its newest line, once that is whole or fills the row. Each line stays for at least 2.4 seconds. A click shows the thought.
- **The text of a reply comes evenly**, at most 132 ms late, and each part fades in over 250 ms. `Reduce motion` turns this off.
- **`New since 14:02`**, in the accent with a line at each side, stands above the first block that came while the owner was in another
  window. It goes with the next message, and is not there when nothing came. It stays at its place while new work folds.
- **What a copy button took lights up** for half a second: the message, the reply, or the code.
- **A warning, an error, and a hint begin with that word**, `Warning:`, `Error:`, or `Hint:`, as [in the terminal](../DESIGN.md), and their texts stand in one column.
- **Each text that stands by itself begins with a capital**, also one that Servo wrote for the middle of a line in the terminal. A name stays as it is, such as `gh`, a path,
  or a branch. A warning or an error has the triangle as its icon.
- **The line that says why Servo went on by itself has the icon of what it was**: jobs, agents, a workflow, a time, another session, the goal, or a pull request. It reads `Servo continued after 2 agents finished`, or `Servo continued because the goal is still open`.
- **A finished turn ends with one line**: how long it took, what it cost, and the lines that it added and removed.
- **A message has buttons under the pointer**, below its text: undo from here, fork from here, and copy.
- **A message shows its images above its text**, and a click opens one large. Other files are named in the message.
- **Looking starts nothing.** A saved session is read from its log, and its host starts with the
  first message or command.
- **Text can be selected across blocks and copied** as Markdown or plain. Code has a copy button and
  colors. A picture is shown, and a link opens in the browser after the app shows where it leads when the
  text says otherwise.
- **[Markdown](#markdown) is drawn in full**, diagrams included.
- **`⌘F` finds text** in the whole conversation: messages, replies, thoughts, commands, and the output that the conversation shows. The field is at the top right,
  with the selected words in it. The search begins at the newest place that is in view or above it, `Return` and `⌘G` go up to an older one, and with `⇧` they go down.
  - It counts from the newest, `2 of 8`, and reads older blocks meanwhile without loading them into the conversation. They are loaded when the search goes to one.
  - Every place in view is lit, and the one it is at more than the others. Folded work opens around it and closes again when the search goes on. `Esc` ends the search, and what is open then stays so.
  - Upper and lower case are the same, and so is any space between two words. Nothing is found across two paragraphs, or in what Markdown writes and the page doesn't draw.
- **`Show all 2,431 lines` stands where output was left out**, between its start and its end. It opens a dialog over the whole window with everything that the command printed, at
  the first line that was missing. The dialog has a search of its own, in which `Return` goes down, and a button that copies everything. It reads 20 MB and then offers `Read more`.
  To read the file the app opens the session, as a message would.
- **The empty field asks something**, in the words that the terminal uses: by time of day and on weekends in a new
  session, `Where to from here?` and its like between turns, and `Anything to add?` while one runs. A chat has its own.
  The words change with a turn and never while the owner looks at them.
- **The button that sends is quiet while the field is empty**, and has its color once there is something to send. While a turn runs
  and the field is empty, it stops the turn.
- **Each message and the end of each turn say when that was**, while the pointer is there: `9:38 AM` beside the buttons of a message, and `Completed in 3m 34s at 9:42 AM`. Above the first message of another day stands `Today`, `Yesterday`, or its date. A
  conversation that is all of today has no such line.
- **What a warning or an error has between backticks is drawn as code.**
- **A turn that failed says so where it ended**, [with what helps](#when-a-turn-fails).
- **The field** is one line and grows to half the window. A `+` at its left attaches files and
  inserts mentions, skills, and commands. `Return` sends, `⇧Return` starts a new line, and
  `⌘Return` does the other of steering and queueing while a turn runs. Undo, spelling, and
  dictation are the system's own, and code is not checked for spelling. What is typed after a click in the conversation goes there too. A draft is kept for each session, also through an update or a
  crash.
- **`Esc` does one thing at a time**, the first that applies: ends what an input method is
  composing, closes a list, the search, or a sheet, [refuses on a card](#being-asked), then
  stops the turn. `⌘.` always stops the turn. `Return` while an input method is composing never
  sends.
- **`@`, `#`, `&`, and `/` complete** files and agents, pull requests and issues, sessions, and commands and skills, also before the session has begun. The list slides up from behind the field, whose outline stays as it is, and has an icon and a
  description for each command. `Tab` completes, `Return` runs what is chosen, and `Esc` closes the list. A command that Servo has under another name, or that a plugin adds, is there too.
  Skills, workflows, and MCP prompts come after the commands, each under a heading of their own and with the icon that the docs give them.
  Before its first session is open, a folder offers what its files and the owner's have: skills, workflows, and agents, with Claude Code and Codex. MCP prompts and what Agent Plugins add come
  with the session. Agents stand above files. The field marks an agent and a skill with their icon and a name for reading, as the sent message does, an agent in the
  color that it has in the terminal.
- **Every slash command works**, one at a time in a session. One that asks the model something or starts work is [in the message](#commands-in-the-conversation). What one shows is a dialog over the window: a list with search and buttons, a form, or text. An answer of one
  short line stands above the field instead, until it is closed or the next message. A command that can't run gives its line back to the field. `/help`, `/copy`, `/new`, `/sessions`,
  `/detach`, `/quit`, and `/changelog` act on the app. `/model`, `/effort`, `/branch`, and
  `/worktree` open the button that does the same, `/provider`, `/permissions`, `/mcp`, `/plugin`,
  `/sandbox`, `/config`, and `/storage` the page of the [settings](#settings), and
  `/inspect` the [inspector](#the-inspector). `/cost` opens [the cost](#cost-and-budget), `/undo`
  [its dialog](#undo), `/fork` and `/fork take` [theirs](#forks), and `/btw` a [side question](#a-side-question). `/theme` and `/keybinds` say that they are the terminal's.
- **A line that begins with `!` runs in the shell**, in the session's folder, and the model gets the output. The field says `Shell` in the place of `+`, and the command
  stands in the conversation in one card with its output, over a line. Output over 240 points high scrolls in the box. It starts at its end, and follows what comes until the owner scrolls up. What the sandbox refused is one line above the output, which opens to the text that the model reads.
- **`+` opens a menu** with what can begin or join a message: a file or an image, a mention, a skill, a shell command, and a side question.
- **A reply has a button that copies it.**
- **When a backup model answers**, a line above the field names both models, with a button that tries the first one again.
- **Markdown looks like what it will be while it is typed**, as in an editor for rich text and without any buttons. What is sent is the plain text with its marks, and copying gives it too.
  - **Marks around words are seen only while the caret is at those words**, dimmed: bold, italic, struck, code, and links, which show their name alone. Selecting, and a click until the button is let go, moves no text. Bold text and code look so from their first mark on.
  - **Marks that begin a line go as soon as they are typed.** Titles are larger, items have a dot or their number, tasks have a box that a click checks, and a quote has a line beside it. The caret is never in such a mark. `⌫` at the start of the text takes the style away, or brings an item one step out.
  - **A code fence is a box** with its language and the colors of code, and its marks are seen while the caret is on their line. `---` is a line.
  - **A new line goes on with its list or quote**, with the next number or an empty box, and an empty item ends it. `Tab` and `⇧Tab` move items in and out.
  - **`⌘B`, `⌘I`, `⌘E`, and `⇧⌘X`** make what is selected bold, italic, code, or struck, and take it back. Without a selection they begin a style at the caret, and end it there. `*`, `_`, and a backtick go around what is selected, and an address that is pasted on words makes them a link.
  - **Names of code stay as they are**: `*.ts`, `src/**/*.ts`, and `__init__` are no styles. A text of more than 20,000 characters has no styles, and neither have the words of a line of more than 4,000.
  - **A sent message looks the same**, without the marks, with links that open, and with its tables. Copying gives the text as it was typed, and the search finds it. A message that waits has the styles of words alone, on its one line.
  - The field grows up to 320 points or 42% of the window, then it scrolls.
- **From three lines on, the field has a button at its top right that makes it larger**, however the lines came to be. `⇧⌘E` does it at any length and is one of the [shortcuts](#shortcuts) that can be changed.
  - **It grows over the conversation** and keeps its width and color. The same button and `Esc` make it small again. A card that asks something takes the place of both sizes, and the draft stays.
  - **Both sizes have one draft**: its text, the caret, the steps to undo, what is attached, and a dictation that is under way. Only `Return` differs: it starts a new line here, and `⌘Return` sends.
  - **A bar under a line has the formats.** Bold, italic, underline, code, and the two lists are buttons, and `Aa` has titles, struck text, links, numbered lists, quotes, code blocks, tables, and dividers. The one that the caret stands in is lit. A button under the pointer shows how it is typed and what comes of it, so the bar teaches the marks.
  - **Underline is `<u>words</u>`**, since Markdown has none, and `⌘U` writes it in both sizes.
  - **A table is filled in where it stands.** `Tab` and `Return` go to the next cell and the one below, and at the end add a row. Its text stays Markdown, and the small field shows that text.
  - **A button shows the text as it is sent**, with every mark.
  - **The lists of names open at the caret**, under it while there is room.
- **Files are attached** by dropping or pasting them, or with a button. An attachment is [a mention in the text](surfaces.md), where the owner put it. The limits and the paths that are never read are those of [terminal
  attachments](terminal-attachments.md). A name stands for a file only where it was typed or attached, so a pasted text that has one stays a text.
  Any file can be dropped, pasted, or chosen, also from outside the project. One that no message can carry, such as an archive, is named by its path in the text. Two files with the same
  bytes both go, because the text names both. While files are over the window, `Drop to attach` is over the field. Why a file was refused is said until others are attached or the message is sent. An answer to a question
  and a line for the shell carry no files.
- **A mention is drawn as the icon and the name of the file**, in blue, with its lines, such as `limit.rs:22-26`. A folder has a folder's icon. The text stays `@src/limit.rs:22-26`, and the `@` and the folders in it are not seen.
  On hover the name is underlined on a blue ground. Over a folder its path stands at once, and under anything else [a card](#the-conversation) opens. It looks the same in the field, in a sent message, and in one that waits.
  While a name is typed at the end of a line it stays text, and it turns once something follows. The caret goes around a mention. `⌫` behind it takes all of it, and a letter typed right beside it gets a space between.
- **A pull request or an issue that is named is the icon of how it stands and its number**, by `#12` and by its address, in the field as in a sent message. A pull request has [the card](#markdown) of the conversation on hover, and a click opens it in the panel.
- **A card opens under a name** after 250 ms of hover, in the field, in a sent message, and in one that waits. Its contents are read a moment before, so that they are mostly there when it opens.
  - A picture: the picture, its size in pixels and KB, and its path.
  - A file: its first 9 lines, or those that are named, in the colors of its language, with its path and how many more there are. What a reviewer said about the lines stands over them.
  - A skill: what it does, what it takes, and where it is from. An agent: what it does, its model, and whether it can change files.
  - A session: how it stands, the command that waits for an answer or what was said last, its project, its branch, and its pull request.
  - An issue: its title and whether it is open.
- **A session is named after an `&`**, [as in the terminal](session-messages.md#naming-a-session), and drawn as an icon and its title in the terminal's pink. The list has the sessions of this project and then up to 5 of others, in place of the terminal's row that widens it, and says which work or need the owner.
  A click opens it. One that no session has stays text. An agent's field has no such list, since an agent is only told words.
- **A click on a mention opens it in `Files`**, in the slanted tab. The lines that it names have a blue ground until something is picked or typed, and are in view. A folder opens in the tree. A file from outside the project opens to
  be read, with its whole path over it, and what was pasted opens from the message.
- **Only pictures stand over the field**, each as nothing but its preview. A click opens it in `Files`, and `×` shows on hover. Removing the preview removes the mention, and the reverse.
- **A file has the icon of its kind**, from the [Material Icon Theme](https://github.com/material-extensions/vscode-material-icon-theme) under the MIT license, and a folder the open or closed one of the app's own icons.
- **A sent message shows its pictures** over its words, each in a box of one size so that nothing moves when it arrives. A click shows one large.
- **Lines of a file are attached** from `Files` or `Changes`, with `Attach as context`. They are
  a mention with the file's name and the line numbers. Selected text goes as exactly those words, and is named as a part of its lines. The message field has the focus after that, with the caret at the end. The model gets the lines [as the owner
  saw them](terminal-attachments.md#lines-of-a-file), with the path and the numbers.
- **Waiting messages** are listed above the field, and can be edited or taken back.
- **Prompts are recalled** with the up and down arrows, from the history that the terminal shares. In text that the owner
  wrote, the arrows move through its lines first, and only on from the first or the last one. A recalled prompt that is unchanged counts as
  one line where it only wraps. One that was changed is a new text, which the arrows bring back like any other. Down past the newest prompt brings back what was being written, with its attachments. While a question is answered there, the arrows only move the caret.
- **What is typed stays where it is.** A letter moves only when a mark before it comes or goes, and macOS suggests nothing inline.


### Commands in the conversation

A slash command that asks the model something or starts work stays in the owner's message as it was typed, and copying the message gives that line. The model reads what the command made of it.
A command that opens a menu or a page, or sets something, leaves no message, and neither does `/btw`.

**What starts something is a card** on the ground of every other message, with what it began as its title, over a line. Its icon has the color of its kind, and that of an agent the accent color. Nothing else has one but the green and red of what passed, was met, or changed. The title is for reading: `/goal` is `Goal`, and `/review-the-pr` is `Workflow: Review the PR`, with the capitals that short forms such as PR and E2E have. The command itself shows when the pointer rests on the title, and copying the message copies it as it was typed. What was typed after the command stands in it apart, so it begins with a capital unless it begins with a name such as `src/limit.rs`.

| Command | Icon | What the card has |
|---|---|---|
| `/widgets new` | The widget | The words, in a dashed frame. Once the owner turned the widget on, the frame closes, the widget's line stands in it, and `On` opens the widgets in the settings |
| `/critic` | An eye | The model that reads, and what was asked. Without words, what it reads: the last answer, and how many files changed |
| `/handoff` | An arrow | What was typed, and `Goes on in` with the new session, which it opens. It stands in the earlier session, where the work was handed off |
| `/goal` | The goal | The goal, the check, and how it stands: the turns, the cost, and a bar for the limit that is nearer. It changes as the work goes on, up to `Met` |
| `/auto-merge` | A merge | The pull request, which it opens, what is looked after, and who merges |
| A workflow | The workflow | How many steps it has, and its inputs |
| `/agents start` | A robot | `Agent: Tester`, and what it is to do |

**A skill is marked where it stands**, by a name for reading such as `Deploy Docs`, with its icon and in the accent color, and so are an agent after an `@` and a prompt of an MCP server at the start. The name as it was typed shows when the pointer rests on it, and is what is copied. [Servo loads every skill that a message names](sessions.md#names-in-a-message), and a later `/` that begins a word offers them. What was pasted names no skill, and what follows another command belongs to that command.

**Any other command is a normal message that begins with it**, in the accent color and with an icon, such as what a plugin adds. A message that waits as `Next` begins with its command too.

What the cards say comes from [`command` on the message](rpc.md#the-conversation-as-blocks). The terminal doesn't draw it.

### When a turn fails

The failure stands at the end of the conversation, in a sentence that says what happened and one that says what that means, such as
`OpenRouter refused the key` and `It may have been deleted or replaced. Nothing was lost.` The code and text of the provider are a click away.
At most two buttons follow, by [the cause](rpc.md#the-conversation-as-blocks):

| Cause | Buttons |
|---|---|
| The provider refused the key, or there is none | `Fix key…`, which opens the provider's form over the session, and `Try again`, which stands out once the key is changed |
| The account has no credit left | `Open <provider>`, and `Try again` |
| Too many requests, the provider is overloaded, or no network | `Try again` |
| The model is not there, or not for this account | `Choose a model…`, and `Try again` |
| The conversation no longer fits the model | `Compact and try again` |
| The session's budget is reached | `Raise the budget…` |
| Any other | `Try again` when the same message can go through, and `Copy details` |

- **`Try again` sends nothing twice.** It goes on from what the log has, with the model and settings chosen by then.
- **A key that was fixed goes on by itself**: when the settings have checked the new key, the button `Try again` is the prominent one.
- **The buttons are at the newest failure only**, and gone once a turn has started.

### Cost and budget

The cost under the field opens [`/cost`](visibility.md#cost) in the place of the conversation and the panel: a list by
agent, by message, or by model, and beside it what the chosen one cost, what that went on, its tokens, and what the cache saved.
`See each step` goes on to the [inspector](#the-inspector).

**A session can have a budget.** The context's menu and the cost show what is spent of it, in the colors of the context, or
offer to set one. It is [set for this session alone](rpc.md#what-the-session-connection-gains), counts its
agents, and stops a turn as the [limits](config.md) in the config do. A session starts with the limit of the config.

### Undo

`Undo from here`, the command, and the panel's menu open one dialog. It lists the restore points, each with its message
and time, and shows for the chosen one which files change and how, each open to its lines, before anything does. From a message, the one
before everything that the message did is chosen. It is [`/undo`](plugin-system.md#checkpoints-plugin) that runs behind it, so both do the same.
A file that no command of the session changed is marked, since going back is of the whole folder and takes it back too.
`Restore` changes the files. The conversation stays, and Servo is told what was undone.

### Forks

For [forks in a worktree of their own](fork-worktrees.md):

- **`Fork from here` forks at once** when the files are as they were at the end of that turn. Otherwise a dialog asks whether the
  fork gets the files as they were then or as they are now, with the files that changed since, each open to its lines.
- **A fork says where it came from** at the bottom of the panel, with a link to that session and `Bring over…` when it has
  changes that the source does not.
- **`Bring over…` shows the files and their lines**, and copies them into the source's checkout, uncommitted. The same place then has
  `Take back`, which reverses all of it or, when a file no longer fits, nothing.
- **When a file does not fit, nothing is copied.** The dialog marks the file, and `Ask it to merge` opens the source session
  with a message in its field that names the fork's branch. The owner sends it.
- **It waits for both sessions.** While one runs a turn the button cannot be pressed, and says which.

### A side question

`/btw` opens a column of its own at the far right of the window, so the [side panel](#the-panel) stays open and in use beside it. Its left edge can be dragged, and a double click there
takes that back. The answer is not part of the conversation. Hiding the panel, also with `Esc`,
keeps the answer, and `Put in message` copies it to the field. It can be asked while a turn runs. The panel has a field for the next question,
whose answer takes the place of the last one. `/btw` alone and `+` open it with the keyboard in that field.

When the window is too narrow for all columns, this gives way, in this order:

1. The panel and the conversation get narrower, down to 380 and 440 points. A column that was dragged wider goes back to its usual width.
2. The sidebar steps aside, and comes back when the question closes.
3. The question covers the panel, or without one the conversation. It does so too when the owner shows the sidebar meanwhile and there is no room for both.

A page of the browser is drawn over the app, so it never lies where the question is, also while that slides in or out.

### The attention line

What waits for the owner and is not in the conversation stands in one small bar over the left end of the message field, as on
[the line of the terminal](../DESIGN.md#the-attention-line): an icon, a few words, a button that leads to it, and `×` to put it away.

- **One thing at a time, what needs the owner first**: another session that needs them, failed, or paused, a permission reviewer that failed three times in a row, a
  [backup model](providers.md) in the place of the main one, failed checks of the session's pull request, the answer of a side question that was closed, what
  [automations](automations.md) did since the last time, [memories](memory.md) to approve, and [suggestions](reflection.md). `3 more` opens a list of the others.
- **Another session has [the sign of what it calls for](#the-sidebar).** It is there only while the sidebar is closed, since the sidebar has a card for it. A pull request is there only when a check failed.
- **Nothing moves for it.** It is in the room that is free there anyway. The button that goes to the end of the conversation stands higher meanwhile. In a new session the line is at the bottom, in the middle, over the [tip](#a-new-session).
- **It steps back while Servo asks something.** An agent that asks has its card, and is never on the line.
- **News goes by itself after 8 seconds.** Only the time counts in which the window is in front and the pointer is not on the line. Everything else stays until it is dealt with or put away.
- **What was put away comes back only when there is more of it**, or when it was over and happens again. For suggestions that holds after a restart too.
- **What waits is read again** when a conversation is shown, after a turn or a command, and when the window comes to the front, with [`attention.read`](rpc.md#about-the-setup).

### Markdown

Replies and Markdown files are drawn the same way: GitHub's Markdown, with tables, task lists, alerts, footnotes,
strikethrough, and `#123` as a link in a project on GitHub.

- **HTML that GitHub allows is drawn**, such as `<details>`, `<kbd>`, `<sub>`, `<br>`, and tables. It becomes the page's own elements, with none of its styles, classes, or
  handlers. Any other tag stays text. A picture is a link, since loading it would tell its server that somebody reads the reply.
- **A file shows the pictures of its own project**, found from where the file is or, after a `/`, from the top of the project. `<picture>` has the one for the light or the dark look, as on GitHub. A picture
  from anywhere else stays a link here too, and nothing outside the project is read.
- **A link in a file opens what it names in the project**: a file in a tab, a folder in the tree, `#a-title` at that title, and `#L3-L9` at those lines. Titles get their names as on GitHub. The file with the link
  keeps its tab, so there is a way back. A link that leads out of the project is only its words.
- **Front matter is one folded line**, `Properties`, over the text, by owner decision. A click opens it, with a name and what it says in each row, and so does a search that finds something in it. An address in it is a link, a value with parts of its own
  stays as written, and one that the app can't read is shown as its YAML. In a reply `---` is a rule as before.

- **A link to a pull request is the icon of its state and its number** in a conversation, in replies and in the owner's messages. One of another repository has its name in front, such as `web#81`. The number that stands right before its own link is not said twice, so
  `#12: https://github.com/acme/api/pull/12` is `#12`. A link with words of its own keeps them, and one to a part of a pull request stays an address.
- **On a line or in an item of its own it is a row** in a reply, 36 high: the icon, the title, the number, how it stands (`1 failed`, `3 of 5 checks`, `Passed`, `Merged`, or `Closed`), and its lines. Rows after each other share a box. What is not read yet is a
  skeleton in a row that has its size already. Where Servo can't see the repository, or without a sign-in, the icon is grey and the link stays small.
- **A card opens under it** after 250 ms of hover, with its state and age, its checks, what its reviewers said, its branch, and its address. A click shows it in `Pull requests`, or at GitHub when it is of another repository.
- **Servo reads one when it is in view**, and a row that can still change again each minute. While a reply is written, an address at GitHub shows once it is whole.
- **A file that a reply names is its icon and its name**, in inline code, in words when it has a folder (`src/main.rs`), or as the target of a link, which keeps its words. `:42`, `:42-50`, and `#L42-L50` after it are its lines. A click opens it
  in `Files` at them, and the tip has the whole path. Files with one name in a reply have as much of their folders in front as tells them apart. A folder opens in the tree.
- **A commit is its short hash and a branch is its name**, each with its icon. The card of a commit has its title, author, age, and what it changed, and a click shows that in `Changes`. The card of a branch has its last commit, its pull request, and where it is.
  A click goes to its pull request, or else to the branch at GitHub.
- **Servo says what a name is** ([`workspaces.named`](rpc.md#about-workspaces)), all names that are drawn at once in one call. Until it did, and when it knows nothing of the name, it stays the code or the words that it was. Chats, files, and notes have none of this.
- **Code that is a color has a chip of it in front**: `#46a3e3`, `rgb()`, `hsl()`, and the like. `#123` has none, since it is more often a number.
- **Code of more than 24 lines shows its first 20** in a conversation, and a button for the others. Opening it keeps its first lines in place, and closing it keeps the button there. Code that is still written folds from 21 lines on. A fence that names its file (`rust src/main.rs`,
  `rust:src/main.rs`, or `title="src/main.rs"`) has that over it in place of the language, and a click opens it.
- **A table sorts by a click on a title**: up, down, and as it was written. Numbers are sorted as such, with their units. A button in its header copies it as Markdown or as CSV, in the order that it has. Nothing is asked of Servo for either.
- **A copy button is as far from the top as from the side**, level with the first line of the code or the header. The buttons of a block show only while the pointer is over it or the keyboard is in it, and have a ground of their own only under the pointer.
- **The name over a block has the icon of its language or file** in front, or one for code where the theme has none. A color in CSS has a chip of it in front.
- **A search looks in folded code too**, which is open while the search is at a place in it. A name that it finds is shown as it was written.
- **Some blocks of code in a conversation show as what they are**, by the language of their fence. Traces, logs, and folders are also known by their lines when the fence names none. Each keeps its text for the copy button and the search, and is cut
  after 20 lines like other code.
  - **JSON and YAML** open and close, with an arrow right before each key. What is deeper than three levels begins closed and says what is in it, such as `3 items`. A click with `⌥` does the same to all that is inside. JSON in one long line gets a line for each name, unless a value
    would change by that. Two buttons expand and collapse all. In HCL, nginx, and BibTeX, what is in braces opens and closes in the same way.
  - **JSON Lines** have a row for each record, which opens to its names. One arrow opens and closes it.
  - **Changes** (`diff`) have a part for each file, with its icon, its counts, and its lines as in `Changes`. Without the names of files they are lines of code.
  - **Commands** are copied without the `$` before them and without what they printed. One can go on over lines, such as a loop or a quote. A button puts them [at a prompt in `Terminal`](#terminals).
  - **Stack traces** of Python, JavaScript, Java, Rust, and Go have what went wrong in red, and open the files of the project at their line. Two or more calls in libraries after each other are one row until it is pressed.
  - **Files with keys in them** (`pem`, `jwt`, `.env`, `.npmrc`, `.netrc`, and the like, and keys and tokens without a language) show a button in place of each value, from the first character on. It shows that value, and one beside the copy button shows all. The copy has the values. A search doesn't find them.
    Under a token is how it is signed and until when it is good, and what it says once it is shown. Values such as `true` or `${NAME}` are not hidden. This holds for Markdown in chats, files, and notes too, unless the owner comments on the lines.
  - **Logs** have the level of each line in its color, and lines with an error or a warning on a ground of it. In a syslog the words say it, such as `Failed`.
  - **Times in a crontab** have what they mean beside them, such as `On weekdays at 02:30`.
  - **A text in LaTeX** reads as it prints, with its titles, lists, tables, and formulas, and `Show code` switches to the text. What the app doesn't know in it shows as it was written.
  - **CSV and TSV** are a table, which sorts and copies like any other.
  - **HTTP** has the method and the status in color, and a body of JSON folds. A mail (`mime`) is taken apart at its boundaries.
  - **Folders** drawn with `├──` are a tree with the icons of the files. Those that are in the project are links. More than three levels begin closed, and two buttons expand and collapse all.
  - **SVG and HTML** have a preview, and `Show code` switches to the text. A drawing is a picture, so it runs nothing and loads nothing. In a dark window one with dark colors stands on white. A page is in [the frame of canvases](canvases.md), up to 480 high, and reaches nothing. Only a whole page without
    scripts shows at once, with a policy that lets none run. Any other begins as code and waits for a click, since a script that never ends would hold up the app each time the conversation opens. A link in a page asks first. A drawing with more than 20,000 parts stays code.
  - While a reply is written, a block keeps the first kind that its whole lines have. Changes show as such only when none of their lines would be left out. Code over 60,000 characters or with a word of 3,000 has no colors. Code over 60,000 characters and tables over 10,000 cells stay lines.
- **LaTeX is drawn as a formula** wherever Markdown is: `$x$`, `\(x\)`, `$$x$$`, `\[x\]`, and a fence with `math` or `latex`. One that stands alone is in the middle and has a button that copies it. Amounts of money, names of variables in a shell, and words in escaped brackets stay text
  (`model/formula.ts` has the rules), and so does a formula that can't be read. While a reply is written, one shows once it is whole. The search does not look in them.
  - The library is [KaTeX](https://katex.org) (MIT), which the owner approved. It is part of the app with its fonts, comes with the first formula, and may not link, load, or name anything.
- **Bold, italic, and inline code have the color of the text around them**, unlike in the terminal. Inline code has a fixed-width font on a quiet ground.
  Links and code blocks have colors.
- **Replies are 16 points on lines of 26**, in the text's color, as bright as the user's messages. An opened thought is quieter. The user's messages are 16
  on 24, code blocks 13 on 21, and tables 15 on 22.
- **A title is close to what it is about**: weight 650, 24, 20, or 18 points, with 1.55 times its size above it and 0.4 times the text's size below. Other
  blocks are 0.95 of the text's size apart, and items of a list 0.45. A paragraph that is only bold is a title of the third level.
- **Inline code shorter than 28 characters stays on one line**, except in a narrow column.
- **No word stands alone on the last line of a paragraph**, once the paragraph is complete. While it is written, its words stay where they are.
- **A `mermaid` fence is drawn as a picture** by [mermaid](https://mermaid.js.org) itself, in the
  app's colors, whatever the fence says about its look. The library is part of the app and runs in a worker that can't reach the network, since its script comes with a policy of its own, and gets the
  text of the fence and nothing else. One that takes longer than 8 seconds is given up. `Show source` switches to the text, which is also what is shown
  while the fence is open, when it does not parse, and when it has characters that can't be seen. A diagram wider than its place is drawn up to a fifth smaller, and scrolls when that is not enough. It can be opened in a dialog
  over the whole window, which draws it up to twice as large, and smaller until its text gets hard to read.
  - The page takes only shapes, texts, and their colors from the picture that mermaid makes, and builds its own elements from them. A link in it is only its text, and
    pictures and styles are left out.
  - It stands in the text without a box and without a name, and its buttons lie over its corner while the pointer is on it. Its source has both, as all code has.
  - Its colors are those of the terminal ([ADR-0137](../adr/0137-servo-draws-the-kinds-the-renderer-does-not.md)): boxes and lines are gray, and the kind of a
    node is in the color of its name. A box is a step lighter than the ground that the diagram stands on, and a step darker in light mode, also in a card and in the side panel. Steps are blue, decisions yellow, starts and ends green, databases teal, and other shapes violet. Members of
    classes and entities have the colors of code, and words beside the lines that say how something went, such as `valid` or `404`, have theirs.
    `drawing-tones.ts` has the same rules and words as `plugins/tui/src/diagram/`, so a change to one goes into the other. Colors that a diagram
    brings along are left out, as in the terminal.
  - What belongs together has one color: a branch of a git graph or a mind map with its lines, and a section of a Gantt chart with its bars. A bar that is being worked on is in
    the full color, one that is done is gray, and a critical one is red.
  - `drawing-fixed.ts` puts right what no setting of mermaid changes, such as dates that run into each other. A commit without a name has none in the picture, since
    mermaid makes one up.
  - A search looks in the text of a diagram, which is shown while the search is at a place in it.
- **Graphviz and PlantUML are drawn in the same way** (`dot`, `graphviz`, `plantuml`, `puml`), by [Viz.js](https://github.com/mdaines/viz-js) and [PlantUML's own library](https://www.npmjs.com/package/@plantuml/core) (both MIT, approved by the owner). Each has a worker of its own, which begins with the first such
  diagram. Its policy lets it run WebAssembly, which Graphviz is, and load nothing. PlantUML wants a page to draw in, so `worker-page.ts` is what it needs of one. Colors that such a diagram brings along stay, on a white ground in a dark window.
- **A picture from the network is a link.** A page that the model read could
  otherwise have it load an address with something in it.

### Voice

A microphone in the field turns speech into text there, with the plugin, the models, and the rules of
[voice input](voice.md). A click starts, a second one stops, and holding the button, or its shortcut,
records for as long as it is held when `voice.record` is `hold`. The shortcut is `⌃T`, as in the terminal, until
the owner changes it under Shortcuts. The page hears it itself, because a menu can't tell when a key is let go, and
`/voice` does the same as a click. The field shows words as they are
recognized, a level, and the time. Nothing is sent by it: `Return` and the send button only stop a recording.

- **It works through [`servo rpc`](rpc.md#voice)**, since the app links none of Servo.
- **Words go to where the caret was.** What can still change is dim and not yet part of the text. `Esc` takes back what the
  recording added. Typing stops it, and so do a card, another session, a page over the conversation, and a hidden window. The last
  words still come, into the draft of the session they were said in.
- **macOS asks for the microphone in the app's name**, at the first use. A command that a session runs
  outside the sandbox could then record as well, as in a terminal, and the app says so once, before the
  first recording.
- **A refused microphone gives only silence**, and the app then offers the page of System Settings that changes it.
- **The first use names the download** and asks, in a dialog that shows how far it is. The dialog can be closed, and a ring around
  the microphone goes on showing it.
- **Without the plugin there is no microphone**, and none in [`servo web`](web.md), whose owner can be at another computer.
- **The app and the `servo` inside it are signed with the entitlement** `com.apple.security.device.audio-input`. Under the
  hardened runtime macOS refuses the microphone without it, and does not ask.

## Being asked

A question, a permission, or a sandbox rerun is a card. **It stands in the place of the message
field**, so nothing that is written above can move its buttons. One card is shown, the oldest first,
with `1 of 3` when more wait. The row under the field, with the model and the mode, stays.

- **The draft is kept** behind the card, and is in the field again once the card is answered.
- **`Write a message` brings the field back.** The card is one line above it then, with what it asks, its command, and `Answer`, which opens it again, as `⌘J` does.
- **A card that comes while the owner writes is that one line from the start**, so no letter lands on it. It is one when they typed in the last four seconds and the field has something in it.

- **What was allowed leaves no line of its own.** Its command is there, and the answer goes into the fold with it.
- **A card can be answered at once**, by owner decision, however long its command is. Only the second press of a double click is left
  out, since the first can have brought another card under the pointer.
- **The whole command is on the card**, in a fixed-width font and never cut, with its folder, the
  agent that asks if it is one, and the rule or mode that raised the question, which is marked in
  it. A long one scrolls inside the card, and fades out with an arrow where there is more.
- **The card says what and why, and then shows the command.** The first line is what the command does, in the
  description that the model gave it. The second has the folder, and the rule, mode, or reviewer that asks.
- **The card shows the rule that `Always` would save**, as it is written, in a field: `From now on, allow` and then `git push`. A
  sentence of its own under it says what that covers, such as `This covers every push, to any branch.` or `This covers only this exact command.` The owner can edit it there, and it is what `This session` remembers too. When it does not cover the
  command, the card says so, and only `No` and `Once` work. A line with several commands has one rule for each. A question
  that [has no `Always`](permissions.md#asking-the-owner) has no rule to edit for it.
- **The choices are those of [permissions](permissions.md#asking-the-owner)**, in its words. `No` is alone at the
  left. `Always`, `This session`, and `Once` are at the right, with `Once` the prominent one. `No` also refuses
  a sandbox rerun, which the terminal calls `Deny` today.
- **A request that is newer than the app** offers only `No`.
- **A workflow that wants to start** shows its steps as a small diagram, with its inputs and its limits. `Cancel` is at the left, `Always allow <name>` and `Start` at the right.
- **A question with a [page](automations.md#making-one)** shows its sections where a command would stand, with the last choice at the left and the others at the right. With a page that is newer than the app, the last choice is the only one, which changes nothing.
- **The card has the keyboard**, as the field had it, but no button of it does, so neither `Return` nor `Space` answers by itself. `⌘J` goes to its first choice, and `Tab` and `Space` go on from there. VoiceOver announces a new card.
- **The owner's own words are a line in the card.** What is typed goes there. On a permission it says `No, and tell it what to do instead`, and `Return` refuses with that as the reason.
- **`Esc` refuses or skips**, and the next one stops the turn. With words in the line, the first leaves them and goes back to the card.
- **A job that wants to [listen on a port](executors.md#listening-on-this-computer)** asks `Let this job listen on port 4321?`, with its command, the address
  `localhost:4321`, and who can open it: programs on this Mac, and nothing outside it. The choices are `No`, `Always in this project`, `This session`, and `Once`.
- **A [question of the model](#a-question-of-the-model)** has its choices on the card.
- **The card is safe to look at**: control characters are spelled out, and text that reverses
  direction is made visible.
- **Whoever answers first wins**, here, in the terminal, or from a notification. The others show the
  answer and who gave it.

### A question of the model

- **The card has the question as its first line**, the title that the model gave it if there is one, and a button for each choice, one under
  the other and in the model's order. A click answers. The one that the model recommends says `Recommended` beside its name.
- **[It is Markdown](questions.md#how-a-question-is-written)**, diagrams included. When it is longer than a line, the sentence at its end that asks is the title, and the rest stands below it and scrolls when the window is too low for it.
- **[Several questions](questions.md#several-questions)** are one card with a row of their titles. A click takes the answer and goes to the next, `Back` returns, `Skip` leaves one out. `Check your answers` comes before they are sent: one box with each answer, what was said of it, and its preview beside it. `Change` goes back to its question. One without an answer is gray.
- **[Previews](questions.md#previews)** stand beside the choices, and below them in a narrow window. A click then only selects, and `Choose` answers.
- **[A question that waits](questions.md#asking-and-working-on)** is a closed card above the message field. A click opens it, and `Later` closes it with the question still open.
- **When several can be chosen**, each has a check mark, and `Answer` sends them. It cannot be pressed without one.
- **The line for the owner's own words** is the answer when nothing is chosen, [also without a choice](rpc.md#what-the-session-connection-gains), and goes along with a choice when there is one.
- **`Skip`**, at the top of the card, declines, as `Esc` does, and the model hears that.
- **The answer stands in the conversation** as long as the window is open, under the question. The log has only that it was answered, except for a question that waited, whose answer is a message.

## The panel

- **It is closed until there is something to see.** It opens at the session's first changed file. `Files` comes first, until the owner or a click about something else chooses another part, such as `/diff` with `Changes`. When the owner closes
  it, it stays closed for that session, and when they open it, it stays open. A new session starts without it, and it can be opened there.
- **The parts come and go as tabs.** `Files` has one from the start, and can be closed like the others. Another comes by itself once there is something in it: a file that the session changed, a terminal, a page in the browser, an agent, a workflow, or the session's pull
  request. It does not come to the front. The `+` beside the tabs lists the parts that have none, and [canvases](canvases.md#where-canvases-are). `×` on the tab in front, or a middle click on any, takes the tab away and nothing that is in it,
  and that part comes back only when it is asked for, or when Servo begins to use the browser.
- **With no tab open, it stays open and shows what there is**, in a chat too. Its top has only its two buttons then. Above are the [canvases](canvases.md#where-canvases-are) of the session, each with its page half as large, and three ideas for one: a
  chart, a diagram, and options side by side. An idea writes the start of a message into the field and sends nothing. An icon beside the heading says what a canvas is. At the bottom are the other parts, with a word or two about each: the lines that changed,
  failed checks, agents that work, and terminals in which something runs.
- **What the panel can show is read ahead**, once the pointer is on the button that opens it, or when it opens: the top of the file tree, the open pull requests, and the session's own. GitHub is asked at most once a minute for each of these, and no
  session is started. The pull request that the pointer rests on in the list is read too, and the list for the menu of a workspace's `+` once that is open for 0.3 s.
- **`⌘1`, `⌘2`, and `⌘5` open `Changes`, `Files`, and `Pull requests`**, and `⌃` with the backtick key [the terminal](#terminals). All are in the menu `View`, with one that opens and closes the panel.
- **Its own two buttons are at its top right**: one shows it in the whole window, and one closes it. While it is closed, the one that opens it is at the
  same place in the toolbar.
- **Its tabs give up their names by the room there is**, however many there are: first those that are off, then the one that is on. Nothing beside them is cut off. Their icons have no color of their own. While the panel is dragged, names only go, and they come back once it is let go, so that the icons keep still.
- **Its left edge drags**, until the conversation is 400 points wide. The width stays for the next start, and a double click goes back to the usual one. In a
  smaller window the panel gives way, and gets its width back with the window's.
- **The whole window** has it in the place of the conversation, for a review. The changes are in two columns when they fit, and comments and attached lines are counted in a button that leads back to the message. `Esc`
  goes back, and so does the same button.
- **`Changes`** has the views of [`/diff`](visibility.md): the last turn, uncommitted, the session,
  and the branch. The changed files stand in a tree, each with a mark for
  new, changed, or deleted, and beside it is the chosen one with its changes, in one column or two, colored, with the name of each part of the file, and [other files](#files-that-are-more-than-text) as they were before and after. A file says which command changed it last, and a click opens that step in the inspector. The owner selects
  lines, and comments on them or attaches them. The comments go to the field as they do in the terminal, each as a mention such as `@limit.rs:24`.
  What reviewers of the session's pull request wrote stands under its line too, while its folder is on that branch, with `Ask to fix`. A menu goes back
  to an earlier state with [`Undo`](#undo). An agent that works in its own worktree has its changes in the same menu
  of views.
- **Before the first message, `Changes` shows what is not committed** in the folder, which is also what keeps its branch from being switched. Once the session begins, it shows the session's own.
  With `Work in a new worktree`, in a project that is not trusted, and when everything is committed, it says that the session's changes will stand there.
- **The changes are read again** after each command, when the window gets the focus, and when the owner comes back to `Changes`. Reading them takes about a second in a repository of 60,000 files, so nothing reads them at intervals.
- **Unchanged lines are folded**, wherever the app draws a change that it has the whole file of, such as in `Changes` and in [`Undo`](#undo). Three stay before and after each change, and
  a row stands for the others with their number and the function that follows. A click shows 20 more beside the change, and a button shows the whole file.
- **`Files`** has the workspace's files, with an icon for each kind. A click shows one with its
  colors, where the owner can [type in it](#editing-a-file). What Git ignores is not listed until `Show gitignored files` in the menu at the end of the tabs is on, and then it is dimmed. That holds for all
  projects and stays for the next start. A folder that a message names is listed all the same, and a file that is open keeps its tab. `.git` is never listed, and [those that Servo never
  reads](terminal-attachments.md#which-paths-may-be-read) are listed and cannot be opened. It begins with the project's `README`. What the session
  changed has its mark in the tree and beside its lines. What changes on the disk is read again.
- **`Find a file` stands at the bottom of the tree.** What it finds takes the place of the tree: at most 100 files, those whose name begins with the text first, then those that have it in their name, then in
  their path. The arrows go through them, `Return` opens one, and with `⌘` its tab stays. `Esc` brings the tree back. Hidden files are found too, and gitignored ones while they are shown.
- **`⌘F` finds text in the file**, also in a notebook and a formatted one, and filters a table, and in the shown lines of a change, with the bar of the [conversation](#the-conversation) over the top right of the text. `Return` and `⌘G` go down, and with `⇧` up. The text
  stays where it is, with room over it to scroll its first lines out from under the bar. The search stays for the next file and begins there at the first place. In the whole window `⌘F` is always for the file.
- **`⌘F` opens the search of what is under the pointer**: `Find a file` over the tree, the file, the conversation, the search of the sidebar, and the field of
  the page with all sessions there. Over anything else it follows where the owner clicked or typed last, or that they just opened a file from a message. A dialog and the inspector have it to themselves.
- **Several files can be open at once, each in a tab** over the tree and the text. A click in the tree opens a file in a slanted tab, which the next click takes over. A double
  click, there or on the tab, and typing keep it. A file that is open already comes into view in its own tab, as far down as it was left. `×` or a middle click closes a tab, and
  nothing opens in the place of the last one. The path of the file stands over its text.
- **Tabs with one name show the part of the folder that tells them apart.** A file that is [not saved](#editing-a-file) has a dot in the place of `×`, and closing its tab loses nothing. When not all
  tabs fit, the row scrolls to the chosen one and a button lists all of them. The browser's tabs do so too. A session keeps its tabs until it works in another folder.
- **The tabs of a session are there again after a restart**, with the one that was shown in front. Only that file is read then, and each other one when it is chosen. A file that is gone has no tab, unless it has text
  that is not saved. The app keeps the tabs of the 300 sessions where they changed last.
- **A file that is more than its lines shows as [what it is](#files-that-are-more-than-text)**, such as a PDF, a picture, or a table, in `Files` and in `Changes`.
- **A Markdown file opens formatted**, as [above](#markdown). Two buttons switch between that and the source, and a
  setting says which comes first. In both a part can be picked and attached: a paragraph, a list, or a table of the
  formatted file stands for its lines.
- **Text is selected by dragging over it**, in a file, a formatted file, and a change, as far as the file goes when the pointer leaves the view. A double click takes a word, `⇧` and a click go on to there, and a click lets go. The number of a line picks
  the whole line, dragging over numbers picks several, and a double click on one takes the block. A click on a part of a formatted file picks that part.
- **What can be done with a selection stands right by it**, in `Files` and in `Changes`: under it, or over it where there is no room below. It scrolls along, and stays in view while a long selection does.
- **Files are always a tree, as they are in the project**, in `Changes`, `Files`, and a [pull request](#the-pull-requests-view): folders with their files, and never
  only a flat list or a menu. The tree is right of the code, and above it when the panel is narrow. A button folds it away, and the setting `File tree` puts it at the left or above. Its edge can be dragged, a double click there gives back the usual width, and the app keeps the width for all three. Each folder has a row of its own, and what is in it stands further in.
- **`Agents`** has the tree of [`/agents`](subagents.md) with what each does and costs. The agents of a workflow stand under its name with their step, what works first, and the others under `Other agents`. One opens in
  the place of the conversation, where it can be messaged and stopped, and the toolbar shows the way
  back. An agent that ended says how, and goes on when it is written to.
- **While agents work, `Agents` and their number stand over the right end of the message field**, whether the panel is open or not. A click
  opens the tab. A dot in the color of what needs the owner takes the diamond's place while an agent waits for an answer. The room for
  it is always there, so neither the conversation nor the field moves when it comes or goes.
- **An agent is told words only.** Its field takes no files, commands, or `!`, and says so. Its model and effort stand under the field
  and can't be changed. How full its context is does not stand there, since `servo rpc` does not say it.
- **What waits for the owner shows over every field of the session**, also while an agent is in view.
- **A file is attached from its row in the tree**, in `Files` and in `Changes`, with a paperclip at the row's end, before its marks, that is there while the pointer or the keyboard is on the row. The marks stay where they are, and a long name gets shorter.
- **A file opens in the owner's editor** from the menu of its row, on a right click, which attaches it too.

### Files that are more than text

The owner approved a mock of all of these, and [pdf.js](https://mozilla.github.io/pdf.js/) (`pdfjs-dist`, Apache-2.0), on 2027-01-02. The name of a file says what it is, and its first bytes have the last word.
A line under each has its facts at the left, and what can be done with it at the right. Where a file is also a text, two buttons switch between the view and its source, which is where it is edited.

| File | How it shows |
|---|---|
| PDF | Its pages under each other, with zoom, the number of the page, small pages at the side, and links. Its text can be selected and attached with its page. A password is asked for |
| Picture, SVG | Zoom at the pointer, dragging, and a double click between the real size and all of it. Checkers, white, or black lie behind one that is see-through |
| Sound, video | Plays when asked, with its wave, its speed, and repeating. A frame of a video can be attached |
| CSV, TSV | A table that sorts by a click on a heading and filters while somebody types, with numbers as they are written. Rows are picked and attached as lines are |
| Notebook of Jupyter | Cells, their output, pictures, and errors. A file of marimo shows the same from its source, without output. Nothing runs |
| SQLite | Its tables, the first 1,000 rows of each, and a filter. It is never written. It says so when SQLite keeps newer changes in a file beside it |
| Font | A sentence that can be changed, in four sizes, and its letters |
| ZIP, TAR, gzip, and formats made of them | The names and sizes of what is inside |
| JSON, YAML, patches, logs, diagrams, HTML, files with keys | As [replies](#markdown) show them, with values of keys hidden until they are asked for, also in a file whose name says nothing of keys. `Changes` hides them too, and a link or a search that leads into such a file does not show them |
| Anything else | Its name, format, and size, with a button that shows it in Finder |

- **In `Changes`**, two pictures stand side by side, under a slider, or fade into each other, and zoom as one. Tables are compared by value, and rows that stayed the same are counted. Any other file that is no text has `Before` and `After`. What was
  there before is as the [views of the changes](visibility.md) have it.
- **A file comes [in parts](rpc.md#about-files)**, so a PDF, a database, and an archive are read only where somebody looks. What plays comes whole, at most 256 MB for sound and 512 MB for video.
- **An archive is only listed.** Nothing in it is opened or written anywhere, and no archive inside it is looked into. A ZIP is listed by its index, at most 16 MB of it, without unpacking. What is packed as a whole, such as `.tar.gz`, is unpacked as a
  stream that is thrown away, and stops at 20,000 files, 512 MB, or 5 seconds. Sizes that a file claims are shown and never used to take memory.
- **Every other reader has limits too**, since any of these files can be made to do harm. A picture may have 120 million dots, and one whose size can't be read first isn't drawn. A table has 200,000 rows and 500 columns, a PDF 10,000 pages, and one output of a notebook 100,000 letters. A walk through a database ends after 3 seconds, and lets
  the page draw meanwhile. A reader that reaches a limit shows what it has and says
  so, and one that can't go on shows the card for any other file with the reason.
- **A PDF is read in a worker of its own that can reach no network**, runs no script of the file, has no forms made with XFA, and is ended when it has not answered for 45 seconds. A link opens as one in a reply does.
- **Nothing of a file becomes part of the page.** An SVG is drawn only as a picture, HTML only in the frame for [pages in replies](#markdown), and the HTML of a notebook is read for the text in its tables.

### Editing a file

A click into a text file in `Files` puts the caret there. The editor is [CodeMirror](https://codemirror.net) under the MIT license, with the app's own colors, line numbers, and selection.

- **A file saves by itself**, without a button: a moment after the last key, and at once with `⌘S` and when the owner clicks elsewhere, opens
  another file, or leaves the window. `⌘Z` goes back, also past what was saved.
- **Nobody's text is written over unseen.** Servo gets the hash of the text that the owner began with, and [refuses to save](rpc.md#about-files) when the file has another one by now. While nothing is typed, a file that
  changes on the disk changes in the editor, and the caret and the view stay where they are.
- **Changes in different lines are joined.** When the file changed in the same lines, or in lines next to each other, or was deleted, nothing is saved until the owner chooses, in a note over the text: `Keep mine`, or
  `Use Servo's`, which `⌘Z` takes back. `Compare` shows both as a change. The note names Servo only while the session works. Until then the file has a dot in its tab and in the tree.
- **What could not be saved is said there too**, with `Try again`. Unsaved text is kept with the app's other files, so it is there again after a crash.
- **A file keeps its line endings and permissions**, and `Tab` puts in what the file is indented with. Characters that can't be seen are spelled out.
- **A Markdown file is edited in its source.** The formatted view shows the text as it is typed.
- **A file that Servo may not read, a link, and one over 4 MiB cannot be edited.** New files are not made here.

### Terminals

`Terminal` has the owner's own shells, in the session's folder. A worktree's session has them in the worktree.

- **Each is a tab** with the name of what runs in it, and a mark while something does. `+` opens another. A double click renames one, and dragging puts it in another place.
- **They belong to the session**, and go on when another session is in view, the panel shows something else, or the window is closed. A
  mark on the part `Terminal` says that something runs. They end with the app, and quitting names those with something running.
- **Closing one that has something running asks first**: `Keep`, or `Stop and close`. A shell that is left with `exit` takes its tab along. One that ends within two seconds, without a key pressed in it, stays and says so.
- **The shell is the owner's login shell**, with their settings and [environment](#carrying-servo), in no sandbox, just as in Terminal. The app
  starts it, not Servo.
- **Servo sees nothing of it.** No session can read a terminal, write to one, or learn that it is there. The only way is the
  owner's: they attach a command's output, or lines that they selected, to the message, where it stands as `@terminal`, like a file, and can be taken out
  again. What is attached goes [through the redactor](protocols.md) like any other message.
- **Commands from a reply come to a prompt only when the owner presses the button for it**, and wait there until they press Return, also when they have several lines. They go to the terminal in front, or to another one where nothing runs, or to a new one. They go in as pasted
  text, once the shell said at this prompt that it takes that (`?2004h` after its mark), because a line break that comes any earlier runs the line before it. What a command left behind doesn't count. A shell that doesn't take it, such as the bash of macOS, gets one line, and for more the terminal says to copy them.
  Keys among them, such as Escape, and lines with only a comment are left out.
- **The pointer over a command's output** lights it with its command, and a button there attaches both. Of more than 64 KB, both ends go along. Lines that are selected have the bar of [`Files`](#the-panel) beside them, and `⌘C` copies them.
- **A command's output is known as one piece** when the shell marks where a command starts and ends (`OSC 133`). The app turns that on for zsh, bash, and
  fish, for its own shells only and without changing a file of the owner's. Without the marks, lines can still be selected.
- **`⌃` with the backtick key** shows the terminal and puts the keyboard there, or closes the panel when it has it already. While a
  terminal has the keyboard, only shortcuts with `⌘`, and those with `⌃` that something in the menus has, belong to the app, and `Esc` goes to the shell.
- **Text that a program prints cannot act on the app**: it cannot read or write the clipboard, set the window's title, or open a
  link by itself. A link opens with a `⌘` click, and asks as in the conversation.
- **It scrolls back 10,000 lines**, in memory only. Nothing of a terminal is stored, and after a restart there are none.
- **The libraries** are [`ghostty-web`](https://github.com/coder/ghostty-web), which draws it with the terminal of Ghostty, compiled to WebAssembly, and `portable-pty`, which runs the shell. Both are under the MIT license. The page
  loads the first only when a terminal opens. For it the page's policy allows WebAssembly (`'wasm-unsafe-eval'`), and still no JavaScript that is made from text.
- **Its colors are the app's**, in light and in dark. In dark they have their full strength, where the app's icons have them softened, and black is darker than the page, so that a prompt with colored grounds looks as in
  another terminal.
- **On a Mac, `⌥` types the characters of the keyboard**, such as `@` or `|` on a German one, and is no `Meta` key.

A `!` line in the field is something else: it [runs one command](surfaces.md), and the model gets its output. `Open in Terminal`, in the
menu of a workspace and of a session, opens the folder in the terminal app that the owner uses.

### The pull requests view

`Pull requests` has those of the session's repository. It is there when the owner is [signed in](#github) and Servo can see the repository.

- **The list has three groups**: this session's own, those that wait for the owner's review, and the others that are open. A row has the state's
  icon, the title, the number, who opened it, when it last changed, how many comments it has, and a mark for its checks.
- **While checks run, the mark has a count**, those that are done out of all, such as `3/5`. Under the pointer a card names the ones that failed and those
  that still run, with their time. When all are done only the mark is left.
- **One of them has GitHub's layout**, without copying its look: the title, the state, and `sam wants to merge 2 commits into main from webhook-retry`, then the
  tabs `Overview`, `Files changed`, `Artifacts`, `Comments`, `Checks`, and `Commits`, each but the first with its count. The title has one size on all of them. The tabs stay where they are when another
  one is chosen, and a row that is too narrow for all moves only to show the next one. People have [their picture](github.md#pictures-of-people), its round shape while it is read, and their first letter when there is none.
- **The state is a button until it is merged**: its menu makes the pull request a draft, open, or closed ([ADR-0188](../adr/0188-the-app-closes-and-reopens-pull-requests.md)). Until GitHub has done it the button says `Closing`, and why it refused stands beside it.
- **`Overview` has the text and then what stands in the way of merging**, both always at the top: reviews, checks, a draft or a conflict, and Auto-Merge.
- **`Activity` follows, the newest first**, with a button that turns the order around: the commits, reviews, comments, and changes of state. What one person did several times in
  a row is one line, such as `You pushed 3 commits`, and opens on a click.
- **`Comments` has the reviews and comments**, the newest first, and those that are resolved in one row at the end.
- **A review is one card**: who, whether they approved or asked for changes, how many of its comments are open, and those, each with 3 lines of the code that it is
  about. Each has `Ask to fix`, and the card has it for all that are open.
- **Reviewers, labels, and the issue that it closes** are over the text, and in a column at the side when there is room. `+` beside the first two opens a list with a search,
  in which several can be ticked. Only people can be asked, not teams. A reviewer who gave a review has a button that asks them again.
- **The text can be edited in its place**, as Markdown with a preview. When somebody changed it on GitHub meanwhile, it isn't saved, and what was typed stays. A text that is not here in full can't be edited.
- **`Checks` has the failed ones first**, then those that run and those that passed. Each opens on GitHub. The row of a failed job of GitHub Actions opens to the step that failed and the end of
  its log, with `Ask to fix`, `Run again`, and `Whole log`.
- **`Artifacts` has the documents that were attached on GitHub**, drawn as Markdown. One from an earlier commit says so. A web page is only a link to GitHub, since anybody can attach one.
- **`Files changed` is the view of `Changes`**, with the same tree, code, search, and menu, and the open comments under their lines. A comment whose lines are gone stands over the code.
- **`Ask to fix` sends its request at once**, as a message of the owner, and what is typed in the field stays there. It is beside a failed check, a conflict, and a comment,
  and there only for the session's own pull request, since the session has no other one's files. The request names the check, or the file and lines of the comment.
  What the reviewer wrote goes along as outside text, never as the owner's words.
- **Its message is a card**: a pull request's icon, a title such as `Fix 2 review comments and a failed check`, and the pull request's number, then each thing by itself. A comment has its
  file and line, who wrote it, and up to 3 lines of it. A click on it opens its place in the panel. What went along holds all of that, and the ID of such a message starts with
  `tauri-fix-`, so the card is there after a restart too.
- **During a turn it waits as `Next`**, whatever is set for messages that are typed. More requests about the same pull request join the one that waits. `Take back` drops it, and
  so does Servo when it can't be sent: nothing goes into the field, since nobody typed it.
- **The button says `Asked`** until the turn that has the request ends, or the request is dropped, so a second click sends nothing. Then it can be asked again.
- **Lines that the owner picks in `Files changed`** go into the field instead, with their note, and nothing is sent.
- **`Comment in Changes`** goes to `Changes`, with the view of the branch, when it is this session's.
- **`Start a session`** is on one that is not this session's. It is what [the `+` of a workspace](#the-sidebar) does with that pull request. Servo
  never fetches by itself, so when this computer does not have the branch, the app says to run `git fetch`.
- **Auto-Merge has a switch in that box**, for one that is this session's. `Options` has what Servo looks after and how it ends, and `Use these from now on` makes that the
  [defaults](auto-merge.md#settings). What the owner has to agree to first stands under the switch. While it is on, the line says what it waits for, and has `Continue` when it stopped by itself. The pull request then has an icon of its own
  wherever its state is shown, the sidebar included: the one for its state, with a bolt.
- **`More` over the conversation creates the pull request.** A click has [the model prepare it](auto-merge.md#opening-one), and its page opens once it is there. `Pull request options` has `Draft first`,
  Auto-Merge with the same options, and `Create PR`. Once the session has an open one, `More` opens its page, and the options have Auto-Merge and `Mark as ready for review`.
- **One that the session opened, and that Auto-Merge is not on for, is a line in the conversation** with its title, which opens its page, and `Turn on Auto-Merge`. What the owner has to agree to first is
  asked below it. Once it is on, the line says so instead of the button.
- **The same button is at the top right of the view**: `Create PR` over the list, and `Auto-Merge` over the session's own.
- **Creating one is offered only when the branch has something that its base lacks**, committed or not. After its pull request was merged, only what is not committed counts, since the rest can be there under another commit.
- **It merges nothing itself**, and changes only what the owner presses ([ADR-0166](../adr/0166-the-app-changes-pull-requests-for-the-owner.md)). Everything else is behind `Open on GitHub`.
- **What others wrote is data.** Titles, texts, and comments are drawn as [Markdown](#markdown) without loading pictures from elsewhere, and reach the model only when the
  owner attaches them, [marked as from outside](github.md#the-reference-block).
- **It is read when it is shown**, again after 1 minute while it is in view, and with a button. When GitHub does not answer, what was
  read before stays, with its age.

### The plan

A [plan](plans.md) has a tab of its own, which comes with it. Asked for by the owner on 2027-01-01, in place of a page over the conversation and a bar above the message field.

- **It opens by itself when a plan waits for an answer**, unless the owner is typing. The conversation stays beside it, and the message field asks about the plan.
- **The answers are below the plan**, with the notes. The `×` of the tab puts the plan aside with those notes, and the panel is as it was before.
- **Approving is one button with an arrow**, as for a pull request, which opens the other ways to approve.
- **Its parts are tabs as those of files.** The first has at most 5 tasks over the text, and a button that says how many more there are, and how many of them are new or removed. It leads to the tab with all of them.
- **A plan that was sent back stays to read** until the next one comes, with a line that says so.
- **While Servo works, the tab is only read.** Its tasks follow the work, those that are done are struck through, and the message field takes what the owner wants to change. A plan that is completed while it is in view stays until the owner closes it.
- **A button beside those of the workflow and the agents** says how the plan stands: `Planning`, `Plan  Needs you`, or `Plan  4 of 7, 1 failed`. It opens the tab.
- **A line in the conversation about a task** has the icon and the color that the task has in the plan.
- **Notes in such a line are behind an arrow**, closed at first. What a line warns of is always shown.
- **In a window without room for the panel**, the plan is over the conversation until it is answered or closed.

### Background jobs

They are behind their own button in the toolbar, each with its output and a
button that stops it, because they go on whatever the panel shows. The button is there once the session has a job, and says how
many run. Those that ended stay in the list. The end of the output is shown, and it follows what the job prints.
`/jobs` opens the list, and `/agents` the panel at `Agents`.

## The inspector

It is [`/inspect`](surfaces.md) as a view of the window, in the place of the conversation and the
panel, and reads only. `/inspect`, `View > Inspector`, `⌥⌘I`, `Open inspector` at the [context](#the-window), and `Inspect` in the menu of a session open it, and `Done` or `Esc` leads back to the conversation, which is where it was. It opens at the newest step, and from the conversation of an agent at that agent's steps. It shows as much as the terminal's:

- **The steps**, at the left, with the time and cost of each, and the same views: `Everything`,
  `Commands`, `Problems`, `Permissions`, and `Cost and time`, each with how many it has. A field finds text in all of them, also in what a step printed. The
  whole session, its system prompt, and its tool definitions are the first rows. The arrow keys go through the list.
- **`Permissions`** lists the commands themselves, each with who let it run: `You`, `Reviewer`, `Rule`, `Read only`, `Project edit`, or `Mode`. One that didn't run says why, such as `Held back`.
- **`Cost and time`** is a table. A click on `Time` or `Cost` puts the highest first, and a second click brings back the order in which they ran.
- **An agent** is a row that a double click, `Return`, or `Go into this agent` enters. The breadcrumb then has the inspector and each agent above it. Back, `Esc`, and a click there leave it, and the step chosen before is chosen again.
- **`Details`** says in words what the step was, its figures first: what it took and cost, how full the context was after it, and how much of that it added.
- **`Sent to the model`** lists the system prompt, the tools, and each message of the request, with
  what the request before it did not have marked as new.
- **`Raw request`** is the exact JSON body, shown only when its hash is the recorded one. Otherwise it
  says why there is none.
- **`Reviewer`** is there for a command that a reviewer decided. It says what came of it, and has what the reviewer was sent as text and as it was kept.
- **`Log records`** has the lines of the log behind the step.
- **After a compaction**, the steps that the model isn't sent any more are dim in `Everything`, with a line beside them that ends at the compaction. Each says so and leads to the summary, and the summary leads to each of them.
- **The three forms that are code have `Copy`**, which takes the exact text. All other text can be selected.
- **It shows what was committed when it opened.** Once the session has gone on, a button says how many steps are new and reads it again. The chosen step stays.
- **Below 900 points beside the sidebar**, a step takes the place of the list, with a way back and to the step before and after it.

## Settings

`⌘,` opens a window of its own, with a field that finds a setting on any page. A change applies at
once, in open sessions too, and after its turn in one that works. One that waits for the next session says so. One that Servo
refuses goes back to what it was, with the reason below it.

What is on the pages below comes with the part of the app that it is about, so a setting without an effect is never shown.

- **Amounts and sizes are typed**, as in `$25`, `2.5m`, or 16 points. An empty limit means none.
- **Every menu of models has all that a provider offers**, the newest first, with a line that opens the rest and a
  search over all of them. The themes are shown as small windows in the app's own colors.
- **One subject has one icon everywhere**: that of its guide in the docs, which its command has too. An MCP server has the logo of the service that its host or its program names,
  from a list in the app, and otherwise the logo of MCP. A line that adds something has a plus, so that the names in a list line up.

The pages:

| Page | Holds | For one workspace |
|---|---|---|
| General | What opens at the start, whether the terminal's sessions are listed, login, the menu bar, what `Return` does during a turn, whether work is folded, tips, the version with [what is new](#what-is-new) in it, updates, and the `servo` link | No |
| Appearance | Light, dark, or as the system is, [the colors of each](#themes), fonts and their sizes, the lights of the message field, where the file tree is, workspace icons and colors, color behind changed lines, and how Markdown files open | No |
| [Shortcuts](#shortcuts) | The keys of everything in the menus, the one that opens the quick window, and what the message field has | No |
| Notifications | Which events tell the owner, what a notification shows, and approving from one | No |
| Widgets | The owner's [widgets](widgets.md#in-the-mac-app): on or off, where their lines stand, looking at one, removing one, and making one | No |
| Voice | On or off, toggle or hold, language, and the installed model | No |
| Models | The model and effort of new sessions, the backup, the one for titles and summaries, and compaction | On its page, without the backup |
| Providers | Each provider with its state, address, key, and models, and adding one | No |
| [Git](#git-hooks-and-instructions) | Worktrees and the names of branches, what Auto-Merge may do and when it stops, and how far back a session can be undone | Only whether sessions get a worktree |
| [GitHub](#github) | Signing in and out, and which workspaces' repositories Servo can see | No |
| Permissions | The mode, what `Auto` checks with and whether it skips commands that only read, the rules for commands and files, the sandbox, and the network | On its page, only stricter, without the mode's reviewer |
| Budgets | What was spent, and the limits on cost, tokens, requests, and turns | On its page, only lower |
| Agents | [What holds for all agents, and the owner's own](#agents) | On its page |
| [Skills](#skills) | The owner's skills, and those of plugins with their name | On its page |
| [Hooks](#git-hooks-and-instructions) | The owner's [hooks](extensions.md#hooks), and how many each plugin brings | No |
| [Instructions](#git-hooks-and-instructions) | How Servo writes its replies, which files with instructions it reads, and where a long one is cut | No |
| Plugins | [Agent Plugins](#agent-plugins), and the built-in plugins with whether each is on | No |
| MCP servers | [The owner's servers](#mcp-servers), each with its state, tools, and sign-in | On its page |
| Storage | [What sessions take](#storage), the limits, and trimming | No |
| One for each workspace | [Everything about it](#a-workspace) | It is one |

**The workspaces stand below the pages**, under their own heading, each with its icon and color. The settings button of a
workspace in the sidebar opens the window there. The other pages are about every workspace and
have nothing for a single one.

- **What the terminal shares is Servo's config**, read and written with `config.*` of [`servo
  rpc`](rpc.md#about-servo). The window has a `servo rpc` of its own, which ends with it. What only the app knows, such as its theme and where the file tree is, is
  in its own preferences, which every window follows.
- **The text and code fonts can be any that the Mac has**, and those for code are its fixed-width ones. Each has three sizes. A reply and a line of code above
  them show the choice.
- **A rule is for a command, for changing a file, or for reading one**, and starts as `Ask`. While the network is `Some hosts`, the hosts are listed below it.
- **A project can have defaults of its own**, in the first release, on its [workspace's page](#a-workspace).
- **What the owner has and what a project brings are never in one list.** The pages for agents, skills, and MCP servers show the
  owner's. A project's are on its workspace's page, which says that they are for everyone who works on it.
- **Providers are the owner's alone**, since a project could otherwise [send a key
  elsewhere](config.md). The same goes for the reviewer and for turning plugins on or off.
- **A project has to be trusted first**, and stays trusted when [the app writes its file](rpc.md#about-servo). An
  MCP server that the owner adds here is approved by that.
- **A value that a flag, a variable, or a project's file decides** says so and cannot be changed here.
- **A key is typed into a secure field**, goes to the keychain, and is never shown again.

### Shortcuts

- **`⌘W` closes what is in use**: a file, a web page, or a terminal in the side panel, then the tab of the panel, and from the conversation the window. `⇧⌘W` always closes the window. `⌃Tab` and `⌃⇧Tab` go through the tabs of the panel, or through those inside
  the one that has the keyboard.
- **Every item of the menus that only the app has** can have another shortcut, or none. Those that open a page or a menu and have none by themselves are in the list too.
- **A click on the keys listens for new ones**, `Delete` takes them off, and `Esc` leaves them. While a window listens, the menus do nothing, except for quitting and for opening the settings.
- **A shortcut has one owner.** One that something else in the app has can be moved, which the page asks first, and that one then has none. What every app has, such as `⌘C` and `⌘W`, is refused with its name, and so is a key that
  text is written with.
- **The menus, the hints, and the tips show what the owner chose**, and one with `⌃` leaves a terminal that has the keyboard. Only what differs from the app's own is kept, with the app's preferences.
- **Only the Mac app has this page.** A browser keeps most shortcuts for itself, and the Linux app has those of its page as they are.

### Themes

- **Light and dark each have a theme of their own**: the app's, the terminal's one with high contrast, or a [theme file](config.md#themes) that extends one of that side. The choice is the app's, apart
  from the terminal's `theme` key ([ADR-0191](../adr/0191-a-theme-file-colors-the-app-too.md)).
- **A file works as it is.** The app takes its page, its text, its accent, and its colors for code, and makes the steps between them, such as the sides and what is selected.
- **Its entry `app` has what only the app shows.** The left sidebar, the side panel, the message field, code, and the terminal can each have colors of their own, and what such a part leaves out is that of the window.
- **A changed file shows** when the owner comes back to the app. One that can't be used is listed with the reason, and a theme that was chosen keeps its last good colors.

### A workspace

One page has all that can be set for a workspace, so nothing about it has to be looked for elsewhere:

1. **Its name, icon, color, and folder.** The icons to choose from are folded away behind `Change…`.
2. **New sessions**: the model, the model for titles and summaries, compaction, and whether they get a worktree.
3. **Permissions**: the mode and the network.
4. **Limits** on cost, tokens, and turns.
5. **The project's own agents, skills, and MCP servers.**
`Remove from Servo` is in the menu of the workspace in the sidebar. Planned here are the effort, the rules, a limit on requests, and trust.

- **What is under 2 to 5 is the project's `.servo.json`**, and the files beside it. The page says that it is for everyone who works on the project. The name, icon,
  and color are the owner's alone.
- **A value that the project does not set shows the owner's**, as `Same as everywhere: Opus 5.6`, which is also the choice that removes it from the file.
- **Permissions and limits can only be stricter here**, never looser. The looser choices are left out, and a line says why.

### GitHub

Signed out, the page says what signing in is for and has `Sign in…`, with the code and `Copy and open GitHub` as on the
first start. Signed in, it has:

- **The account, with `Sign out`**, and that Servo reads pull requests and issues with it, and changes only what the owner asks for there, and where Auto-Merge is on. When Servo uses the login of
  `gh`, it says so, and has `Sign in…` in place of `Sign out`.
- **The repository of each trusted workspace** that has one on GitHub, and whether its pull requests are shown. A private one that Servo
  cannot see has `Choose…`, which opens the page on GitHub where the owner picks repositories. It says that an owner of an
  organization may have to agree there. The app looks again when its window is in front.

### Agents

The page has [the owner's config for agents](subagents.md) first, and then the owner's [definitions](subagents.md#definition-files). Each workspace's page has those of its project.

- **`For all agents`**: how many run at once, how many levels of agents can start others, and over how many running ones Servo points it out.
- **`Stop an agent at`**: cost, tokens, and requests, for each agent that has no limit of its own.
- **`Your agents`** come last, with `New agent`.
- **`New agent` asks for** a name, when to use it, the model, whether it can change files (`Yes`, `In a worktree`, or `No`), a cost
  to stop at, and its instructions. It becomes `~/.servo/agents/<name>.md`, which the terminal uses too, or from a
  workspace's page the same file under the project's `.servo/agents/`.
- **Agents can be changed and deleted here**, but not renamed. One in a folder of another tool has `Show in Finder` instead, and [fields that the page does not show](rpc.md#about-agents) stay in the
  file. A project's can be only while the project is trusted.

### Skills

- **`New skill` asks for** a name, when to use it, what to type after its name, who may start it (`You and Servo`, `Only you`, `Only Servo`, or `Nobody`), and its instructions. It becomes `~/.servo/skills/<name>/SKILL.md`, or from a
  workspace's page the same under the project's `.servo/skills/`.
- **They are changed and deleted like [agents](#agents)**, and [fields that the page does not show](rpc.md#about-skills) stay in the file. One in a folder of another tool has `Show in Finder` instead.

### Git, hooks, and instructions

- **Git** has the keys of `worktree`, `auto_merge`, and `checkpoints` that the owner may set, with what each does in words.
- **A hook is when, what, and how long.** The form lists every [event](extensions.md#hooks) in words, with what a hook may do then, and what its filter is held against. A program is typed in one line and split into its words, with quotes and without a shell. It needs its full
  path, and an address needs `https` unless it is on this Mac. Headers that the form does not show stay.
- **Instructions** holds `session.output_instructions` and what `context_files` reads.

### Agent Plugins

The page `Plugins` has three parts: the [Agent Plugins](agent-plugins.md) that the owner added, how those are updated, and the plugins that are built in. Of these it leaves out those that the app or a limit depends on, such as `commands`, `secrets`, `sandbox`, `reviewer`, and `budgeting`.

- **A row has the name, the version, what the plugin brings** in one line, and whether it is on. One whose update needs [approval](agent-plugins.md#approval) says why, with
  `Review…`. One that was switched off because its files changed says so, with `What changed`.
- **`Updates by themselves` is off at first**, and `Skip versions newer than` is 7 days, as in [updates](agent-plugins.md#updates).
- **A click opens a page for one**: its version, source, and commit, how it is updated when that differs from the others, everything it brings, with the command of each
  program, the variables that it may see, what Servo left out and why, and `Remove…`. A variable comes from the owner's shell or is not given. One that is a secret says so, and is set in config.
- **Adding one has two steps.** The owner gives a repository or a folder, and `Look at it` fetches it and runs nothing. Then the page lists what they approve: each program with its
  arguments, the variables, the packages from npm, and the rest, with a warning on a program whose version is not fixed, such as `@latest`. Only `Approve and add` installs it, and nothing is pressed by `Return`.

### MCP servers

- **A click on a server opens its page**: whether it is on, whether it answers with the reason when it does not, `Sign in…` or `Sign out`, its settings, its tools and prompts, and `Remove…`.
  The window has no session, so nothing is connected in it. `Check` starts the server, asks what it offers, and stops it, and that only happens on a click, because it runs outside the sandbox.
- **One that a project brings is off until the owner approves it** on its page, which shows what it runs or connects to.
- **The form for a new one has [everything that config has](mcp.md#configuration)**, and begins with what each needs: a name, and `On the web` or `On this Mac`.
  A server's JSON from its own instructions can be pasted, and fills in the form.
- **On the web** it asks for the address and the protocol, Streamable HTTP or SSE, how to sign in, and headers. Signing in is what the server asks for, or an app that the owner registered (`client_id`,
  secret, scopes, and callback port). An address without encryption has to be allowed with a switch.
- **On this Mac** it asks for the command, its arguments, its folder, and its variables.
- **Both have** what the server is for, which the model reads, whether it starts when it is first needed or with the session, and after how long a call is given up.
- **A header or variable can be a secret.** It is typed into a secure field and goes to the keychain, and config holds only [the reference to it](mcp.md#configuration).
- **Servo connects and shows what the server offers** before anything is saved. One that does not answer can be added anyway.

### Storage

For [the limits on what sessions take](storage.md):

- **The page opens with the total** against the limit, and how much of it is restore points, full command output, job logs,
  conversations, and the rest.
- **It sets `limit`, `session_limit`, and `trim_after_days`**, and says how many sessions the next trim is about and how much it frees.
  `Free up now…` lists what goes and what is lost with it, before it removes anything.
- **The largest sessions are listed**, each with `Trim…` and a choice between `Trim when unused` and `Always keep`, which is
  `keep`.
- **What the limit does not cover is apart**: worktrees, which Servo never removes to save space, the speech model, which `servo voice rm` removes, and
  Servo's logs.

### What is new

`/changelog`, a search, and the settings open a window with every version up to the one in use, the newest first,
and [its entries](surfaces.md) by headline under what is new, changed, and fixed. A breaking change is marked. A search
goes through every version. After an update `What's new` stands at the bottom of the sidebar until it was opened. Nothing opens
by itself.

## Outside the window

### Notifications

The app replaces the terminal's [notifications](visibility.md#notifications) while it runs, for
sessions it does not have in front: the same events and delays, and one for each session at a time.
A new one is posted after the old one is withdrawn, and never changes in place. Each belongs to one
question, is withdrawn when that is answered anywhere, and takes no answer in its first second.

The page decides all of this from [`sessions.watch`](rpc.md), and tells Servo with `sessions.tell` that the
hosts need not say it too. It does so only while macOS lets the app show notifications. A session that a
terminal has open is that terminal's to tell. Which events are told is `tui.notifications.on`, so the
switches in the settings hold for the terminal as well. Whether the text is shown is a choice of the app alone.

**The app's icon in the Dock has a number**, that of the sessions that call the owner, as [the menu bar](#the-menu-bar-and-the-quick-window) has. A switch on the page `Notifications` takes it away.

| Notification | What can be done from it |
|---|---|
| A question with choices, or one that wants text | Answer it |
| A command to approve that fits whole in the closed banner with its folder, and would stay in the sandbox | `Yes, once`, `No`, and `Open` |
| Any other command: longer, outside the sandbox, for a guarded file, or with a hidden or direction character in it | `No`, and `Open` |
| Finished or failed | `Reply`, and `Open` |

- **What fits is measured**, not assumed: the text is laid out as macOS 26 and 27 draw a closed
  banner, and a prototype has to show that the two agree before this ships. If they do not,
  approving is left to the app. Until that is shown, no command can be approved from one, and
  the settings have no row for it.
- **Approving needs an unlocked Mac.** macOS asks for that first. A longer-lived answer is never
  offered here.
- **When the app's previews are off**, the text is only the session's title and the fixed line that the
  terminal would show, and `Yes, once` is not offered. With previews on, the command is in the
  notification, which the terminal's never are. That is a change to
  [visibility](visibility.md#notifications) for this app only.
- **A small picture at the right has [the sign of the kind](#the-sidebar)**: a question, a plan, a permission, or an error. macOS always shows the app's own icon at
  the left. What is finished has no picture. The pictures are in `app/shell/notices/`.
- **The answers are in the notification's `Options` menu**, where macOS puts more than one. A question shows its
  choices there with `Something else…`, which opens a field in the notification, as `Reply…` does.
- **When macOS hides previews**, it shows a text of its own in place of the app's, because the package that the app sends
  them with (`mac-usernotifications`) can't set another.
- **The app takes all of its notifications away** when it quits and when it starts, since nothing hears an answer to one
  of an app that is gone. macOS shows them only for the bundled and signed app, not under `npm run dev`.
- **An answer that comes too late**, because the question was answered elsewhere or the turn was
  stopped, changes nothing, and the app says so.
- **What it can't show whole is answered in the app**: a question with several answers to pick, more than six choices, a
  long one, or a warning. Its notification has only `Open`.
- **`Reply` sends a message** and leaves the draft in the window alone. When Servo has to ask something before
  it can, such as whether to trust the folder, the window comes to the front with that question.

### The menu bar and the quick window

- **The menu bar item** shows how many sessions call the owner, those that failed or paused included, and a mark while any works. Its menu
  lists those sessions, and opens one with a click. It can be turned off.
- **It is the cog of Servo's logo**: plain when nothing works, with a dot while a session does, and with
  a number when sessions need the owner. The menu has `Needs you`, with the sessions that [call the owner](#the-sidebar), what each is about, and its sign, then `Working`, then
  `New session`, `Quick window`, `Open Servo`, `Settings…`, and `Quit Servo`.
- **One panel shows both**, the menu and the quick window. It comes over an app that fills the screen, has the
  keyboard without bringing Servo to the front, and gives the keyboard back when it closes. `Escape`, a click
  elsewhere, and the same shortcut or item again close it. What was typed into the quick window stays there.
- **The panel holds no session of its own.** The main window, which only hides when it is closed, tells it what
  there is and sends what it is given. The draft and the session in that window stay as they are.
- **A shortcut that works in every app** opens a small window. The owner chooses it the first time,
  because every likely default belongs to macOS, VoiceOver, or another app.
- **The quick window always says where a line will go**: a new session in the folder used last, or a
  session picked from the list that `Down` opens. `Return` sends and closes it, and `⌘Return`
  also opens the session. When something is in the way, such as a folder that is not trusted or no
  model, it stays open with the text and says what to do. A session that waits for an approval
  offers `Open` there, and cannot be approved from it. Slash commands and `!` need the window of a session, and say so.
- **The list has the sessions that call the owner, with their signs, and those that work**, then a new session in each workspace or in
  `Chats`. The shortcut is recorded in the quick window itself, which the menu opens before there is one. A shortcut that
  macOS uses is refused with the reason, as is one without `⌃`, `⌥`, or `⌘`, or one that most apps use themselves, such as `⌘S`. The settings can change it later.
- **The app stays in the menu bar** when its last window closes, so both go on working. A setting
  takes the item out of the menu bar, and another starts the app at login, which is off by itself.

### From other apps

- **`New Servo Session Here` is in the right-click menu of a folder** in the Finder, and `Send to Servo` in that of selected text
  in any app. macOS puts both under `Services`, where its settings can turn them off or give them a shortcut. Both open the quick
  window over the app that is in front. macOS brings Servo to the front for them, so Servo gives the other app its place back
  before the window opens.
- **A folder is where the new session starts**, in its repository when it is in one. It joins the sidebar only once something is
  sent there. When it is new and holds something that needs trust, the window says beforehand that Servo will ask. During the
  first start it is the answer to the question for a folder.
- **Text stands above the field** with the app it is from, and can be taken away. It goes along as words that are not the
  owner's, which the model is told, with the app's name in the letters that `servo rpc` takes for a source: `Google-Chrome`. When the message can't go and comes back to the message field, the text stands under it as
  a quote.
- **Both go when the window is closed with nothing typed.** With something typed they wait there with it.
- **When the app does not run**, macOS starts it, and only the quick window shows. The main window comes when it is asked for.
- **A file in `Changes` can be dragged to any app**, which gets a copy. One that was removed can't, and none can in the web
  interface.

## Carrying Servo

- **The app holds a signed `servo` of its own version** and starts `servo rpc` from it, so it needs
  nothing else installed. It uses the same `~/.servo` as the terminal: config, sessions, history,
  and keys are one set.
- **A menu item adds `servo` to the terminal**, as a link from `~/.local/bin` to the program in the
  app. When another `servo` is on `PATH`, it is named and left alone.
- **Two versions can meet.** A session that an older `servo` started stays on that version while it is at work, by the
  rules of [versions and updates](detached-sessions.md#versions-and-updates).
- **`servo update` leaves the app's copy alone** and says to update the app, since changing a file
  in it would break its signature.
- **[`servo app`](#servo-app)** opens the app from a terminal.
- **The environment of a terminal** is missing in an app that Finder starts, so tools could not be
  found and keys in variables would be gone. On its first start, and when asked, the app runs the
  owner's login shell once, for at most 10 seconds, to read its environment. It keeps it in memory
  only. What it could not read is named in the settings.

### `servo app`

`servo app` opens the app from a terminal on the current folder, as `Open Folder…` does with it: the folder is
in the sidebar, and a new session in it is in view. Text typed for a new session goes along.

- **It works whether the app runs or not.** The command has macOS open the folder with the app, by the app's identifier. The `servo` inside
  an app opens that app.
- **On the first start** the folder is the one that the app would ask for. Once the owner has chosen one, the folder is opened after that.
- **It grants nothing.** A folder that is not trusted [is asked about](#being-asked) as always. The app takes only folders, and does not offer
  itself for them in Finder.
- **Without the app** it says how to get it. On another system it says that the app is for macOS. Both exit `2`.
- **It is not shown yet.** The help and shell completions leave it out, as with [`servo web`](web.md#what-is-built), until the owner makes the app public.

## Getting and updating it

- **`Servo-<version>.dmg`** is a sixth file in each [release](distribution.md#what-a-release-holds),
  with its line in `SHA256SUMS`. It works on both processors. Installing is dragging the app to
  Applications.
- **It is signed and notarized**, and so are the two macOS `servo` binaries of a release. That
  happens in the release workflow, in a protected environment that waits for the owner's approval
  ([ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)).
- **It updates itself**, once a day by default and only
  after the owner says yes, from the same releases. An update has to have the owner's Apple
  signature and one of the updater's own. Whether that is Tauri's updater or [Sparkle](https://sparkle-project.org) is decided with the first release. `update.check` in config turns the daily check off here too.
- **Sessions [move to the new version](detached-sessions.md#moving-to-a-new-version)** once they are idle, and those that work go on through it. When the new version cannot talk to them, the question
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
- **It needs no Accessibility permission.** The planned [computer use](computer-use.md#how-it-is-built) would ask for one in a helper of its own, the first time the owner types `/computer-use`.

## Privacy

The app sends nothing anywhere but to the update address and, once the owner signs in, to GitHub, which then learns which
repositories they ask about. It has no analytics and no crash
reporting. A crash leaves a report on the Mac, and a menu item shows it.

## The release after the first

| Feature | What it adds |
|---|---|
| Widgets (`S727`) | The sessions that need the owner, and what is working, in three sizes. A tap opens one. macOS lets a widget refresh every 15 minutes or so, so it says when it was last right |
| Shortcuts, Spotlight, Siri (`S728`) | Start a session, send a message, ask what is running, and stop one, as actions for Shortcuts. Titles in Spotlight, never what was said. Speaking to Siri is offered where macOS supports it |
| The Share menu (`S1120`) | Text, links, and pictures of other apps in the quick window. It is an extension, so it needs an app that is signed by its team |
| [Canvases](canvases.md) (`F68`, `F164`, `F165`) | Pages that the model makes and those of plugins, as tabs of the panel, are there. A [browser](browser.md) too. So are the [views of MCP servers](canvases.md#views-of-mcp-servers) in the conversation, which can be pinned above the message field. Planned are sites and notes |
| Later | Vim editing |

A widget and a share extension run in Apple's sandbox. They read a small file that the app keeps up
to date in a folder the two share, with titles, states, and times and nothing from a conversation,
and act only by opening the app.

## Failure modes

| What happens | What the app does |
|---|---|
| `servo rpc` ends or does not answer for 10 seconds | Starts it again up to 3 times in a minute, then says so with a button. Sessions go on. The field keeps its text, and sending waits. While the app waits for an answer and hears nothing for 5 seconds, it asks whether Servo is there |
| Servo speaks another version of the protocol than the app | Says so, and that the app needs an update. Trying again would change nothing, so there is no button |
| Chromium closes a page by itself | Its tab closes |
| No network | The turn retries and fails as in the terminal, and the conversation says so. Everything stored can still be read |
| A project's folder is gone | Its sessions can be read. A message to one says which folder is missing |
| A file is too large to show, or is gone | Says which, in place of it |
| A file is damaged, or this system can't play it | Shows its name, format, and size, with the reason and a button that shows it in Finder |
| Lines were attached and the file changed since | They are sent as they were seen, and marked as out of date |
| GitHub does not answer, or the sign-in ended | Shows no pull requests in the sidebar, keeps the list of the panel with its age, and the page for GitHub says which, with `Sign in…` |
| A terminal's shell cannot start, or ends by itself | Says so in its tab, with the exit code and a button that starts it again |
| The folder of a terminal is gone | It goes on, as in Terminal. A new one says which folder is missing |
| The microphone was refused, or another Servo uses it | Says which, and opens the place in System Settings |
| A dropped file cannot be attached | When it is missing or may not be read, it is not added, and the reason of [terminal attachments](terminal-attachments.md#failure-modes) is shown at the field |
| A session's host crashes | Says so in the conversation, and opens it again on a click |
| No model is configured | Opens the guided setup of [provider setup](provider-setup.md) in place of the window, also when there are workspaces already. The owner can leave it, and `Choose a model` under the field opens it again |
| A project is not trusted | Shows the question with the files it is about, before anything of the project loads |
| Servo's home belongs to a newer Servo | Says which version is needed, and offers the update |
| The shell does not answer, or prints without end | Goes on with macOS's own environment, and says which tools may be missing |

## Performance targets

Measured on an M1 with 8 GB, with the app's own signposts, in a test that runs for each release.

| Metric | Target |
|---|---|
| Opened to the sidebar with 2,000 sessions | p95 at most 800 ms |
| A click on a session to its newest blocks, when its host runs | p95 at most 200 ms |
| Scrolling through 10,000 messages | No frame over 16 ms at the 99th percentile |
| A key to its letter in the field while a reply is written | p95 at most 16 ms |
| Memory with one long session open | At most 250 MB, Servo's processes left out |
| A file of 1 MB opened in `Files`, or the tree's next folder | p95 at most 100 ms |
| `⌘K` to its field taking keys | The next frame |
| Processor use with nothing working | At most 0.1% |

None of these is measured in CI yet. A row that did not change is not drawn again, a reply that grows draws only its last part, and the newest 200 blocks
are there at first.

## Testing

| Area | Cases |
|---|---|
| All sessions | From a name, the heading, and `⇧⌘A`; each filter and grouping; 2,000 sessions; a command allowed there, and one too long to be; several stopped, archived, exported, and deleted, one of them running; back and forward |
| Sidebar | The terminal's sessions hidden and shown, one that is continued in the app, one that needs the owner while hidden, and a workspace that has only such ones; a click and a double click on a name; cards that wait, one, several, and none, over each grouping and filter, a command and a question answered on their cards, one that can't be, and a session that is answered elsewhere while it is there; each grouping, order, and filter; the card for a session in each state, with the keyboard, over a menu, and for one that is deleted while it shows; two choices in one filter; each part of `Show`; no session, then the first one; pinned; a closed group with a session that needs the owner; a workspace without sessions; a renamed one seen by a second window; a worktree under its repository |
| New session | Each kind of target; lines attached first; a chat, its folder gone after it is deleted; a chat made a project, with and without Git, into a folder that exists, with a `.servo.json` that the chat wrote, and stopped halfway |
| Panel | Closed at first, opened by a first change, closed by the owner and left so, for each session; in the whole window and back, with comments under way; the tree left, right, above, and folded; a folder of 10,000 files |
| Terminals | Two at once in two sessions; a full-screen program; 100 MB of output; closed with something running, each choice; quitting; sequences that ask for the clipboard, a title, or a link; output attached with and without the shell's marks, with a secret in it; nothing of it in a log |
| Pull requests | Each group empty and full; both orders; rows that roll up and open; a review with every comment settled; every state of a check and a review; a comment on a line that is gone; `Ask to fix` with text in the field, twice, several during a turn, taken back, after a restart, and when it can't be sent; another one's pull request; signed out while it shows; a text that changed on GitHub, was cut, or hides something; a list that can't be read; a check with and without a log; a pull request created with and without Auto-Merge, as a draft, during a turn, and by a turn that opens none; GitHub slow, gone, and out of requests |
| Failed turns | Each cause and its buttons; a key fixed, then tried again; tried again after a restart; one that fails again |
| Files | 100,000 files; an ignored, a denied, and a binary one; a link that leads out; a file that changes while it is open; lines attached, then changed |
| Files that are more than text | Each kind, damaged and cut short; a ZIP whose index lies, a gzip that unpacks to 1 GB, and a picture that claims a billion dots; a PDF with a password, without its fonts, and one that never ends; a text with the name of a database; each kind before and after a change |
| Inspector | Each view and form; a hash that does not match; an entered agent; a compaction; 10,000 steps |
| Voice | Toggle and hold; refused; the download declined and interrupted; used by a terminal |
| Agent Plugins and MCP servers | Each kind of part; an update that asks and one that does not; files that changed; a source that cannot be reached; pasted JSON, whole and broken; each way to sign in; a secret that is in no file, log, or answer; a server that does not answer |
| Settings | Each page against `servo config`; an agent made, changed, and deleted, for the owner and for a project, trusted and not; one with fields the page does not show, and a name that exists; each part of a workspace's page set and put back to the owner's, with the project still trusted; a looser choice refused; one that a flag decides; no key in a log |
| Window | Each part of the way in the toolbar, whole and cut; back and forward over agents, the inspector, and a deleted session; a session open in two windows and in the terminal; quitting with work going, each choice; restored after a restart |
| Conversation | Every kind of block, and an unknown one; 10,000 messages; staying at the end and staying put; select across blocks; find in older ones; a reply of 1 MB |
| Field | Send, steer, queue, take back, recall; every slash command and each `ui.*` call; drop and paste of each kind; a denied path; input methods for Chinese and Japanese |
| Cost, undo, and side questions | A model without a price; a budget set, raised, and reached; a restore point whose files changed since; a restore while a turn runs; a side question during a turn, hidden and shown again |
| Forks | Files the same, changed, and not known; a source that runs a turn; brought over twice and taken back; a file that does not fit; a fork whose source was deleted |
| Archive, export, delete | The open session; one that runs; undone in time and too late; shown and brought back; each form, with and without thinking; a session with agents, with the only copy of some work, and one that is kept |
| Storage and what is new | Each limit; a trim that is confirmed and one that is not; a kept session; a version without entries of one kind; a search without a result; the first start after an update |
| Being asked | Each kind; a question with one choice, with several, without any, and answered in the owner's own words; a rule edited until it no longer covers the command, and one for each of two commands; a command of 10,000 characters; hidden characters; answered elsewhere; typing on when a card appears; a double click on the first of two cards; two cards at once; text that arrives above a card; the whole way by keyboard, and with VoiceOver; an answer typed in the field |
| Notifications | Each row; a command that just fits and one that just does not, on macOS 26 and 27; previews hidden; locked; too late; a second question for the same session; a session in front; permission denied |
| Quick window | From a full-screen app; no shortcut chosen; one that macOS uses; a new session and an old one; an untrusted folder; a session that waits for an approval |
| From other apps | A folder that is new, known, in a repository, and with files that need trust; text that is taken away, sent, and refused; the app not running, and in its first start; closed with and without something typed |
| First start | No provider, no folder, both; GitHub signed in, left out, cancelled, with a code that ran out, and with a repository that Servo cannot see; a new project; only a chat; a key from the shell, a pasted one, a wrong one; setup closed halfway; from the disk image |
| Carrying Servo | No other `servo`, an older one, a newer one; the link; a login shell that hangs, prints, or fails |
| Release | Both processors; a notarized app opened on a Mac that never saw it; an update from the version before; an update with a wrong signature is refused |
| Access | Everything by keyboard; VoiceOver; larger text; more contrast; reduced motion; light and dark |

`task mac:test` checks the types, runs the unit tests of the page and the shell, and builds the page. What the app does with sessions runs against a real `servo rpc` with a scripted
model, without a window, on Linux (`task mac:sessions`). `task mac:e2e` uses the built page in WebKit on Linux, with real clicks and keys and the same kind of Servo. It
also measures each screen: icons and words in one line are level, buttons side by side have one shape, and nothing lies over a button; `task mac:screens` does that alone, without a Servo.
CI runs all of it only when the app or the protocol changes, in jobs side by side that each stay under the 8 minute soft cap: the shell (`Mac app`), the sessions (`Mac app sessions`), the window (`App E2E Tests`), and the screens (`Mac app screens`).
Each test has a home of its own, and all of them share one copy of the program that [sessions run from](detached-sessions.md), since a disk that writes 360 MB for each test makes turns end seconds late.
The browser, the item in the menu bar, the quick window, and what comes from and goes to [other apps](#from-other-apps) are used in the real app on a Mac in CI, when the shell or their own pages change. The rest of macOS (the windows, the menus, a drop, notifications) is tried by hand in the real app, and the rest of how it looks is checked by eye, in the page's own scenes
(`npm run dev` in `app/page`).

## Decisions

| Decision | Why |
|---|---|
| For macOS first, with Tauri | The owner's choice. A native one was built and compared: it took more work to look as designed, and its screens would be built again for the web |
| The first release is setup, the sidebar, and working sessions | The owner's choice. Something small is in use early, and each later part is a release |
| The app is in this repository, in `app/` | The owner's choice. The protocol and the app that speaks it change together |
| A short, sandboxed command can be approved from a notification, once | The owner's choice. It is offered only when all of it is in view, and macOS makes sure that the owner is there |
| Sessions are grouped by workspace | The owner's choice, after the Copilot app. Other groupings are one menu away |
| Full parity, voice and the inspector included, before the app is complete | The owner's choice. Nothing has to be looked up in a terminal |
| Files can be read before a session starts | The owner's choice. Other apps show it only afterwards, when the question is already asked |
| Signing in to GitHub is a step the owner can leave out, and needs no `gh` | The owner's choice. Not everybody has `gh`, or uses GitHub |
| Servo writes to GitHub for Auto-Merge and for what the owner presses | The owner's choice, in [ADR-0166](../adr/0166-the-app-changes-pull-requests-for-the-owner.md). Showing pull requests only reads |
| Providers are global, and a project's defaults are in its `.servo.json` | The owner's choice. A key belongs to a person, and a project's defaults to everyone who works on it |
| Sessions that need the owner are in one group on top | The owner's choice. They are the only ones that wait for a person, and were spread over the workspaces |
| The panel is closed until something changed | The owner's choice. An empty panel takes a third of the window |
| Files are always a tree, left of the code | The owner's choice. They have to be seen in the structure that they have in the project. The tree can be folded when the code needs the width |
| The terminal's sessions are hidden until the owner asks for them | The owner's choice. The app starts with what was opened in it, and a long history from the terminal would bury that |
| No message stays pinned over the conversation | The owner's choice, after using it. It covered text and felt awkward |
| An attachment is a mention in the text | The owner's choice. The sentence says what the file is for. Only a picture stands over the field too, because its name does not say what it shows |
| A pull request's activity is newest first | The owner's choice. What changed last is what they came for |
| Terminals in the panel, several for each session | The owner's choice. A quick look or a server needs no second app |
| Servo cannot see a terminal | It is the owner's, with their keys and without a sandbox. A session that could type there would have neither rules nor a sandbox |
| One click creates a pull request, and the model writes it | The owner's choice. Committing, pushing, and the words need the model. Merging is left to [auto-merge](auto-merge.md) |
| A workspace has all its settings on one page | The owner's choice. They were spread over six pages, each with a menu that was easily missed |
| A card has a fixed place | New output would otherwise move a button under the pointer |
| The keyboard reaches a card only on purpose | Typing goes on when a card appears |
| No default for the global shortcut | `⌃⌥Space` and its like are taken by VoiceOver and by switching keyboards |
| macOS 26 and later | One look and one set of system calls. The owner's Mac runs it |
| Its own `servo` inside | Nothing to install first, and an app and a protocol that always fit |
| Released with every Servo version | One version to think about |

## Out of scope

- **The Mac App Store**, and an app for iPhone or iPad
  ([ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)).
- **Editing files**, and accepting or rejecting changes (`F115`).
- **Buttons that commit or merge.** The owner asks Servo for it.
- **A terminal that Servo can use.** The model has `bash` and jobs.
- **Sessions on another machine.** `servo rpc` over SSH makes that possible, as the [terminal](rpc.md#over-ssh) does it.
