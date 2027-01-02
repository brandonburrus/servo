---
type: Technical Spec
title: Canvases
description: "The canvases beside the conversation: pages the model makes and those of plugins, the locked frame both run in, the canvas command, what a page may do, the views of MCP servers in the conversation, the sites they may load from, and notes on them."
tags: [spec, tech, desktop, web, plugins, security]
status: draft
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# Canvases

**Status**: Pages with their sites and notes, the canvases of plugins, and the views of MCP servers are built. Attaching and going back to an older version are planned, and marked so · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F68`, `F165`, `F53`) · **Decisions**: [ADR-0085](../adr/0085-pages-and-panels-share-one-locked-frame.md), [ADR-0182](../adr/0182-a-plugin-s-canvas-is-a-page-with-actions.md), [ADR-0190](../adr/0190-the-views-of-mcp-servers-stand-in-the-conversation.md), [ADR-0187](../adr/0187-each-canvas-keeps-its-own-copy-of-the-styles.md), [ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)

Some things are easier to see than to read: a chart, three layouts to choose from, a table that can be
sorted, a board that somebody moves cards on. A canvas shows them beside the conversation.

| Kind | Made by | Where | State |
|---|---|---|---|
| **Page** | The model, as an HTML file | Mac app, web interface | Built (`F68`) |
| **Canvas of a plugin** | A plugin, with a page and actions | Mac app, web interface | Built for [plugins that are programs](plugin-system.md#plugins-that-are-programs) (`F53`) and for built-in ones |
| **[Browser](browser.md)** | A website or a dev server | Mac app | Built (`F164`) |
| **View of an MCP server** | An MCP server | In the conversation of the Mac app and the web interface | Built (`F165`) |

This document has all of them but the browser, which has [its own](browser.md).

## Where canvases are

```
+--------------+--------------------------+------------------------------+
| Needs you    |  Fix the parser          | Changes  Agents  Costs *  +  |
|  Billing     |                          |------------------------------|
| Working      |   conversation           | Costs                  Note  |
|  API     12m |                          |                              |
| Finished     |   [ Page: Costs ]        |   (the page)                 |
|  Docs        |                          |                              |
|              |  [Costs: Option B     x] |                              |
|              |  +--------------------+  |------------------------------|
|              |  | message            |  | Wants api.example.com  Allow |
+--------------+--+--------------------+--+------------------------------+
```

- **Each is a tab of [the side panel](mac-app.md#the-panel)**, beside `Changes` and `Agents`, in the Mac app and the
  web interface alike. The tab in front has a × that closes it. What was in it stays.
- **Each has an icon**, which the model (`--icon`) or its plugin (`icon`) gives it, and otherwise one for its kind. A click on the icon of the tab in
  front, or a right click on any tab of a canvas, opens [the icons that a project can have](mac-app.md). What the owner chooses stays when the page
  is replaced, until they go back to the usual one. It belongs to the canvas in this session.
- **A `+` beside the tabs** lists what can be opened: [the parts of the panel](mac-app.md#the-panel) without a tab, canvases that were closed,
  and those of plugins. It is there when there is something to open.
- **Without any tab, the panel shows the closed ones small**, newest version, in the frame that they always have. Such a page keeps nothing and opens no link. One of a
  plugin has its icon there, since reading its page can start the plugin's server.
- **The conversation has a line for each**, where it was shown, and a click opens it. In the terminal and on other
  surfaces it is a [note](rpc.md#the-conversation-as-blocks), `Canvas: Costs`, and the surface that shows canvases finds the
  name in the `canvas` of the block.
- **A canvas never takes the keyboard**, and never comes to the front over another tab: its own gets a mark. The
  first one of a session opens the panel.
- **What Servo says is outside the frame**: the title, the errors, and the question about a link.
- **Errors only count** in a line below the page. A click lists them, and another opens one with its stack. `Ask to fix`
  puts a sentence into the message field and sends nothing. It is not there for a plugin's page.
- **They come back with the session**, in the order they were first shown. A page starts again with what it kept when the
  session comes into view. The app keeps which were open and which was in front, in `tabs.json`. So after a restart their tabs are there as soon as the owner looks at
  the session, and it is opened for them without a question, as it is for widgets. A session without any is only read.

Planned: a window of its own for a tab, and unloading one that was not in view for 5 minutes.

The terminal shows no canvases and no views, by the owner's choice.

## Pages

### The `canvas` command

The `canvas` plugin provides it, next to `browser`. **A session has it only while an app shows canvases**, so a session in
the terminal alone has neither the command nor its line in the prompt. Only the session that the owner talks to can use it.
An agent cannot.

```text
canvas show <file> [--name N] [--title T] [--icon I] [--plain]
                                            show an HTML file, or replace the page of that name
