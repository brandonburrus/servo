---
type: Technical Spec
title: Mac app
description: "The planned native Mac app: its window, sessions by workspace, how a conversation is shown and driven, files, voice, the inspector, settings, approvals, notifications, the menu bar and quick window, how it carries and updates Servo, and what comes in the release after the first."
tags: [spec, tech, desktop, macos]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Mac app

**Status**: Approved by the owner on 2026-12-24 and, as changed since, on 2026-12-28. Being built in `app/`, and not released: [what comes first](#what-comes-first) says which part is there · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F66`, `F67`, `F86`, `F158`) · **Decisions**: [ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md), [ADR-0062](../adr/0062-a-session-has-its-own-host.md), [ADR-0108](../adr/0108-a-chat-is-a-session-in-a-folder-of-its-own.md), [ADR-0109](../adr/0109-an-edit-in-an-app-keeps-trust.md), [ADR-0110](../adr/0110-servo-signs-in-to-github.md)

The terminal shows one session well. It cannot keep every session in view, tell the owner about one
while they work elsewhere, or show changes and pictures as a window can. This app does, and is
complete enough to work in all day. The terminal stays, and both show the same sessions at the same
time.

It is written in Swift for macOS 26 and later, in `app/` of this repository, and reaches Servo only through [`servo rpc`](rpc.md).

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
| 1, setup (`S182`, `S726`) | The first start, from a folder to a model. The app's own `servo`, signed and notarized, in a disk image that updates itself |
| 2, everyday work | Changes, slash commands, `@` completion, attached files, a command's full output, notifications, worktrees, `servo app` |
| 3, files and workspaces | The file tree, attaching lines, comments on changes, agents and jobs, names and colors of workspaces, chats, new projects, `⌘K` |
| 4, settings | The settings window, and signing in to GitHub with pull requests in the sidebar |
| 5, outside the window | Answering from notifications, the menu bar, the quick window, and dictation |
| 6, everything else | The inspector, cost and budgets, undo, forks, side questions, archive, export, delete, storage, what is new, and diagrams |

Until the setup is there, the app takes the `servo` that the login shell finds, and a provider is set up in a terminal.
Until slash commands are there, a line that begins with one, or with `!`, is not sent: a note says so, and the text stays in the field.
A turn that failed offers `Try again`, or `Compact and try again` when the conversation no longer fits the model. The buttons that lead to the settings come with them.

## The window

```
+---------------+-----------------------------------+------------------+
| Pinned        | Public API > Rate limiter  main v |  Changes  Files  |
|  Store rewrite|                             2 jobs|  Agents          |
| Sessions      |                                   |            |     |
| Chats         |   conversation                    |  limit.rs  | tree|
| Public API    |                                   |            |     |
|  Rate limiter |                                   |            |     |
| Billing       |  +-----------------------------+  |            |     |
|  Export     ? |  | +  message              mic |  |            |     |
|               |  +-----------------------------+  |            |     |
| Settings      |  model  effort  mode   $1.84  38% |            |     |
+---------------+-----------------------------------+------------------+
```

- **The sidebar** has the sessions of the app's workspaces, below.
- **`⌘N` starts a session**, in the workspace of the one in view. So does the button over the
  sidebar. [A new session](#a-new-session) says what it shows.
- **The conversation** is drawn from [blocks](rpc.md#the-conversation-as-blocks).
- **The panel** on the right shows `Changes`, `Files`, and `Agents`, each with an icon, and can be closed and made
  wider. While it is narrow only the chosen one keeps its name. [Canvases](canvases.md) join it later.
- **The toolbar** has the way to what is in view, the branch, a button for background jobs with how
  many run, and the panel's button. The way starts with the workspace, then the session, then each
  agent that was entered or the inspector, and a click on a part goes back to it. An agent has its diamond before its
  name. When there is no room for the whole way, a button in its middle lists the parts that are left out. The branch opens a
  list to switch, to start a new one, and to move into a worktree.
- **Back and forward** stand before the way, also as `⌘[` and `⌘]`. They go through what this window showed: sessions, agents, the
  inspector, and the page for a new session. A session that was deleted is passed over. Like the choice of a session, they stop nothing.
- **Model, effort, and permission mode** are under the message field, at its left. Cost and how full
  the context is are at its right. Each opens its choices.
- **A model is named without its provider**, whose logo stands beside it. Once a session has messages, the menu
  says for each other model what reading the conversation again costs, once. A provider's name is beside the model
  only when two usable models read the same.
- **Each permission mode says what it does** in its menu. `Auto` also has a button that opens [its
  settings](#settings), where the reviewer is chosen.
- **The context is a ring** that fills. Its color goes from green, up to 30%, over yellow at 50% and orange at 70% to
  red from 90%. A click shows what takes the space, with `Compact` and `Open inspector`, and the
  [session's budget](#cost-and-budget).
- **Windows and tabs** are the system's own. A session can be open in several windows. The app opens
  where it was left.
- **Closing a window stops nothing.** Quitting while sessions work names them and asks: `Leave them
  working`, which `Return` gives, `Stop them`, or `Cancel`. A session that is also open in a
  terminal is always left. Logging out and restarting for an update leave everything without asking.
- **When the window is narrow**, the panel goes first, then the sidebar, each with a button that
  brings it over the conversation. Long titles are cut in the middle and shown whole under the
  pointer.

### The sidebar

- **It is there once there is a session.** Until then the window has no sidebar, and the button for the settings
  is at its bottom left.
- **It shows what belongs to the app**: the workspaces that the owner opened in it, and in those the sessions that were started or
  continued there.
- **The terminal's sessions are hidden at first.** `Terminal Sessions`, under `Show` below and in the menu `View`, shows them in the same
  workspaces. A workspace that has only such ones says how many, such as `2 in the terminal`, with `Show`. What is hidden is also left out
  of `Needs you`. One that the owner continues in the app is shown from then on.
- **A workspace can leave the sidebar** with `Remove from Sidebar` in its context menu. Nothing of it is deleted, and opening the folder brings it back.
- **`Pinned` is first**, with the sessions that the owner pinned. Then come all others, grouped by
  workspace. A workspace is a project as the [sessions screen](sessions-screen.md#the-screen) has it:
  a repository with all of its worktrees, or a folder.
- **`Chats` is the first group.** A [chat](#chats) belongs to no workspace.
- **A row is a title with a mark on each side.** The one at the right edge says whether the session needs
  the owner, works, is finished, or has failed, and is not there when it has nothing to do. The one at the
  left is the [pull request](#pull-requests) of its branch. One that needs the owner also has the line of the
  [sessions screen](sessions-screen.md). Under the pointer the time shows, and then [a card](#a-card-about-a-session).
- **A closed group with a session that needs the owner** has its mark on the group.
- **A workspace shows its 10 latest sessions**, with one that needs the owner or works always among
  them, and the rest on a click. One without a session says so.
- **Under the pointer a workspace has three buttons**: [its settings](#settings), `Create from…`,
  and a new session. `Create from…` offers a branch, a pull request, and a worktree that exists.
- **One menu groups, sorts, and filters.** Groups are by workspace, by status, or none. The order is
  by last activity, name, status, or the state of the pull request: open, draft, merged, closed, and then none. The filters are status, branch, the state of its pull request (draft, open,
  merged, closed, or none), and where a session was started: the app, a terminal, or an automation. Each filter takes several
  choices, such as draft and open. The same menu closes or opens every group, and marks everything as read. These choices
  belong to the app, not to Servo.
- **`Show` in that menu adds to every row**: the repository and the branch, on a second line, and the time. It also lists the archived sessions.
- **A context menu** on a session pins, renames, stops, exports, marks as seen, archives, and
  deletes it, copies its ID, and opens its pull request. Pinning is only there, and not on the row. Keeping a session whole is on
  the page for [storage](#storage).
- **Rows do not move** while the pointer is over the sidebar.

What the context menu does:

- **`Archive` hides a session at once**, with a line at the bottom of the sidebar that can undo it for 6 seconds. The
  menu's `Show` has `Archived`, which lists them dimmed, and [using one brings it back](session-library.md#archiving). A
  session that runs has no `Archive` and no `Delete…`.
- **`Export…` asks for the form**, [Markdown or JSON](session-library.md#exporting), and for Markdown whether to include
  thinking. It says that keys which Servo does not know may still be in it. macOS then asks where to save.
- **`Delete…` says what goes and what stays** before it does anything: the messages and agents, the size, the cost that leaves the
  totals, and the branch or worktree that is kept. `Cancel` has the keyboard. When it would lose [the only copy of some
  work](session-library.md#deleting), the dialog says that first.

### A card about a session

A card beside a row says what the session is about without opening it. It has at most three parts:

1. The title, when it was last active, and what it does now: the question it asks with its command, the step that runs, how long
   the last turn took, or why it failed. Under that are the first three lines of its last answer, or of the owner's message while it works.
2. A line for each of these that it has: the workspace, the branch and whether it is a worktree, the pull request and its state, the
   files with the lines added and removed, the agents and jobs that run, and where it was started when that was not the app.
3. The model, the effort, what it cost, and how full the context is.

- **It comes after half a second**, and at once on the next row while one is open. It goes when the pointer leaves the row and the card, and
  on a click, a scroll, `Esc`, or an open menu. The keyboard on a row shows it too.
- **It only informs.** It takes no focus and has no buttons, so nothing is approved from it by accident.
- **Looking changes nothing.** The card is read from [the row and the stored log](rpc.md#about-sessions). It starts no host and does not mark
  the session as seen.

### Pull requests

A session whose branch has a pull request on GitHub shows that at the left of its row, with an icon for each
state: draft, open, merged, and closed. The newest one counts when a branch has several. The number and state are on
[the session's card](#a-card-about-a-session).

Servo [asks GitHub](github.md#pull-requests-by-branch) for them, for trusted projects only, once the owner has
[signed in](github.md#signing-in). Signing in is a choice, on the [first start](#how-it-looks-and-moves) or later in the settings.

- **Without it nothing about pull requests is shown**: no icon, no filter, and no order by them. `Create from…` has `Sign in to
  GitHub…` in the place of its pull requests, and that is the only reminder.
- **A lookup that fails shows nothing** in the sidebar. The [page for GitHub](#github) says why.
- **An existing `gh` login does as well.** Servo uses it when the owner has not signed in, and needs no `gh` otherwise.

### Workspaces

A workspace has a name, an icon, and a color, and the owner can change each on [its page of the
settings](#settings). The name starts as the
folder's, the icon as a folder, and the color as gray. The color is on the icon, here and in
the toolbar, and never on the name. A setting turns icons and colors off.

- **14 colors**, gray among them, each with a shade for light and for dark that has a
  contrast of at least 4.5 to 1 on the sidebar.
- **74 icons** from [Lucide](https://lucide.dev), found by name in a field.
- **[Servo keeps them](rpc.md#about-workspaces)**, by the project's root, in the owner's
  Servo home and never in the repository. So they are personal, and every surface can show them.

### Chats

A chat is a session without a workspace, to ask or try something. It has the same field, model, and
inspector, and no branch or files, and no panel until a [canvas](canvases.md) opens one. It works in an
empty folder of its own under `~/.servo/app/chats/`, without Git, which Servo makes and deletes with it
([ADR-0108](../adr/0108-a-chat-is-a-session-in-a-folder-of-its-own.md)).

**A chat can become a project.** `Make a project` stands in the toolbar where a session has its branch,
and is in [search](#search-everything) too.

- **It asks for three things**, each with a default, so `Return` is enough: the name, which starts as the
  chat's title; the folder, which starts as that name in the folder last used for a project, or `~/Projects`; and
  `Set up git`, which is on.
- **The chat goes on in the new project** with its whole conversation, and the files that it made. Its row
  moves from `Chats` to the new workspace, and the panel opens on its files.
- **Git starts without a commit**, so those files show as new and the owner makes the first one.
- **It waits for the turn to end.** The button is off while the chat works or has a job running.

### A new project

`New project…` stands in the menu that picks a workspace, below those there are. It asks for the same three things as a
chat that becomes a project, with the same defaults, and the name is empty. The folder is new and stays empty, and the
session that is being written starts there. [`workspaces.create`](rpc.md#about-workspaces) makes it.

### A new session

The message field is in the middle of the conversation, under `New session in` and the workspace's name, and moves to
its place with the first message.
Under it, where cost and context will be, the owner picks the workspace, `Chats`, [a new project](#a-new-project), or another folder.
The branch button says where the work will happen, such as `New worktree from main`. The panel shows
the files of the chosen workspace, so lines can be attached before the first message. Nothing is
stored before that, as in the terminal.

**One tip is at the bottom**, of the kind that the terminal shows in an empty conversation, with the app's
own shortcuts. Each new session shows the next one, and a setting turns them off.

### Search everything

`⌘K`, or the button over the sidebar, opens a field over the window that finds sessions, files of
the workspace in view, commands, and settings. With nothing typed it lists the sessions that need the
owner and those used last. What was said in a session is searched once `F23` ships, and a match shows its line and
opens the session there. The arrows and
`Return` choose, and `Esc` closes it.

### How it looks and moves

- **It follows Apple's Human Interface Guidelines** for macOS 26. Liquid Glass is on what floats:
  the sidebar, the panel, the field, menus, and buttons. Text and code are on solid ground, and glass
  is never on glass.
- **Color says something.** It is on a workspace's icon, a state, code, and the button to press next.
  Buttons that are on, folders, what the owner wrote, and the settings have none, and the settings look like
  those of macOS.
- **Menus have an icon for each entry**, and a model has the logo of its provider, in the menu, under the field, and
  in the settings.
- **Shortcuts use Apple's symbols** — `⌘`, `⇧`, `⌥`, and `⌃` — in Apple's order
  (`⌃⌥⇧⌘`) and without `+`: `⌘K`, `⇧⌘Z`, `⌥⌘Esc`. Menus, hints, settings, and the
  quick window draw them that way, never `Cmd+K` or `Shift+Command+K`.
- **The colors have the terminal's hues** ([DESIGN](../DESIGN.md)), adjusted for a window, which has large areas and small icons that a terminal has not. In dark they are
  a little calmer, and in light a little stronger, on a paler page. Text has a contrast of at least 4.5 to 1, and an icon of 3 to 1. The main
  button, a switch that is on, and a ticked box are a deeper teal than the accent, with light text. The button and the switch have a soft gradient,
  and the button a lit top edge, like the docs' `Get Started` but quieter. Over the button it gets a little lighter, and pressed it sinks in. The theme is
  light, dark, or the system's. How solid the window is can be set, and `Reduce transparency` makes
  it solid.
- **Nothing waits for an animation.** A click or key takes effect in the first frame, each movement
  can be interrupted, and none is longer than 280 ms. With `Reduce motion` nothing travels.

**The first start** shows one page in the whole window, without a sidebar: `Choose a folder`, then the trust
question for it, then the [guided setup](provider-setup.md) when no model is configured. Each step
says what is next, and a setup that is closed unfinished comes back to this page. The trust question
has no button on `Return`. While the app reads the shell's environment, below, it says so.

How these pages work:

- **`Folder`, `Trust`, `Provider`, and `Model`** stand at the top as breadcrumbs, and each one behind the owner can be
  opened again. A step that is not needed is left out, such as the provider when one is configured.
- **The first page also has `New project…` and `Just chat`**, which need no trust question.
- **The trust page lists what the folder brings**: its `.servo.json` and what that changes, MCP servers, skills, and agents.
- **Providers whose key is in the shell, or that answer on this Mac, come first** and say so. A key can also be pasted. The app
  checks it with a request that costs nothing, and lists the models that the provider answers with.
- **The last step offers GitHub**, with `Sign in to GitHub…` and `Not now` side by side as equals. It says what signing in
  is for and that Servo can only read. The app shows a short code, copies it, and opens the page on GitHub that asks for it. Then it
  says who is signed in, and whether Servo can see the chosen folder's repository. If not, `Choose repositories…` opens
  GitHub. `Start` works either way. The step is left out when `gh` is signed in already.
- **It ends at the field for a new session**, with the folder and the model chosen.

## The conversation

- **The newest 200 blocks are shown first**, and older ones load as the owner scrolls up. The view
  stays at the end while it is there, and stays put when the owner has scrolled away, with a button
  that says how much is new.
- **Work is folded**: commands, thoughts, and skills next to each other are one line until a click
  opens it, a command, or its full output. A setting shows everything. How long it took is at the
  right under the pointer. The time of what runs now is always there. One folded command shows its description, and
  one folded thought opens to its text, without a second line that says how long it took.
- **A finished turn ends with one line**: how long it took, what it cost, and the lines that it added and removed.
- **All of it is one column**, at most 820 points wide and with 24 at each side. Messages, cards, code, and the message field have the same left and right
  edge. The text under the field stands on solid ground, so nothing shows through it.
- **A message has buttons under the pointer**: undo from here, fork from here, and copy.
- **A message shows its images above its text**, and a click opens one large. Other files are named in the message.
- **Looking starts nothing.** A saved session is read from its log, and its host starts with the
  first message or command.
- **Text can be selected across blocks and copied** as Markdown or plain. Code has a copy button and
  colors. A picture is shown, and a link opens in the browser after the app shows where it leads when the
  text says otherwise.
- **[Markdown](#markdown) is drawn in full**, diagrams included.
- **`⌘F` finds text** in the whole conversation, older blocks included.
- **The empty field asks something**, in the words that the terminal uses: by time of day and on weekends in a new
  session, `Where to from here?` and its like between turns, and `Anything to add?` while one runs. A chat has its own.
  The words change with a turn and never while the owner looks at them.
- **The button that sends is quiet while the field is empty**, and has its color once there is something to send. While a turn runs
  and the field is empty, it stops the turn.
- **Markdown is styled while it is typed**, with the marks kept and dimmed: emphasis, code, headings, lists, and quotes. What is sent is what was typed.
- **The field** is one line and grows to half the window. A `+` at its left attaches files and
  inserts mentions, skills, and commands. `Return` sends, `⇧Return` starts a new line, and
  `⌘Return` does the other of steering and queueing while a turn runs. Undo, spelling, and
  dictation are the system's own. A draft is kept for each session, also through an update or a
  crash.
- **`Esc` does one thing at a time**, the first that applies: ends what an input method is
  composing, closes a list, the search, or a sheet, refuses on a card that has the keyboard, then
  stops the turn. `⌘.` always stops the turn. `Return` while an input method is composing never
  sends.
- **`@` and `/` complete** files, skills, and commands. Every slash command works, and what one
  shows is drawn as a sheet, a list, or a page of text. `/help`, `/copy`, `/new`, `/sessions`,
  `/detach`, `/quit`, and `/changelog` act on the app. `/model`, `/effort`, `/branch`, and
  `/worktree` open the button that does the same, `/provider`, `/permissions`, `/mcp`, `/plugin`,
  `/sandbox`, `/config`, and `/storage` the page of the [settings](#settings), and
  `/inspect` the [inspector](#the-inspector). `/cost` opens [the cost](#cost-and-budget), `/undo`
  [its dialog](#undo), `/fork` and `/fork take` [theirs](#forks), and `/btw` a [side question](#a-side-question). `/theme` and `/keybinds` say that they are the terminal's.
- **A reply has a button that copies it.**
- **When a backup model answers**, a line above the field names both models, with a button that tries the first one again.
- **Files are attached** by dropping or pasting them, or with a button. They are shown as small
  pictures that can be removed. The limits and the paths that are never read are those of [terminal
  attachments](terminal-attachments.md).
- **Lines of a file are attached** from `Files` or `Changes`, with `Attach as context`. They are
  shown in the field with the file's name and the line numbers. The model gets the lines [as the owner
  saw them](terminal-attachments.md#lines-of-a-file), with the path and the numbers.
- **Waiting messages** are listed above the field, and can be edited or taken back.
- **Prompts are recalled** with the up arrow in an empty field, and on through older ones while the
  recalled text is unchanged, from the history that the terminal shares.

### Cost and budget

The cost under the field opens [`/cost`](visibility.md#cost) in the place of the conversation and the panel: a list by
agent, by message, or by model, and beside it what the chosen one cost, what that went on, its tokens, and what the cache saved.
`See each step` goes on to the [inspector](#the-inspector).

**A session can have a budget.** The context's menu and the cost show what is spent of it, in the colors of the context, or
offer to set one. It is [set for this session alone](rpc.md#what-the-session-connection-gains), counts its
agents, and stops a turn as the [limits](config.md) in the config do. A session starts with the limit of the config.

### Undo

`Undo from here`, the command, and the panel's menu open one dialog. It lists the restore points, each with its message
and time, and shows for the chosen one which files change and how, each open to its lines, before anything does.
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

`/btw` opens a panel over the right side of the window. Its answer is not part of the conversation. Hiding the panel
keeps the answer, and `Put in message` copies it to the field. It can be asked while a turn runs.

### Markdown

Replies and Markdown files are drawn the same way: GitHub's Markdown, with tables, task lists, alerts, footnotes,
strikethrough, and `#123` as a link in a project on GitHub.

- **A `mermaid` fence is drawn as a picture** by [mermaid](https://mermaid.js.org) itself, in the
  app's colors. The library is part of the app and runs in a web view without network, and gets the text of the
  fence and nothing else. `Show source` switches to the text, which is also what is shown while the fence is open and when it
  does not parse. A diagram wider than its place scrolls and can be opened in a window.
- **HTML is shown as text**, and a picture from the network is a link. A page that the model read could
  otherwise have it load an address with something in it.

### Voice

A microphone in the field turns speech into text there, with the plugin, the models, and the rules of
[voice input](voice.md). A click starts, a second one stops, and holding the button, or its shortcut,
records for as long as it is held when `voice.record` is `hold`. The field shows words as they are
recognized, a level, and the time. Nothing is sent by it.

- **It works through [`servo rpc`](rpc.md#voice)**, since the app links none of Servo.
- **macOS asks for the microphone in the app's name**, at the first use. A command that a session runs
  outside the sandbox could then record as well, as in a terminal, and the app says so before the
  first recording.
- **The first use names the download** and asks, in a sheet that shows how far it is.
- **Without the plugin there is no microphone.**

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
- **The card says what and why, and then shows the command.** The first line is what the command does, in the
  description that the model gave it. The second has the folder, and the rule, mode, or reviewer that asks.
- **The choices are those of [permissions](permissions.md#asking-the-owner)**, in its words. `No` is alone at the
  left. `Always`, `This session`, and `Once` are at the right, with `Once` the prominent one. `No` also refuses
  a sandbox rerun, which the terminal calls `Deny` today.
- **A job that wants to [listen on a port](executors.md#listening-on-this-computer)** asks on a card too, with its ports, its
  command, and `Always in this project` for `Always`. A request that is newer than the app offers only `No`.
- **A question with a [page](automations.md#making-one)** shows it where a command would stand. Until its end has been
  reached, only the last choice works, which changes nothing. With a page that is newer than the app, that choice is the only one.
- **A card never takes the keyboard by itself.** `⌘J` moves there, to `No`, and `Tab` and `Space`
  go on from it. VoiceOver announces a new card. No choice answers to `Return`.
- **While the model waits for an answer to its question**, the field says `Answering: Which
  database?`, and what is sent there is the answer. A button switches it to an ordinary message.
- **The card is safe to look at**: control characters are spelled out, and text that reverses
  direction is made visible.
- **Whoever answers first wins**, here, in the terminal, or from a notification. The others show the
  answer and who gave it.

## The panel

- **`Changes`** has the views of [`/diff`](visibility.md): the last turn, uncommitted, the session,
  and the branch. Files are in a tree, with changes in one column or two, colored, and pictures side
  by side. A file says which command changed it last, and a click opens that step in the inspector. The owner selects
  lines, and comments on them or attaches them. The comments go to the field as they do in the terminal. A menu goes back
  to an earlier state with [`Undo`](#undo). An agent that works in its own worktree has its changes in the same menu
  of views. The app edits no file itself.
- **`Files`** has the workspace's files, with an icon for each kind. A click shows one with its
  colors, to read only. Files that Git ignores are dimmed, and [those that Servo never
  reads](terminal-attachments.md#which-paths-may-be-read) are listed and cannot be opened.
- **A Markdown file opens formatted**, as [above](#markdown). Two buttons switch between that and the source, and a
  setting says which comes first. In both a part can be picked and attached: a paragraph, a list, or a table of the
  formatted file stands for its lines.
- **The tree is at the right of the file**, can be closed, and a setting moves it to the left.
- **`Agents`** has the tree of [`/agents`](subagents.md) with what each does and costs. One opens in
  the place of the conversation, where it can be messaged and stopped, and the toolbar shows the way
  back.
- **A file opens in the owner's editor** from its row, at the line in view.

**Background jobs** are behind their own button in the toolbar, each with its output and a
button that stops it, because they go on whatever the panel shows.

## The inspector

It is [`/inspect`](surfaces.md) as a view of the window, in the place of the conversation and the
panel, and reads only. It shows as much as the terminal's:

- **The steps**, at the left, with the time and cost of each, and the same views: `Everything`,
  `Commands`, `Problems`, `Permissions`, and `Cost & time`. A field finds text in all of them. The
  whole session, its system prompt, and its tool definitions are the first rows. An agent is a row
  that can be entered.
- **`Details`** says in words what the step was.
- **`Sent to the model`** lists the system prompt, the tools, and each message of the request, with
  what the request before it did not have marked as new.
- **`Raw request`** is the exact JSON body, shown only when its hash is the recorded one. Otherwise it
  says why there is none.
- **`Log records`** has the lines of the log behind the step.
- **For a command that a reviewer decided**, what the reviewer was sent is there in both forms.
- **Each can be copied.** Like `/inspect` it shows what was committed when it opened, and has a button
  that reads again.

## Settings

`⌘,` opens a window of its own, with a field that finds a setting on any page. A change applies at
once, and one that waits for the next session says so.

The pages:

| Page | Holds | For one project |
|---|---|---|
| General | What opens at the start, login, the menu bar, what `Return` does during a turn, whether work is folded, tips, the shortcut of the quick window, the version with [what is new](#what-is-new) in it, updates, and the `servo` link | No |
| Appearance | Theme, how solid the window is, text size, the side of the file tree, workspace icons and colors, color behind changed lines, and how Markdown files open | No |
| Notifications | Which events tell the owner, what a notification shows, and approving from one | No |
| Voice | On or off, toggle or hold, language, and the installed model | No |
| Models | The model and effort of new sessions, the backup, the one for titles and summaries, and compaction | Yes, without the backup |
| Providers | Each provider with its state, address, key, and models, and adding one | No |
| [GitHub](#github) | Signing in and out, and which workspaces' repositories Servo can see | No |
| Permissions | The mode, what `Auto` checks with and whether it skips commands that only read, the rules for commands and files, the sandbox, and the network | Only stricter, without the mode's reviewer |
| Budgets | What was spent, and the limits on cost, tokens, requests, and turns | Only lower |
| Agents | [The owner's agents](#agents), and how many run and how deep | On the workspace's page |
| Skills | The owner's skills, and those of plugins with their name | On the workspace's page |
| Plugins | Each plugin with whether it is on, those that are off last | No |
| MCP servers | The owner's servers, each with its state, tools, and sign-in | On the workspace's page |
| Storage | [What sessions take](#storage), the limits, and trimming | No |
| One for each workspace | Its name, icon, color, folder, trust, whether new sessions get a worktree, and the project's own agents, skills, and MCP servers | It is one |

**The workspaces stand below the pages**, under their own heading, each with its icon and color. The settings button of a
workspace in the sidebar opens the window there. The page also links to what the project sets for itself on the pages
that allow it, and `Remove from Servo` hides the workspace with its
sessions until one is started there. It deletes nothing.

- **What the terminal shares is Servo's config**, read and written with `config.*` of [`servo
  rpc`](rpc.md#about-servo). What only the app knows, such as its theme and the file tree's side, is
  in its own preferences.
- **A project can have defaults of its own**. A menu at the top of a page that allows it chooses
  `All workspaces`, which is the owner's config, or one project, which is its `.servo.json`. The page says that this file is
  for everyone who works on the project. A value that differs is marked, with a button that removes it from the
  file.
- **What the owner has and what a project brings are never in one list.** The pages for agents, skills, and MCP servers show the
  owner's. A project's are on its workspace's page, which says that they are for everyone who works on it.
- **Providers are the owner's alone**, since a project could otherwise [send a key
  elsewhere](config.md). The same goes for the reviewer and for turning plugins on or off.
- **On a page that a project can only make stricter**, the looser choices cannot be pressed.
- **A project has to be trusted first**, and stays trusted when [the app writes its file](rpc.md#about-servo). An
  MCP server that the owner adds here is approved by that.
- **A value that a flag, a variable, or a project's file decides** says so and cannot be changed here.
- **A key is typed into a secure field**, goes to the keychain, and is never shown again.
- **An MCP server is added step by step**: its name, whether it runs on the web or on this Mac, its address or command, and
  how it signs in. Servo connects and shows what the server offers before anything is saved.

### GitHub

Signed out, the page says what signing in is for and has `Sign in…`, with the code and `Copy and open GitHub` as on the
first start. Signed in, it has:

- **The account, with `Sign out`**, and that Servo can read pull requests and issues and change nothing. When Servo uses the login of
  `gh`, it says so, and has `Sign in…` in place of `Sign out`.
- **The repository of each trusted workspace** that has one on GitHub, and whether its pull requests are shown. A private one that Servo
  cannot see has `Choose…`, which opens the page on GitHub where the owner picks repositories. It says that an owner of an
  organization may have to agree there. The app looks again when its window is in front.

### Agents

The page lists the owner's [definitions](subagents.md#definition-files), and each workspace's page those of its project.

- **`New agent` asks for** a name, when to use it, the model, whether it can change files (`Yes`, `In a worktree`, or `No`), a cost
  to stop at, and its instructions. It becomes `~/.servo/agents/<name>.md`, which the terminal uses too, or from a
  workspace's page the same file under the project's `.servo/agents/`.
- **Agents can be changed and deleted here**, and [fields that the page does not show](rpc.md#about-agents) stay in the
  file. A project's can be only while the project is trusted.

### Storage

For [the limits on what sessions take](storage.md):

- **The page opens with the total** against the limit, and how much of it is restore points, full command output, job logs,
  conversations, and the rest.
- **It sets `limit`, `session_limit`, and `trim_after_days`**, and says how many sessions the next trim is about and how much it frees.
  `Free up now…` lists what goes and what is lost with it, before it removes anything.
- **The largest sessions are listed**, each with `Trim…` and a choice between `Trim when unused` and `Always keep`, which is
  `keep`.
- **What the limit does not cover is apart**: worktrees, which Servo never removes to save space, the speech model, and
  Servo's logs.

### What is new

`/changelog`, a search, and the settings open a window with every version up to the one in use, the newest first,
and [its entries](surfaces.md) by headline under what is new, changed, and fixed. A breaking change is marked. A search
goes through every version. After an update `What's new` stands beside `Settings` in the sidebar until it was opened. Nothing opens
by itself.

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
- **The answers are in the notification's `Options` menu**, where macOS puts more than one. A question shows its
  choices there with `Something else…`, which opens a field in the notification, as `Reply…` does.
- **An answer that comes too late**, because the question was answered elsewhere or the turn was
  stopped, changes nothing, and the app says so.

### The menu bar and the quick window

- **The menu bar item** shows how many sessions need the owner, and a mark while any works. Its menu
  lists those sessions, and opens one with a click. It can be turned off.
- **It is the cog of Servo's logo**: plain when nothing works, with a dot while a session does, and with
  a number when sessions need the owner. The menu has `Needs you`, with what each session asks, then `Working`, then
  `New session`, `Quick window`, `Open Servo`, `Settings…`, and `Quit Servo`.
- **A shortcut that works in every app** opens a small window. The owner chooses it the first time,
  because every likely default belongs to macOS, VoiceOver, or another app.
- **The quick window always says where a line will go**: a new session in the folder used last, or a
  session picked from the list that `Down` opens. `Return` sends and closes it, and `⌘Return`
  also opens the session. When something is in the way, such as a folder that is not trusted or no
  model, it stays open with the text and says what to do. A session that waits for an approval
  offers `Open` there, and cannot be approved from it.
- **The list has the sessions that need the owner or work**, then a new session in each workspace or in
  `Chats`. The shortcut is recorded in the quick window itself, which the menu opens before there is one. A shortcut that
  macOS uses is refused with the reason, and the settings can change it later.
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

The app sends nothing anywhere but to the update address and, once the owner signs in, to GitHub, which then learns which
repositories they ask about. It has no analytics and no crash
reporting. A crash leaves a report on the Mac, and a menu item shows it.

## The release after the first

| Feature | What it adds |
|---|---|
| Widgets (`S727`) | The sessions that need the owner, and what is working, in three sizes. A tap opens one. macOS lets a widget refresh every 15 minutes or so, so it says when it was last right |
| Shortcuts, Spotlight, Siri (`S728`) | Start a session, send a message, ask what is running, and stop one, as actions for Shortcuts. Titles in Spotlight, never what was said. Speaking to Siri is offered where macOS supports it |
| Finder and other apps (`S729`) | `New Servo session here` on a folder, a share extension for text, links, and pictures, a Service for selected text, and files that can be dragged out of `Changes` |
| [Canvases](canvases.md) (`F68`, `F164`, `F165`) | Pages that the model makes, a [browser](browser.md) that it drives, and panels from plugins, as tabs of the panel |
| Later | The terminal's themes, changing shortcuts, and vim editing. macOS can already reassign any menu command |

A widget and a share extension run in Apple's sandbox. They read a small file that the app keeps up
to date in a folder the two share, with titles, states, and times and nothing from a conversation,
and act only by opening the app.

## Failure modes

| What happens | What the app does |
|---|---|
| `servo rpc` ends or does not answer for 10 seconds | Starts it again up to 3 times in a minute, then says so with a button. Sessions go on. The field keeps its text, and sending waits |
| No network | The turn retries and fails as in the terminal, and the conversation says so. Everything stored can still be read |
| A project's folder is gone | Its sessions can be read. A message to one says which folder is missing |
| A file is too large to show, is no text, or is gone | Says which, in place of its text. A picture is shown |
| Lines were attached and the file changed since | They are sent as they were seen, and marked as out of date |
| GitHub does not answer, or the sign-in ended | Shows no pull requests, and the page for GitHub says which, with `Sign in…` |
| The microphone was refused, or another Servo uses it | Says which, and opens the place in System Settings |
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
| A file of 1 MB opened in `Files`, or the tree's next folder | p95 at most 100 ms |
| `⌘K` to its field taking keys | The next frame |
| Processor use with nothing working | At most 0.1% |

The list of blocks is AppKit's table with one row for each block, which draws its own text with TextKit 2.
SwiftUI's lists guess the height of rows they have not drawn, so a reply that grows makes them jump, and in a
prototype SwiftUI inside each row was several times too slow to scroll. Rows are measured away from the main thread
before the table has them, only those near the window keep their text laid out, and a reply that grows lays out the
paragraph that changed.

## Testing

| Area | Cases |
|---|---|
| Sidebar | Each grouping, order, and filter; the card for a session in each state, with the keyboard, over a menu, and for one that is deleted while it shows; two choices in one filter; each part of `Show`; no session, then the first one; pinned; a closed group with a session that needs the owner; a workspace without sessions; a renamed one seen by a second window; a worktree under its repository |
| New session | Each kind of target; lines attached first; a chat, its folder gone after it is deleted; a chat made a project, with and without Git, into a folder that exists, with a `.servo.json` that the chat wrote, and stopped halfway |
| Files | 100,000 files; an ignored, a denied, and a binary one; a link that leads out; a file that changes while it is open; lines attached, then changed |
| Inspector | Each view and form; a hash that does not match; an entered agent; a compaction; 10,000 steps |
| Voice | Toggle and hold; refused; the download declined and interrupted; used by a terminal |
| Settings | Each page against `servo config`; an agent made, renamed, and deleted, for the owner and for a project, trusted and not; one with fields the page does not show, and a name that exists; a value for one project and back, with the project still trusted; one that a flag decides; no key in a log |
| Window | Each part of the way in the toolbar, whole and cut; back and forward over agents, the inspector, and a deleted session; a session open in two windows and in the terminal; quitting with work going, each choice; restored after a restart |
| Conversation | Every kind of block, and an unknown one; 10,000 messages; staying at the end and staying put; select across blocks; find in older ones; a reply of 1 MB |
| Field | Send, steer, queue, take back, recall; every slash command and each `ui.*` call; drop and paste of each kind; a denied path; input methods for Chinese and Japanese |
| Cost, undo, and side questions | A model without a price; a budget set, raised, and reached; a restore point whose files changed since; a restore while a turn runs; a side question during a turn, hidden and shown again |
| Forks | Files the same, changed, and not known; a source that runs a turn; brought over twice and taken back; a file that does not fit; a fork whose source was deleted |
| Archive, export, delete | The open session; one that runs; undone in time and too late; shown and brought back; each form, with and without thinking; a session with agents, with the only copy of some work, and one that is kept |
| Storage and what is new | Each limit; a trim that is confirmed and one that is not; a kept session; a version without entries of one kind; a search without a result; the first start after an update |
| Being asked | Each kind; a command of 10,000 characters; hidden characters; answered elsewhere; typing on when a card appears; a click in the first 500 ms; two cards at once; text that arrives above a card; the whole way by keyboard, and with VoiceOver; an answer typed in the field |
| Notifications | Each row; a command that just fits and one that just does not, on macOS 26 and 27; previews hidden; locked; too late; a second question for the same session; a session in front; permission denied |
| Quick window | From a full-screen app; no shortcut chosen; one that macOS uses; a new session and an old one; an untrusted folder; a session that waits for an approval |
| First start | No provider, no folder, both; GitHub signed in, left out, cancelled, with a code that ran out, and with a repository that Servo cannot see; a new project; only a chat; a key from the shell, a pasted one, a wrong one; setup closed halfway; from the disk image |
| Carrying Servo | No other `servo`, an older one, a newer one; the link; a login shell that hangs, prints, or fails |
| Release | Both processors; a notarized app opened on a Mac that never saw it; an update from the version before; an update with a wrong signature is refused |
| Access | Everything by keyboard; VoiceOver; larger text; more contrast; reduced motion; light and dark |

Unit tests run the recorded sessions of [`servo rpc`](rpc.md#testing) through the app's own types.
What the app does with sessions runs against a real `servo rpc` with a scripted model, without a window, on Linux
(`task mac:sessions`). What it draws is drawn into a picture on a Mac (`task mac:test`). These checks run in CI only
when the app or the protocol changes, within the 10 minute cap.

## Decisions

| Decision | Why |
|---|---|
| Native, for macOS first | The owner's choice. The integrations are the reason for an app |
| The first release is setup, the sidebar, and working sessions | The owner's choice. Something small is in use early, and each later part is a release |
| The app is in this repository, in `app/` | The owner's choice. The protocol and the app that speaks it change together |
| Each block draws its own text | SwiftUI inside the rows missed the scrolling target in a prototype |
| A short, sandboxed command can be approved from a notification, once | The owner's choice. It is offered only when all of it is in view, and macOS makes sure that the owner is there |
| Sessions are grouped by workspace | The owner's choice, after the Copilot app. Other groupings are one menu away |
| Full parity, voice and the inspector included, before the app is complete | The owner's choice. Nothing has to be looked up in a terminal |
| The file tree is there before a session starts | The owner's choice. Other apps show it only afterwards, when the question is already asked |
| Signing in to GitHub is a step the owner can leave out, and needs no `gh` | The owner's choice. Not everybody has `gh`, or uses GitHub |
| The sign-in to GitHub can only read | The owner's choice. A login that shows an icon should not be able to write |
| Providers are global, and a project's defaults are in its `.servo.json` | The owner's choice. A key belongs to a person, and a project's defaults to everyone who works on it |
| A card has a fixed place and is slow to press | New output would otherwise move a button under the pointer |
| The keyboard reaches a card only on purpose | Typing goes on when a card appears |
| No default for the global shortcut | `⌃⌥Space` and its like are taken by VoiceOver and by switching keyboards |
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
