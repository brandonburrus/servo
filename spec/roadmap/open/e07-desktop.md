---
type: Roadmap
title: "E7 Desktop App: open"
description: "Unfinished features and slices of the Desktop App epic."
tags: [spec, roadmap]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# E7 — Desktop App: open

**Index**: [Roadmap](../../ROADMAP.md) · **Delivered**: [e07-desktop.md](../delivered/e07-desktop.md)

- [ ] **F66 — Mac app** (M14) (P3) (after `F157`, `F139`, `F125`, `F75`, `F95`) ([ADR-0082](../../adr/0082-native-mac-app-over-servo-rpc.md), [ADR-0150](../../adr/0150-the-mac-app-is-a-tauri-app.md), [spec](../../tech/mac-app.md))
  - [x] **S967** — Show every session by workspace, start or open one, and hold a conversation in it: steering, queueing, stopping, permissions, sandbox reruns, and questions, over `servo rpc` alone and through its end ([what comes first](../../tech/mac-app.md#what-comes-first)).
  - [ ] **S182** — Drive Servo from a Mac app through `servo rpc`, linking no crate of Servo's, carrying a `servo` of its own version, and leading from a folder to a first session on the first start.
  - [ ] **S183** — Open a session that a terminal has open, and the other way around, with both able to type and to answer.
  - [ ] **S722** — Show every session in a sidebar, with those that need the owner first, then those pinned, then grouped by workspace or by status, with filters and the pull request of each branch, in windows and tabs, where closing one stops nothing.
  - [ ] **S723** — Show and drive the whole conversation: steering, waiting messages, slash commands, completion, search, buttons that help after a failed turn, questions with their choices on a card, and approvals that show the rule they would save and that no stray key can answer.
  - [x] **S188** — Attach files by drop and paste, name them with `@` and issues with `#`, and show pictures ([what comes first](../../tech/mac-app.md#what-comes-first)).
  - [x] **S323** — Show changes beside a tree of the files, in the panel or the whole window, with hunks, colors, and one or two columns, comment on lines or attach them, and undo ([what comes first](../../tech/mac-app.md#what-comes-first)).
  - [x] **S1017** — Run every slash command from the message field, with a list that completes them, their pages, forms, and questions as dialogs, and shell commands with `!` ([what comes first](../../tech/mac-app.md#what-comes-first)).
  - [x] **S1026** — Use the app's page in WebKit in CI, with real clicks and keys against a real `servo rpc`, and measure on each screen that lines are level and buttons can be clicked ([how it is tested](../../tech/mac-app.md#testing)).
  - [x] **S1014** — Show the tree of agents in the panel, open an agent's conversation, message it, and stop it, and show the background jobs behind a button, with what each prints and a way to stop it ([what comes first](../../tech/mac-app.md#what-comes-first)).
  - [x] **S1021** — Read all that a command printed in a dialog, and find text in it and in the whole conversation, older blocks included ([what comes first](../../tech/mac-app.md#what-comes-first)).
  - [x] **S1022** — Pin, rename, archive with a way back, export, and delete a session from the sidebar, group, sort, and filter the list, and show a card about a session beside its row ([what comes first](../../tech/mac-app.md#what-comes-first)).
  - [x] **S870** — Show a workspace's files in a tree and read one, also before a session starts, and attach lines of a file or a change. Switch and make branches, and work in a new worktree ([what comes first](../../tech/mac-app.md#what-comes-first)).
  - [x] **S871** — Give a workspace a name, an icon, and a color, start a new project, start chats that belong to none, and make a chat a project ([what comes first](../../tech/mac-app.md#what-comes-first)).
  - [x] **S872** — Find sessions, what was said in them, files, commands, and settings from one field with a shortcut ([what comes first](../../tech/mac-app.md#what-comes-first)).
  - [ ] **S873** — Dictate into the message field with the voice plugin.
  - [ ] **S874** — Change every setting of Servo and of the app in a settings window, with one page for each workspace that holds all about it: its look, what its `.servo.json` sets, and the project's own agents, skills, and MCP servers.
  - [ ] **S883** — Offer signing in to GitHub as a step of the first start that can be left out, show the pull requests of each branch with it, and hide them without it.
  - [x] **S976** — Open several terminals for each session in the panel, which go on while others are in view, and attach their output, with nothing of them seen by Servo otherwise ([ADR-0136](../../adr/0136-terminals-in-the-mac-app-are-the-owners.md)).
  - [ ] **S978** — Show the repository's pull requests in the panel, and one with its checks, reviews, comments, and files. Hand a failed check or a comment to the session, and start a session from one.
  - [x] **S1067** — Create a session's pull request with one click, as a draft or with Auto-Merge and its options, change its reviewers, labels, and text, see why a check failed, and read its artifacts ([ADR-0166](../../adr/0166-the-app-changes-pull-requests-for-the-owner.md)).
  - [x] **S979** — Show all sessions, or those of one workspace, on a page with a search, filters, and groups, and act on several at once. Hide the terminal's sessions until the owner asks for them.
  - [x] **S980** — Add, look at, update, and remove Agent Plugins and MCP servers in the settings, with everything that config has for a server.
  - [ ] **S881** — Show what a session cost and the budget it has, side questions, and the backup model at work. Fork with a choice of files, bring a fork's changes over, and show what storage takes and what is new.
  - [ ] **S879** — Draw GitHub's Markdown with `mermaid` diagrams in replies and in files, which open formatted or as source.
  - [ ] **S724** — Notify the owner with actions, where a command that is shown whole and stays in the sandbox can be approved once.
  - [x] **S725** — Show who needs the owner in the menu bar, and start or steer a session from a small window with a shortcut ([how it works](../../tech/mac-app.md#the-menu-bar-and-the-quick-window)).
  - [ ] **S726** — Release the app signed and notarized with each version, signed in CI after the owner approves, and update it.
  - [ ] **S948** — Draw every shortcut in menus, hints, settings, and the quick window with Apple's symbols in Apple's order (`⌘K`, `⇧⌘Z`, `⌥⌘Esc`), never `Cmd+K`.
  - [x] **S1124** — Say over the message field what waits for the owner elsewhere, one thing at a time with a button, as the [attention line](../../tech/mac-app.md#the-attention-line) of the terminal does. The owner approved the mock on 2027-01-01. ([model](../../../app/page/test/attention.test.ts), [window](../../../app/page/e2e/attention.test.ts), [calls](../../../cli/src/rpc/tests/attention.rs))
  - [x] **S1144** — Give every screen the look that the owner approved on 2027-01-01, dark and light, with nothing see-through ([how it looks](../../tech/mac-app.md#how-it-looks-and-moves), [ADR-0183](../../adr/0183-nothing-in-the-mac-app-is-see-through.md), [test](../../../app/page/e2e/look.test.ts)).
  - [x] **S1147** — After the owner used the new look: parts of the panel come and go as tabs with a `+`, what the panel shows is read ahead, its tabs keep still while it is dragged, the app starts with an empty window and the logo, and a workspace has one button for new sessions ([the panel](../../tech/mac-app.md#the-panel), [the sidebar](../../tech/mac-app.md#the-sidebar), [test](../../../app/page/e2e/tabs.test.ts)).
  - [x] **S1150** — Give each thing that needs the owner its own card in [the sidebar](../../tech/mac-app.md#the-sidebar): questions, plans, permissions, warnings, and errors, with only a title, and three at most before a line counts the rest. The owner picked the mock on 2027-01-01. ([model](../../../app/page/test/calls.test.ts), [window](../../../app/page/e2e/conversation.test.ts), [screens](../../../app/page/e2e/screens.test.ts))
  - [x] **S1158** — Show what a session calls the owner for with the icon and color of its card everywhere: in the search, all sessions, the card beside a row, the attention line, the menu bar, the quick window, and notifications ([the signs](../../tech/mac-app.md#the-sidebar)). The owner approved the pictures on 2027-01-01. ([model](../../../app/page/test/notices.test.ts), [screens](../../../app/page/e2e/screens.test.ts))
  - [x] **S1152** — Show people on a pull request with their picture from GitHub, and keep its tabs still when another one is chosen ([pictures](../../tech/github.md#pictures-of-people), [model](../../../app/page/test/faces.test.ts), [window](../../../app/page/e2e/screens-pulls.test.ts)).
  - [x] **S1151** — Show what goes on now in one line that stays while its words change, and give each step of finished work a row that opens in place ([what it does](../../tech/mac-app.md#what-comes-first), [pace](../../../app/page/test/transcript.test.ts), [look](../../../app/page/e2e/look.test.ts)).
  - [x] **S1148** — Say in the finished work which files changed and by how many lines, and open each to its diff. The owner approved the mock on 2027-01-01 ([what it does](../../tech/mac-app.md#what-comes-first), [per command](../../../plugins/checkpoints/src/changes/tests.rs), [model](../../../app/page/test/command-edits.test.ts), [look](../../../app/page/e2e/look.test.ts)).
  - [x] **S1161** — Create the pull request and turn on Auto-Merge from the branch menu, and make a pull request a draft, open, or closed on its page ([the branch menu](../../tech/mac-app.md#the-branch-menu), [ADR-0188](../../adr/0188-the-app-closes-and-reopens-pull-requests.md), [window](../../../app/page/e2e/screens-pulls.test.ts)).
  - [x] **S1162** — Show links to pull requests in a conversation as their state and number, as rows when alone, and with a card on hover. The owner picked this look from four on 2027-01-01 ([what it does](../../tech/mac-app.md#markdown), [words](../../../app/page/test/pull-links.test.ts), [window](../../../app/page/e2e/screens-pulls.test.ts)).
- [ ] **F158 — Mac integrations** (M14) (P3) (after `F66`, `F67`) ([spec](../../tech/mac-app.md#the-release-after-the-first))
  - [ ] **S727** — Show sessions in macOS widgets.
  - [ ] **S728** — Offer actions to Shortcuts and Siri, and session titles to Spotlight. macOS lists an action of an app without its team's signature and refuses to run it (tried on macOS 26), so the actions come after signing. The titles need no signature.
  - [x] **S729** — Start a session from the Finder or with text that is selected in any app, and drag files out of `Changes` ([how it works](../../tech/mac-app.md#from-other-apps), [ADR-0178](../../adr/0178-two-more-classes-in-the-crate-with-unsafe-code.md)).
  - [ ] **S1120** — Take text, links, and pictures from the Share menu of other apps.
- [ ] **F160 — Linux app** (M18) (P3) (after `F71`, `F163`, `F165`, `F76`) ([ADR-0088](../../adr/0088-the-linux-app-is-electron-and-needs-no-server.md), [spec](../../tech/linux-app.md))
  - [ ] **S730** — Run the web interface's page in an Electron window that starts `servo rpc` by itself, with no port and no sign-in.
  - [ ] **S752** — Notify through the desktop, where a permission can be refused and a session opened.
  - [ ] **S753** — Release a `.deb` for both processors with each version, with Chromium's sandbox working on current Ubuntu.
  - [ ] **S754** — Update the app after the administrator's password, through a small program that takes nothing from the owner's side, and refuse a release whose Electron is no longer maintained.
  - [ ] **S755** — Give each page and panel a view with its own proxy, and prove it with the frame's test.
  - [x] **S814** — Keep a session working after its owner logs out of a system that ends their programs (`KillUserProcesses`), by moving its host to their service manager, and have `servo doctor` say when `loginctl enable-linger` is missing ([spec](../../tech/detached-sessions.md#platform-notes)).
- [ ] **F161 — Windows app** (M21) (P5) (after `F160`, `F41`)
  - [ ] **S731** — Offer the same app on Windows, once Servo runs there.
- [ ] **F68 — Canvases and pages** (M17) (P3) (after `F66`, `F71`) ([ADR-0085](../../adr/0085-pages-and-panels-share-one-locked-frame.md), [spec](../../tech/canvases.md))
  - [ ] **S185** — Run a page in a locked frame in the Mac app and the web interface, and prove in a test that no known way out works beyond those the design names. Built, and [tested](../../../app/page/e2e/canvas.test.ts) in WebKit with about 30 ways. Left is to try them in the window of the Mac app, by hand.
  - [x] **S186** — Show, replace, read, and close a page with `canvas`, answered once it is drawn, and bring it back with its session. ([tests](../../../plugins/canvas/src/command/tests.rs), [app](../../../app/page/e2e/canvas.test.ts))
  - [x] **S1155** — Give a page the look of the app, in [a copy of its own](../../tech/canvases.md#how-a-page-looks). ([tests](../../../plugins/canvas/src/command/tests.rs), [app](../../../app/page/e2e/canvas.test.ts))
  - [x] **S1156** — Draw the [Mermaid diagrams and charts](../../tech/canvases.md#how-a-page-looks) of a page, and keep the drawings. ([tests](../../../app/page/test/canvas-look.test.ts), [app](../../../app/page/e2e/canvas.test.ts))
  - [x] **S1157** — Give a canvas an [icon](../../tech/canvases.md#where-canvases-are), which the owner can change. ([tests](../../../plugins/canvas/src/command/tests.rs), [app](../../../app/page/e2e/canvas.test.ts))
  - [ ] **S741** — Ask the owner about each site a page wants, for that page and session, with entries in config.
  - [ ] **S742** — Put what a page says at the message field as the page's own, and let the owner point at something and add a note.
- [ ] **F164 — Browser canvas** (M17) (P3) (after `F68`, `F166`) ([ADR-0086](../../adr/0086-a-browser-the-model-drives-asks-for-each-site.md), [ADR-0112](../../adr/0112-the-browser-is-a-part-of-the-mac-app.md), [spec](../../tech/browser.md))
  - [x] **S743** — Show in a prototype that Chromium works inside the Tauri app with its sandbox on and sends nothing by itself. [What it showed](../../tech/browser.md#what-the-prototype-showed): it does, and it cannot be kept beside the app. The owner tried it by hand and everything worked.
  - [ ] **S187** — Drive embedded Chromium (CEF) with `browser`: open, read, click, type, wait, console, and network, in a tab of the Mac app that the owner sees and can take over, in the sessions that were started or resumed there. Built and tested on a Mac of GitHub's, with downloads, its settings, and what the owner sees of the model's steps. Left are the [parts that are not built](../../tech/browser.md#not-built-yet), and trying Japanese typing and VoiceOver by hand.
  - [x] **S744** — Open a session's own servers freely and ask about every other site, held by the app and by a proxy, with passwords, files, and scripts left to the owner.
  - [x] **S745** — Give the model [pictures from a command](../../tech/browser.md#pictures-for-the-model), over every provider API, and with them `browser picture`.
  - [ ] **S746** — Ship Chromium inside the app and say when it is old. The daily look for a new stable CEF, with a pull request for it, and the mark for an old one are there ([spec](../../tech/browser.md#delivering-chromium)).
- [ ] **F225 — Computer use (proposed)** (M17) (P4) (after `F164`) ([ADR-0169](../../adr/0169-the-model-uses-the-apps-that-a-session-builds.md), [spec](../../tech/computer-use.md))
  - [ ] **S1071** — Show in a prototype [whether it works](../../tech/computer-use.md#what-a-prototype-has-to-show). Native apps in the sandbox, clicks in the background, and `Esc` do. Left are web pages in the sandbox, permission for chosen apps on macOS 27.3, the Simulator, and what models get right. The owner then settles what is open.
  - [ ] **S1072** — Start an app that was built below the project, contained, or outside the sandbox after the owner's answer for one build, and refuse every other app.
  - [ ] **S1073** — Hold the macOS permissions in a helper that obeys only the Servo app and uses only the process it was given.
  - [ ] **S1074** — Read, click, type, choose from the menu, and take a picture with `computer`, in the background, with small pictures unless `--full` is given, and passwords, file panels, and the questions of macOS left to the owner.
  - [ ] **S1075** — Turn it on for a session with `/computer-use`, mark the window that is in use, stop at once when the owner presses `Esc` twice in any app, and let the owner take over, after an approved mock.
  - [ ] **S1076** — Do the same for an app in the iOS Simulator.
- [ ] **F234 — Automations and workflows in the Mac app** (M17) (P3) (after `F68`, `F100`, `F58`) ([spec](../../tech/mac-app.md#automations)). The owner approved the mocks on 2026-12-31.
  - [x] **S1108** — List, read, try, turn on and off, run, and delete [automations](../../tech/mac-app.md#automations) in the app, with what changed shown before one is on again.
  - [x] **S1109** — List, read, and start [workflows](../../tech/mac-app.md#workflows), and show and change the one that runs.
  - [x] **S1121** — Group agents under their [workflow](../../tech/subagents.md#the-owners-side), with their step, in `/agents` and in the app. ([terminal](../../../plugins/tui/src/agents/tests.rs), [app](../../../app/page/test/automate.test.ts))
  - [x] **S1122** — Make an [automation](../../tech/mac-app.md#automations) with a form, which `automations.create` writes. ([tests](../../../plugins/automations/src/form/tests.rs))
  - [x] **S1123** — Draw the steps of a [workflow](../../tech/mac-app.md#workflows) over their list in the narrow panel, and ask where to save it. ([tests](../../../app/page/e2e/screens-automate.test.ts))
  - [x] **S1131** — After the owner tried a build: a session is called by the [workflow](../../tech/mac-app.md#workflows) it began with, a step at work shows what its agent does, its task and a long question are cards that can be read, and what an early end left out is drawn and not counted. ([app](../../../app/page/test/told.test.ts), [screens](../../../app/page/e2e/screens-automate.test.ts), [title](../../../core/src/title/tests.rs))
  - [ ] **S1110** — Try both on a Mac by hand, in the window of the app.
- [ ] **F165 — Views of MCP servers, and what canvases of plugins lack** (M17) (P3) (after `F68`) ([ADR-0182](../../adr/0182-a-plugin-s-canvas-is-a-page-with-actions.md), [spec](../../tech/canvases.md#views-of-mcp-servers-planned))
  - [ ] **S747** — Show the pages of MCP servers (MCP Apps) in the conversation, and pin them above the message field, with their calls decided by the permission rules.
  - [x] **S748** — Let a [plugin in Rust](../../tech/canvases.md#the-canvas-of-a-plugin) add a canvas through the SDK that calls the plugin, follows the session, and keeps data. ([tests](../../../plugins/canvas/src/command/tests.rs))
  - [x] **S1143** — Let a plugin give the address of a [server of its own](../../tech/canvases.md#a-page-from-the-plugins-own-server) on this computer in place of a page, which then reaches that server and nothing else. ([gate](../../../plugins/canvas/src/gate/tests.rs), [app](../../../app/page/e2e/canvas.test.ts))
  - [x] **S1145** — Run an [extension for Copilot](../../tech/canvases.md#extensions-for-copilot) as a plugin, with its canvases, tools, and slash commands. ([app](../../../app/page/e2e/canvas.test.ts))
  - [ ] **S749** — Let the canvas of a plugin start, message, and stop sessions of its project, once the owner approved that plugin.
- [ ] **F229 — Workspaces (proposed)** (M22) (P5) (after `F66`, `F68`, `F230`). The owner asked for it on 2026-12-31 and put it at the back of the roadmap. A workspace is one chat with a coordinator that hands work to sessions, and an Inbox of what needs the owner. It can work across several projects, where a project is one folder. Nothing is designed yet.
  - [ ] **S1089** — Call what the Mac app names a [workspace](../../tech/mac-app.md#workspaces) today a project, in the app, the web interface, and [`servo rpc`](../../tech/rpc.md#about-workspaces), before anything here is built. The owner chose the word on 2026-12-31: everywhere in Servo a project is one folder, with the worktrees of its repository, as the terminal has it.
  - [ ] **S1090** — Design it, with a mock that the owner approves: what a workspace holds, how projects are added to it and which one a session works in, how the coordinator and its sessions message each other, what it may start and spend unasked, and which surfaces have it.
  - [ ] **S1091** — Let the owner ask a coordinator for work in one chat. It starts sessions, follows them, sums up what came of them, and carries the owner's answers back. Its own words are never the owner's approval (after `S1089`, `S1090`).
  - [ ] **S1092** — Show an Inbox of what needs the owner's attention from the sessions that the coordinator created, and let each item be answered or opened from there (after `S1091`).
  - [ ] **S1093** — Keep the artifacts that a workspace's sessions make, and show them in one place. An artifact is a web bundle (HTML, CSS, and JavaScript) or a basic file: an image, a video, audio, text, or simple Markdown. Settle how a bundle relates to a [page](../../tech/canvases.md#pages), which is one HTML file that belongs to a session, and run it in the same locked frame (after `S1090`).
- [ ] **F222 — Evidence at the end of a task (deferred)**
  - [ ] **S1068** — Parked by the owner on 2026-12-30, who liked the idea. The [mock](https://claude.ai/artifact/MBMRvSo7UbddHbSbo45PC4#evidence) shows it: after the last edit, one line in the terminal and a card in the Mac app say which checks ran since, from Servo's own record of the commands, with the session's screenshots to compare and mark with notes. Servo runs no check and takes no picture itself.