canvas style [<name>]                       the CSS that each page gets, or the copy that one has
canvas ls [<name>]                          the canvases, or what one of a plugin takes and can do
canvas read <name>                          its text as it is now, its errors, its console, and what it keeps
canvas close <name>
canvas open <name> [flags]                  one of a plugin, or one that was closed
canvas do <name> <action> [flags]           an action of a plugin's canvas
```

- **A page is one HTML file.** Pictures, styles, and scripts that its HTML names by a relative path are put into it, when
  they are in the same folder or below it. Together they are at most 10 MB.
- **Servo keeps a copy**, so the page stays as it was shown when the file changes or goes. `show` with the same name
  replaces it in place once the new one is drawn. The last 10 versions are kept.
- **Every file is read by the rules for [attachments](terminal-attachments.md)**, since the command runs outside the
  sandbox: a path that a command may not read is refused here too, and the owner's
  [`permissions.files`](permissions.md#file-rules) hold for the page and for each file that is put into it.
- **It answers when the page has been drawn**, or after 5 seconds, with the first 5 errors of the page:

  ```
  $ canvas show costs.html --title Costs
  Shown as "costs".
  From the page: ReferenceError: Can't find variable: rows
  $ canvas show costs.html
  Saved as "costs". The user does not have this session in view, so they have not seen it yet.
  ```

  The second is not a failure. The page is saved before anything else happens, and is there when the session comes into view.
- **`read` says what the owner sees**: the visible text, up to 32 KiB, the errors, the last 100 lines of its console,
  what it keeps, and what its plugin gave it. When the page is not in view, it prints the file and says so.
- **Everything that comes from a page is marked as the page's**, and is redacted. An error is at most 200 characters.
- **Exit codes**: `0` done, also when nobody saw it or the page has errors, `1` failed or refused, `2` used wrongly.
- **They only touch the session**, so [`manual`](permissions.md) and `auto` do not decide about them. The exception is
  `do` with an action that is not marked `reads`, which is decided like any command that acts.

### How a page looks

A page that the model shows looks like the app, without any CSS of its own
([ADR-0187](../adr/0187-each-canvas-keeps-its-own-copy-of-the-styles.md)). `plugins/canvas/style/servo.css` has the styles:

- **Plain tags are styled**: text, lists, tables, forms, buttons, `details`, `dialog`, `progress`. A few classes add cards, rows, a grid, tags, notes, and
  small charts of plain elements, and `<i class="icon-check">` is one of 34 icons. There is no script in it. `canvas style --help` lists all of it
  for the model.
- **A page fits a panel as narrow as a phone.** What is wide never makes the page scroll sideways. Code and tables scroll in their own place, and a diagram shrinks
  to at least 70% of its size before it does. The help asks the model for the same in its own layout.
- **All of it is in `@layer servo`**, so any rule of the page wins. Colors are variables that hold for light and dark.
- **Each canvas has its own copy**, made when it is first shown. A page that replaces it uses that copy, and a later version of Servo does not
  change it. The fonts are in it, cut down to western letters, so it does not follow the fonts that the owner chose for the app.
- **`--plain` leaves it out**, for a page that is to look like something else.
- **The page of a plugin gets nothing by itself.** Its author writes the styles beside it, `canvas style > board/servo.css`, and links to them. Pages
  from a server and extensions for Copilot stay as they are.

**Diagrams and charts**: in a page that has these styles, the app draws each `<pre class="mermaid">` as it draws
[those of the conversation](mac-app.md), in a worker of its own, and the page gets a picture that only draws.

- **The colors are those of the canvas's copy**, by name, so one drawing is right in light and in dark.
- **A chart is as wide as its place when it is drawn**, never larger later, and begins with teal and amber.
- **The drawing is kept with the canvas**, so it is there at once the next time, and a later engine draws it no other way. At most 100 for each canvas
  and 4 MB, where the oldest go first.
- **When a script changes the text, it is drawn again.** The one before stays until then.
- **One that cannot be drawn shows its text**, and is an error of the page, with what is wrong in it.
- **`canvas show` answers once they are drawn**, within its 5 seconds.

### What a page can do

Its scripts have one small object from Servo, `servo`:

```js
servo.save({ sort: "cost" });   // keep this for the next time it is shown, at most 1 MB as JSON
servo.saved;                    // what was kept, or null
```

- **What it keeps belongs to the canvas** and not to a version, so it is there after the model replaced the page.
- **A link shows its whole address and opens only after a yes**, in the owner's own browser. A script can press a link,
  and an address can carry something away.
- **It follows light and dark** through `color-scheme`.
- **A page starts no turn and sends the model nothing.** The model can look at it with `read`.

### Attaching, planned

`servo.attach("Option B", { layout: "b" })` is to put something at the owner's message field (`S742`):

- **What a page attaches waits above the message field**, as a file does, with the page's name on it. It can be removed, and
  goes with the owner's next message from that surface.
- **A click shows all of it, and from then on it cannot change.** What the page attaches under the same label afterwards
  comes beside it.
- **A script can press its own buttons**, so an attachment proves nothing about the owner. The model gets it after the
  owner's text, in a block of its own that says that it is the page's.
- **Limits**: 64 KB each, 8 waiting for each canvas.

### Notes

`Annotate`, or `⇧⌘M`, turns the pointer into a marker. The owner clicks something, drags over an area, or draws on it, and
types what should change. Pages in the browser, pages of the model, and those of plugins all have this.

- **An annotation waits above the message field** like an attachment, with a number that is also on
  the page. At most 20 go with one message, and they can go without a word more.
- **The owner's words are the message**: what they typed, and then each annotation as `1. #export-csv:
  Make this the main button`. The name after `#` is made from what the page calls it.
- **What the page says goes beside them**, as an [`outside.message`](protocols.md#event-schema) from
  `browser` or `canvas`: for each annotation the page's address or the canvas's name, the element's role, its text, a
  selector, and up to 2 KB of its HTML. An area and a drawing have the names of what is in them.
- **In the browser they also have a picture**, with [secret fields covered](browser.md#pictures-for-the-model). On a canvas
  they have a selector for the part of the page that they are in, because the app cannot take a picture of a frame, and
  the model can read what the page is made of.
- **`#` in the message field lists what is on the open page** before pull requests and issues, and names
  it without a note. So does `Mention in message`.
- **While the marker is on**, the page gets no clicks, and scrolling goes to it. Of a page in the browser the app shows a
  picture and draws the page itself out of sight, because its own view would lie over whatever the app shows. A canvas is
  seen through what marks it.
- **The script that finds things** is the same for both. In the browser it runs apart from the page's own scripts. In the
  frame of a canvas it cannot, and comes there with the first look, so the app takes what comes back as the page's word: it
  cuts each part to its length and checks each number. The owner's notes never go into the page. The server of a plugin can have a
  policy that keeps the script out, and then its page cannot be marked.
- **The numbers are drawn in the page**, in a part that is closed to its scripts, so they scroll with it
  and come back when it is loaded again. They are gone once the turn is over and the owner clears them, or
  when it did not finish.

## The frame

Every page runs in a frame that reaches nothing, or [only the server of its plugin](#a-page-from-the-plugins-own-server). The page can hold the owner's code, and whatever it can send, it can give
away.

| Layer | Mac app | Web interface |
|---|---|---|
| A separate origin, with no access to Servo, its storage, or another canvas | A frame with `sandbox="allow-scripts"` from an address of its own, `servo-canvas:` | The same frame, from `/frame` |
| A content policy, `default-src 'none'`, that allows only what is in the page | A header | The same header, with `frame-ancestors 'self'` |
| The app's own policy allows it no other frame | `frame-src servo-canvas:` | `frame-src 'self'` |
| No way to connect directly to another computer (WebRTC) | Removed before any script runs, in every frame | Removed from the page |
| Everything that is left goes to a proxy that lets only gates through | Yes, for the whole window, which needs no network | Not possible |

`app/shell/frame-policy.txt` has the policy, and a test holds the two to the same one. The file in the frame is
`app/page/public/frame.html`, which is the same few bytes for whoever asks. There is no camera, microphone, location,
clipboard, download, dialog, worker, or new window.

The preview of HTML in a reply of the app uses the same frame, without data and without a channel for the model's code. With `measures` the frame says once how high its page is, and with `isStill` no script of the page runs.

- **Each page talks to the app through a channel of its own**, a `MessagePort` that is handed over once with the page, so one
  cannot speak for another. The app drops what is not on its list.
- **The frame's file is locked by itself**: the header has `sandbox allow-scripts` too, so it has no part in Servo's address
  even when it is opened alone. It takes its content once, and only from the page around it.
- **Scripts run from `blob:` addresses** that the frame makes of them. So an error names its line, which WebKit hides for a
  script in the page's text.
- **The page of a plugin runs only scripts that came with it.** None in what a script puts into the page, and no handler in an
  attribute. Such a page shows text from anywhere, such as a commit message, and with the plugin's actions a script hidden
  in it would have the plugin's rights.

**The design was tried on 2026-12-24**: with 28 ways of reaching a server in Chromium 151 and WebKit 26.5,
of which 26 and 25 worked without the frame, and with 13 of them in the web view of macOS 26.6, of
which 11 did. With the frame:

| Way out | Mac app | Web interface |
|---|---|---|
| Loading, sending, sockets, forms, leaving the page, new windows | Closed | Closed |
| Direct connections (WebRTC) | Closed | Closed from the page and from a frame inside it. **Open** from one that is hidden in a closed shadow root |
| Connecting ahead of time (`preconnect`, and in WebKit a click on a link) | Ends at the proxy. A connection to a port of this computer still happens, and 0 bytes were sent on it | **Open** in WebKit, for the name of a server |

So in the web interface a page that is made to steal can still get something out, because no browser
lets a site turn those two off. Servo removes inner frames as they appear, which closed every way
but the hidden one. The Mac app is the one to use for a page that is not trusted. Firefox was not
tried, and nor were name lookups ahead of time (`dns-prefetch`), which carry a few dozen characters
each and are likely open in the web interface as well.

[A test](../../app/page/e2e/canvas.test.ts) runs a page with 30 ways out in the real app's page in WebKit, and a
server that hears of none of them. Left is the same inside the Mac app's own window (`S185`), which no test can open yet.

### Sites

**A page reaches no site until the owner allows it.** That covers a library from a CDN, a font, and live data.

- **What a page is kept from is listed under it**, each site with what it is wanted for and a button, `Allow`. The list
  says that the page can also send there whatever is on it. After a yes the page is loaded again. An address that is not on
  a site, such as one with `http:`, stays an error of the page.
- **With `--site` the model asks ahead**, and the question comes as a [card](mac-app.md#being-asked), with `No` and
  `Yes, for this page` for each site. The shell's clock stands still for it. `canvas show` then says which were allowed,
  and shows the page either way. While nobody is there, it follows
  [`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached), and a plain `servo run` refuses.
- **Only the owner's answer or the user's own config can allow a site.** No rule about commands, no hook, no mode, and no
  reviewer can.
- **A yes is for one site and one page**, by its name, for as long as the session exists. It is kept beside the page, and
  the log has it. It stays when the model replaces the page, so whatever is shown under that name later can use it, also
  when a script in the session showed it. A fork has no canvases, and so no such yes.
- **A site is a whole host name**, with `https` and `wss` on the usual port. An address in numbers, another port, a name for
  all below it, and a server on this computer cannot be allowed for a page. A page has at most 20.
- **In config**, `experimental.canvas.sites` settles it for every page: `{"cdn.jsdelivr.net": "allow", "*.evil.example": "deny"}`.
  A denial wins, also over a yes from before. An allowed `*.name` is dropped when something below it is denied, because the
  policy of a page cannot leave one out. A project can deny, and not allow.
- **The frame's policy names the sites**, and nothing else is open. Scripts, styles, fonts, pictures, media, and connections
  may come from them, and no frame. The frame of a page without sites stays closed, and so does that of a page of a plugin.
- **In the Mac app** the window's proxy lets through only what some page may load. A name that leads to a private address is
  refused.

## The canvas of a plugin

A plugin brings a page and what can be done with it. It is a tab like any other, and its page runs in the same frame.

```ts
const board = createCanvas<{ team?: string }>({
  name: "board",
  icon: "list-checks",                   // of its tab
  about: "The team's tasks by state",
  page: "./board",                       // a folder with an index.html, or an HTML file
  input: { type: "object", properties: { team: { type: "string" } } },
  open: ({ team }) => tasksOf(team),     // what the page gets as servo.data
  actions: {
    move: { about: "Move a task", input: { ... }, run: async ({ id, to }, { canvas }) => canvas.update(await moved(id, to)) },
    list: { about: "List the tasks", reads: true, run: () => tasks },
  },
});
await joinSession({ about: "The board", canvases: [board] });
```

- **Three can open it**: the owner with the `+`, the model with `canvas open board --team web`, and the plugin with
  `session.canvas.open`. What it is opened with has to fit `input`. Opened again, it gets new data in the same tab.
- **Its page has more of `servo`**: `servo.data` and `servo.onData(listener)` for what the plugin gave it, and
  `servo.call(action, input)`, which runs an action and answers with what it returned.
- **The model has the same actions**, as `canvas do board move --id 3 --to done`. `canvas ls board` lists them with their
  flags, which come from `input` as for a [tool](plugin-system.md#plugins-that-are-programs).
- **A call from the page is not asked about.** The plugin is code that the owner started, and it could do the same without a
  page. **A call from the model is**, unless the action `reads`.
- **The page is read when the program starts**, so a file that a command writes later is not what runs. `/reload` reads it
  again. What a page names has to be in its folder.
- **An action that needs a yes each time** asks for it itself, with `session.ui.confirm`.
- **Limits**: 60 seconds for `open` and for an action, 10 MB for the page.
- **The model's command is one line in the prompt** however many canvases there are. `canvas ls` has the line on each.

### A page from the plugin's own server

A page with live data is easiest to write as a small web server, and one that exists already may not have to change at all. So a canvas can
leave out `page` and say where it is from `open`:

```ts
const board = createCanvas({
  name: "board",
  about: "The pipeline",
  open: async () => ({ url: `http://127.0.0.1:${(await started()).port}/`, title: "Pipeline" }),
  close: () => stopped(),                // its tab was closed
});
```

- **The app shows it from an address of Servo's**, where a gate in the session's process (`plugins/canvas/src/gate.rs`) passes each request on
  to that server: pages, `fetch`, event streams, and web sockets
  ([ADR-0184](../adr/0184-the-page-of-a-plugin-s-server-comes-through-a-gate.md)). The address has to be `http`, with a port, and lead to
  this computer.
- **The page reaches that server and nothing else.** The gate gives it a policy with only its own address, beside one that the server has.
  It is in a frame inside of another, `live.html`, which comes with a policy that names this one port (`app/shell/live-policy.txt`), so the
  page cannot leave for anything else either. The Mac app's proxy lets through the gates of its canvases alone. A library from a CDN has
  to come from the plugin's server, and what was kept out is listed as an error.
- **The gate answers only the page.** It wants its own name in `Host` and its own origin in what a page sends, and refuses what another site
  in the owner's browser starts, because the plugin's server takes every request for one of its own page. Cookies are not passed on.
- **It has no `servo`.** A small script that the gate puts in front of the page tells the app its errors, its text for `canvas read`, and its
  links to other sites, which are shown before they open. Where the server's own policy forbids that script, only those are missing.
- **It comes back.** When the program or the session was started again, `open` is called with what it was opened with last, and the page is loaded
  from the new server.
- **On another computer** the web interface says that the canvas can be shown only where Servo runs.

### Extensions for Copilot

A folder with an `extension.mjs` is a plugin too, so `servo --plugin .github/extensions/board` runs an extension for GitHub Copilot as it is. Its
`import` of `@github/copilot-sdk/extension` leads to `copilot.js` in the SDK, which makes its canvases, tools, and slash commands those of a
plugin of Servo. It needs Node.

- **Names** become lower-case letters, digits, and hyphens, such as `get-count` for `getCount`. Its handlers get them as they were.
- **There is one of each canvas**, so its `instanceId` is always its `id`.
- **Of the session** it has `send`, `sendAndWait`, `log`, `ui.confirm`, `ui.select`, `ui.input`, and the events for a message, and for the start and the
  end of a turn. All else fails with a line that names it. Its hooks are not called, and a warning says so.

A plugin in Rust implements `Canvas` (`spec`, `page`, `open`, `act`, `closed`) and hands it to the `CanvasLink` of its `HostContext` with
`offer`. The messages to a program are in the [protocol](protocols.md#external-plugin-protocol).

## Views of MCP servers

A tool of an MCP server can bring a page ([MCP
Apps](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx), version `2026-01-26`). The Mac app and the
web interface show it in the conversation, where the tool was called ([ADR-0190](../adr/0190-the-views-of-mcp-servers-stand-in-the-conversation.md)).
The `mcp` plugin keeps it (`plugins/mcp/src/views.rs`), and it is no canvas: it has no tab, and the model has no command for it.

- **The plugin says in its handshake** that Servo can show such pages (`io.modelcontextprotocol/ui`), while an app that shows canvases is there. A
  tool gives its ordinary answer either way, and a page that the server does not give within 5 seconds costs the model nothing.
- **Above each view is a line of Servo's**: the view's name, its server, a pin, and a button for the whole window when the view says that it can use
  it. The view is as high as it says, up to 2,000 points.
- **Called again, a tool has a new view**, and the older one folds to a line that opens it again.
- **The model is told** after the answer that the user sees it as a view, on standard error.
- **Tools that are only for the page** (`visibility: ["app"]`) are left out of the command's help and refused to the model. Tools that are only for
  the model are refused to the page.
- **Only the session that the owner talks to shows views.** What an agent was shown is a line in its conversation.
- **A project's server** needs [the approval it needs today](mcp.md) before any of this.

### Pinned views

- **A pinned view stands above the message field**, and only a line with a pin is left in the conversation. Several have tabs. It is at most 36% of the
  window's height, where it scrolls, and it can be minimized to its header. It is minimized by itself while Servo asks something.
- **A pin is for a tool, in this session.** Called again, the new view takes the place of the old one once it is drawn.
- **The model is told of a pin and of its end** with the next request, so it can keep the view up to date. That starts no turn.

### What a view can ask

| The page asks | Servo |
|---|---|
| `tools/call` | Decides it [as if the model had called it](#what-a-button-may-do), and gives the answer to the page only |
| `resources/read` | Answers from the same server, and from no other |
| `ui/message` | Puts its text into the message field, at most once in 2 seconds. It starts no turn |
| `ui/update-model-context` | Sends the last one with the owner's next message, as [text from elsewhere](protocols.md#event-schema) with the server's name |
| `ui/open-link`, or a click on a link | Shows the whole address, and opens it in the owner's browser after a yes |
| `ui/request-display-mode` | Gives it the whole window, or takes it back, when the owner went into it with a press or Tab. Never a window of its own |
| Camera, microphone, location, clipboard, sampling, downloads, frames inside | Refuses |

It gets what its tool was called with and the whole answer, the app's colors, sizes, and fonts under the standard's names, and word of a change of
theme, width, or mode. `ui/resource-teardown` is sent when it folds, is pinned, or is unpinned, and its frame stays 400 milliseconds for it. It is not
sent when the owner leaves the session.

**A view does not get the keyboard by itself**, since it would get what the owner types for the message field. It goes back to where it was after 60
milliseconds, and a view that takes it a fourth time is stopped.

### Sites of a view

- **The sites that a view declares** (`connectDomains`, `resourceDomains`) are one question of the app's, before anything of it is loaded. What it
  did not declare is closed.
- **A site is a host name with `https` or `wss`**, or all names below one (`https://*.example.com`). One on this computer or in its network is
  dropped, and so is what is over 20 in each list. Frames (`frameDomains`) and another base address are never allowed.
- **A yes is kept for the server as it is configured**, in `mcp/view-sites.json` of Servo's home, where no command can write. It covers the sites that
  were shown, so one more is a new question. **A no** holds for the session, and the view is shown without them.
- **The frame's policy names them.** The app and `servo web` make it from the frame's address, `view.html?connect=…&resources=…`, and refuse whatever
  is not spelled as a site. In the Mac app the proxy lets a tunnel through to these alone, and never to a private address that a name leads to.

### What a button may do

A view can press its own buttons, so a call from it is worth no more than one from the model.

- **The same rules, answers, and mode decide it**, as a line like `mcp-errors resolve --json '{"id":"ERR-214"}'`. The question says that the view asks,
  and not the model. The hooks for commands run as well.
- **In `auto`** the reviewer decides, and is told that it was a page that the server shows.
- **While nobody is there** it follows `session.on_ask_detached`.
- **A call that may change something is in the log**, and the conversation shows it as a line. One that the server tags as read-only is not, because a view can
  refresh itself every few seconds.
- **A call goes on when the app leaves**, so the log has what came of it.
- **A view has 4 calls running at once**, and 60 in a minute. Its arguments are at most 100 KB. Of reads it has 16 at once, and 240 in a minute.

### What is kept

Each view's page, arguments, and answer are in `<session>/plugins/mcp/views/`, so it comes back with its session without a call to the server. It is at most
10 MB for a page, 20 MB for a view, and 100 MB for a session, where the oldest go first. A fork has the conversation and not these, so its older views
did not load.

**A session that is only looked at is not started for its views.** They are lines until the owner presses one, and the pinned ones are folded. A view
never opens a session that has closed.

| Call | From | Holds | Answer |
|---|---|---|---|
| `mcp_view.list` | Surface | none | `pinned`: for each `id`, `server`, `tool`, `title` |
| `mcp_view.get` | Surface | `id` | `html`, `arguments`, `result`, `tool`, `prefers_border?`, `sites?` with `connect`, `resources`, and `is_allowed?`, which is absent until the owner said |
| `mcp_view.sites` | Surface | `id`, `is_allowed` | `{}` |
| `mcp_view.call` | Surface | `id`, `tool`, `arguments` | `result`, the server's whole answer |
| `mcp_view.read` | Surface | `id`, `uri` | `result` |
| `mcp_view.pin` | Surface | `id`, `is_pinned` | `{}` |
| `mcp_view.changed` | Host | The pinned views | None |

In the log a view is an event of the plugin `mcp` of the kind `view`, `shown` or `called`, and a [block](rpc.md#the-conversation-as-blocks) of the kind
`note` has it as `mcp_view`. A question that a view caused has its `title` and `server` in `view`. An app
of 0.36.0 shows canvases and no views, and would not name the view that asks, so the connection is version 10 with them.

## How it fits together

```
page <-- messages --> app or web page <-- session connection --> canvas plugin <--> another plugin
```

- **The page speaks only to the surface around it**, which passes on what is on the lists above and drops the rest.
- **The canvas plugin decides**, in the session's host, so both surfaces behave the same. It holds the pages, and other plugins
  offer it theirs.
- **Files**: `<session>/plugins/canvas/`, which [no command can write](plugin-system.md) under the sandbox. 100 MB for each
  session, where the oldest versions of a page go first.
- **A fork has no canvases**, as it has no other plugin state. **Deleting** a session deletes its own.

### Between a session and a surface

These are calls of the [session connection](protocols.md#session-connection), in `protocol/src/connection/canvas.rs`, and
`servo rpc` passes them on.

| Call | From | Holds | Answer |
|---|---|---|---|
| `sessions.open` and the start of a session | Surface | `canvases`: whether it can show them | As without |
| `canvas.offer` | Surface | `is_withdrawn?` | `{}` |
| `canvas.list` | Surface | none | For each: `name`, `kind` (`page` or `plugin`), `title`, `icon?`, `has_own_icon`, `about?`, `version`, `versions`, `is_open`, `sites?` |
| `canvas.get` | Surface | `name`, `version?` | `version`, `html`, `styles?`, `drawings`, `saved?`, `data?`, `sites?` that it may load from |
| `canvas.allow` | Surface | `name`, `site` | `{}`. The owner lets the page load from it |
| `canvas.keep` | Surface | `name`, `saved` | `{}` |
| `canvas.keep_drawing` | Surface | `name`, `text`, `svg` | `{}` |
| `canvas.set_icon` | Surface | `name`, `icon?` | `{}` |
| `canvas.call` | Surface | `name`, `action`, `input` | `result` |
| `canvas.open`, `canvas.close` | Surface | `name` | `{}`. `canvas.open` answers once the page is drawn |
| `canvas.draw` | Host | `name`, `version` | `is_shown`, `errors`, `wants?`, the sites that it was kept from |
| `canvas.look` | Host | `name` | `text`, `errors`, `log`, `wants?` |
| `canvas.changed`, `canvas.data` | Host | The list, or the new `data` of one | None |

- **The surface that came last** is asked first, and the first that has the session in view answers. One that takes longer
  than 5 seconds has not shown it.
- **In the log** a canvas that was shown is an event of the plugin, `shown` with `name`, `title`, and `version`, and a site that it may load from is `site` with `name` and `site`. A
  [block](rpc.md#the-conversation-as-blocks) of the kind `note` has the same as `canvas`.

The question about a site is a [grant](protocols.md) of the kind `page_site`, with `page` and `site`. Planned with attaching is `parts` in `send` and `steer`.

A session that no surface shows cannot reach one. An app that shows canvases is to keep a locked file with the kinds it can
show in `~/.servo/run/`, as long as it runs, and a session that finds one is to set `wants` in its row of `sessions.watch`. The
[browser](browser.md#which-sessions-have-it) works like that already.

## Failure modes

| What happens | What is seen |
|---|---|
| A page has an error | The model gets the first 5 in the answer of `show`, and all in `read`. The owner sees how many there are below the page |
| A page is not drawn within 4.5 seconds | It is shown as it is, and the command goes on |
| The file is too large, not HTML, or names a file it may not, also one that `permissions.files` guards | `show` fails and names it. Nothing is replaced |
| A page keeps more than 1 MB | It is not kept, and the errors say so |
| A page wants something from a site that it may not reach | The list under it has the site, and `show` and `read` name it. It is not among the errors |
| The config denies a site that the owner wants to allow | The app says so, and the page stays as it is |
| Two surfaces show the same canvas | Each has its own copy of the page. What is saved is shared, and the later one wins |
| A plugin fails, ends, or takes over 60 seconds | The page's call is rejected with the reason, and the model's command fails with it. It can be tried again |
| The plugin of a canvas is not there when the session is resumed | The canvas is left out of the list |
| The owner closes one while Servo still opens it | It stays closed |
| A session whose canvases come back needs an answer before it opens | The tabs go away again, and come once it is open |
| A view does not begin within 10 seconds, or leaves for another page | One line with `Try again`. The answer of its tool stays |
| What was kept of a view is gone | The same line |
| The server of a view has ended | It is started again for the next call, as for the model |

Planned: a page that hangs or uses over 1 GB is unloaded, with a button that loads it again.

## Performance targets

None of these is measured yet.

| Metric | Target | Measured by |
|---|---|---|
| `canvas show` of a 200 KB page to its answer, with the app open | p95 at most 500 ms | End-to-end test |
| A tab brought to the front, loaded before | p95 at most 100 ms | Interface test |
| Memory of a page that is not in view for 5 minutes | None | Interface test |
| A call of a plugin's page and back, on top of the call itself | p95 at most 10 ms | Criterion bench |

## Testing

| Area | Where |
|---|---|
| Command, store, and bundle | `plugins/canvas/src/`: shown, replaced, closed, with and without a surface, a relative file, one from outside the folder, one that is guarded, the limits |
| A plugin's canvas | `cli/src/outside/tests.rs`, and with a real program, page, and app in `app/page/e2e/canvas.test.ts` |
| Styles, diagrams, and icons | `plugins/canvas/src/command/tests.rs`, `app/page/test/canvas-look.test.ts`, which also holds the help to what is there, and in the app in `app/page/e2e/canvas.test.ts` |
| Frame | The ways out in `app/page/e2e/canvas.test.ts`, text with a script in a plugin's data, and the policy of both surfaces in `app/page/test/canvases.test.ts` |
| Views of MCP servers | `plugins/mcp/src/views/tests.rs`, `app/page/test/mcp-views.test.ts`, and with a real server, page, and app in `app/page/e2e/mcp-views.test.ts`, the ways out included |
| What the owner sees | `app/page/e2e/screens-panel.test.ts`, and that each click answers at once in `app/page/e2e/feedback.test.ts` |
| Sites | `plugins/canvas/src/sites.rs` and `command/tests.rs`, the policy in `app/shell/src/canvases.rs` and `plugins/web/src/server/tests.rs`, the list in `app/page/test/canvases.test.ts`, and the question, the answer, and the page loaded again in `app/page/e2e/canvas.test.ts` |
| Notes | `app/page/test/marks.test.ts` and `canvases.test.ts`, and a click, a note, and the message, also on the page of a plugin's server, in `app/page/e2e/canvas.test.ts` |
| Planned | Attaching, with its slice |

## Decisions

| Decision | Why |
|---|---|
| Pages first, then the browser, then what plugins bring | The owner's choice |
| A page is a file, and needs no program behind it | Elsewhere even a chart needs a program with all of the owner's rights |
| Canvases are tabs of their own, with a `+` to open one | The owner's choice, after a mock with one tab for all |
| The views of MCP servers stand in the conversation | The owner's choice. They belong to the call that they came with |
| Sites of a view are asked about by the app, and not as a grant of the session | Nothing but the app loads them, and the view waits for nothing else |
| What a page says waits at the field, like a file | The owner's choice. It can neither spend money nor speak as the owner |
| Each site is asked about | The owner's choice, in place of libraries that come with Servo |
| A plugin's canvas has actions for its page and for the model | One thing to write, as in the Copilot SDK. The model presses no buttons: commands are how it does everything |
| What a plugin's page calls is not asked about | The owner's choice. Scripts from anywhere else are kept out of such a page for that reason |
| The command is there only while an app is | A session in the terminal pays nothing for it in its prompt |
| `show` answers when the page is drawn | A model that is told "opened" goes on as if it had been seen |
| Notes on any canvas | The owner likes to point and have it attached. The words are the owner's and the rest is not |

## Out of scope

- **Floating over other apps.**
- **Showing Markdown, PDFs, and spreadsheets** as canvases.
- **Sharing a page** with someone else. It can be saved as a file.
- **A gallery of canvases**, and installing one from a link.
- **The parts of MCP Apps that are still a draft**, such as downloads and sampling, and its picture in picture.
