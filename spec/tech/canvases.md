---
type: Technical Spec
title: Canvases
description: "The planned canvases beside the conversation: pages the model makes and panels from plugins, the locked frame both run in, what a page may send and to whom, notes on a page, MCP Apps, and the contract for a plugin's own panel."
tags: [spec, tech, desktop, web, plugins, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Canvases

**Status**: Approved by the owner on 2026-12-24, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F68`, `F165`) · **Decisions**: [ADR-0085](../adr/0085-pages-and-panels-share-one-locked-frame.md), [ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)

Some things are easier to see than to read: a chart, three layouts to choose from, a table that can be
sorted, a pull request with its checks. A canvas shows them beside the conversation, and lets the
owner point at them.

| Kind | Made by | Where | Built |
|---|---|---|---|
| **Page** | The model, as an HTML file | Mac app, web interface | First (`F68`) |
| **[Browser](browser.md)** | A website or a dev server | Mac app | Second (`F164`) |
| **Panel** | An MCP server or a plugin | Mac app, web interface | Third (`F165`) |

This document has pages, panels, and what all three share. The browser has [its own](browser.md), and is
a part of the Mac app.

The owner chose the three kinds and their order, that a page's messages wait at the field, that each
site is asked about, that a panel's calls follow the permission rules, and what a plugin's own panel
can do.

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

- **In the Mac app** each is a tab of [the panel](mac-app.md#the-window), beside `Changes` and
  `Agents`. A tab can be moved to a window of its own.
- **In the [Linux app](linux-app.md#canvases)** they are as in the Mac app, each in a view of its
  own with a proxy.
- **In the web interface** they are in the same place on a wide screen, and a screen of their own on a
  phone, opened from the conversation.
- **In the terminal** the conversation says `Page: Costs`. `/canvas` lists them, and opens the one
  that is picked in the Mac app when that runs, else in the web interface. When neither is there, it
  says how to get one.
- **The conversation has a line for each**, where it was shown. A click opens it. This is a
  [block](rpc.md#the-conversation-as-blocks) of a new kind, `canvas`.
- **A canvas never takes the keyboard**, and never comes to the front over another that the owner has
  open: its tab gets a mark. The first one of a session opens the panel. Once the owner has closed the
  panel, it stays closed.
- **What Servo says is outside the canvas**: its title, who made it, the sites it wants, and every
  question. A page can draw something that looks like a question of Servo's, but never where those
  appear.
- **They come back with the session**, in the order they had. One that has not been in view for 5
  minutes is unloaded, and loads again when it is shown.
- **The app's shortcuts work** while a canvas has the keyboard.

## Pages

### The `canvas` command

It is one line in the model's prompt. A plugin of its own, `canvas`, provides it, and without that
plugin there are no canvases.

```text
canvas show <file> [--name N] [--title T] [--site HOST]...   show an HTML file, or replace the one of that name
canvas ls [--json]                                           name, kind, title, and whether it is in view
canvas read <name>                                           its text as it is now, its errors, and its last state
canvas close <name>
```

- **A page is one HTML file.** Pictures, styles, and scripts that its HTML names by a relative path
  are put into it, when they are in the same folder or below it. All of it together is at most 10 MB.
- **Servo keeps a copy**, so the page stays as it was shown when the file changes or goes. `show` with
  the same name replaces it in place, and the owner can go back through the last 10.
- **Every file is read by the rules for [attachments](terminal-attachments.md)**, since the command
  runs outside the sandbox: a path that a command may not read is refused here too. The owner's
  [`permissions.files`](permissions.md#file-rules) hold as well, for the page and for each file that
  is put into it: `deny` refuses, and `ask` asks before anything is read, once for all of them.
  Servo checks this itself, so it holds without a sandbox too.
- **It answers when the page has been drawn**, not when it was sent, or after 5 seconds:

  ```
  $ canvas show costs.html --title Costs
  Shown as "costs" in the Mac app.
  From the page: error in line 41: rows is not defined
  $ canvas show costs.html
  Saved as "costs". Nothing is open that can show it, so the owner has not seen it.
  ```

  The second is not a failure. The page is saved before anything else happens, and is there when an
  app opens the session. An interrupted `show` leaves it saved.
- **`read` says what the owner sees**: the visible text, up to 8,000 tokens with a line that says when
  it was cut, the errors, what the page saved, and its last 100 log lines. When the page is not open
  anywhere, it gives the text of the file and says so.
- **Everything that comes from a page is marked as the page's**, its errors and saved state included,
  and is redacted. An error is at most 200 characters.
- **`ls`** has pages and panels, and browser tabs too, for which `read` points to `browser read`. With
  `--json` each has `name`, `kind`, `title`, `version`, `in_view`, and `sites`.
- **Exit codes**: `0` done, also when nobody saw it or the page has errors, `1` failed or refused, `2`
  used wrongly.
- **These only touch the session**, so [`manual`](permissions.md) and `auto` do not decide about them.
  A site for a page is asked about in every mode.
- **Agents do not have the command** in the first version. The session shows what they made.

### What a page can say

A page gets one small object from Servo:

```js
servo.attach("Option B", { layout: "b", columns: 3 });  // wait at the owner's message field
servo.save({ sort: "cost" });                           // keep this for the next time it is shown
servo.saved;                                            // what was kept, or null
```

- **What a page attaches waits above the message field**, as a file does, with the page's name on it.
  It can be removed. It goes with the owner's next message or steer from that surface. **A page starts
  no turn and sends the model nothing.** The model can look at it with `read`, as at any file.
- **A click shows all of it, and from then on it cannot change.** What the page attaches under the
  same label afterwards comes beside it. Until then it replaces the older one.
- **A script can press its own buttons**, so an attachment proves nothing about the owner. The model
  gets it after the owner's text, in a block of its own that names the page and says that it is not
  the owner's, with anything in it that looks like the end of the block escaped.
- **It belongs to the draft**, in the surface where it was made: it is kept with it through a change
  of session or a crash, and another surface does not see it.
- **Limits**: 64 KB each, 8 waiting for each canvas.
- **What a page saves** is at most 1 MB. When it has changed since the model last had a message, the
  owner's next one carries a fixed line that says so, and none of the content.

### Notes

`Annotate`, or `⇧⌘M`, turns the pointer into a marker. The owner clicks something on the canvas, drags
over an area, or draws on it, and types what should change. The browser has this. The other kinds of
canvas are to get it when they are built.

- **An annotation waits above the message field** like an attachment, with a number that is also on
  the page. At most 20 go with one message, and they can go without a word more.
- **The owner's words are the message**: what they typed, and then each annotation as `1. #export-csv:
  Make this the main button`. The name after `#` is made from what the page calls it.
- **What the page says goes beside them**, as an [`outside.message`](protocols.md#event-schema) from
  `browser`: for each annotation the page's address, the element's role, its text, a selector, and up to
  2 KB of its HTML. Only an area and a drawing have a picture, with
  [secret fields covered](browser.md#pictures-for-the-model).
- **`#` in the message field lists what is on the open page** before pull requests and issues, and names
  it without a note. So does `Mention in message`.
- **While the marker is on**, the page gets no clicks. The app shows a picture of it and draws the page
  itself out of sight, because a page's own view would lie over whatever the app shows. Scrolling goes to the
  page.
- **The numbers are drawn in the page**, where its scripts cannot look into them, so they scroll with it
  and come back when it is loaded again. They are gone once the turn is over and the owner clears them, or
  when it did not finish.

## The frame

Every page and panel runs in a frame that is closed by default. The page can hold the owner's code,
and whatever it can send, it can give away.

| Layer | Mac app | Web interface |
|---|---|---|
| A separate origin, with no access to Servo, its storage, or another canvas | An own address, `servo-canvas://<id>/`, and a store that is thrown away | A frame with `sandbox="allow-scripts"` |
| A content policy that allows only what is in the page | Sent as a header | Written as the first thing in the page, with `frame-src 'self'` around it |
| No way to connect directly to another computer (WebRTC) | Removed before any script runs, in every frame | Removed from the page |
| Everything that is left goes to a proxy that refuses it | Yes | Not possible |

The policy is `default-src 'none'`, with the page's own scripts and styles, and pictures and fonts
that are in it. There is no camera, microphone, location, clipboard, download, dialog, or new
window.

- **A link shows its whole address and opens only after a yes**, in the owner's own browser, for pages
  and panels alike. A script can press a link, and an address can carry something away.
- **Each canvas talks to Servo through a channel of its own** (a `MessagePort` that is handed over
  once), so one cannot speak for another.
- **In the web interface the frame's file is locked by itself**: `/frame` is sent with `sandbox
  allow-scripts` as a header, so it has no part in Servo's address even when it is opened alone. It
  takes its content once, and only from the page around it.

**This was tried on 2026-12-24**: with 28 ways of reaching a server in Chromium 151 and WebKit 26.5,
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
each and are likely open in the web interface as well. Both have to be tried before the first
release.

### Sites

**A page reaches no site until the owner allows it.** That covers a library from a CDN, a font, and
live data.

- **What a page is kept from is listed under it**, with a button for each site: `Wants
  cdn.jsdelivr.net`. `Allow` says what it means, that the page can send there whatever it holds, and
  loads the page again.
- **With `--site` the model asks ahead**, and the question comes as a
  [card](mac-app.md#being-asked), or as the usual question in the terminal, with `No` and `Yes, for
  this page` for each site. The shell's clock stands still for it. `canvas show` then says which
  were allowed, and shows the page either way. While nobody is there, it follows
  [`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached), and a plain `servo
  run` refuses.
- **Only the owner's answer or the user's own config can allow a site.** No rule about commands, no
  hook, and no reviewer can.
- **A yes is for one site and one page**, by its name, for as long as the session exists. It is kept
  in the session's log. It stays when the model replaces the page. A fork starts without it.
- **A site is a whole host name**, with `https`. A server on this computer is asked about like any
  other, by its port. Servo's own port is always refused.
- **In config**, `canvas.sites` settles it for every page: `{"cdn.jsdelivr.net": "allow",
  "*.evil.example": "deny"}`. A project can deny, and not allow. The map is about loading only, and
  holds for [the browser's own pages](browser.md#what-a-page-may-load) as well.
- **In the Mac app** the proxy lets through exactly these. A name that leads to a private address is
  refused, unless it was that address that was allowed.

## Panels

A panel is a page that comes from code: it can load data, and its buttons can do something. It runs
in the same frame. There are two ways to make one, and **one language for both**: messages of [MCP
Apps](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx),
the open standard for this. A plugin's own panel has everything of it, and
[more](#a-plugins-own-panel).

### From an MCP server

The `mcp` plugin says in its handshake that Servo can show such pages (`io.modelcontextprotocol/ui`,
version `2026-01-26`), when the `canvas` plugin is there. A tool gives its ordinary answer either
way, so a session that is open only in a terminal loses nothing: its conversation says that there is
a panel.

- **A tool that has a page opens it when the model calls the tool.** The model gets the tool's
  ordinary answer, as today. A second call of the same tool uses the same tab, with the earlier ones
  behind it.
- **Tools that are only for the page** are left out of the command's help and refused to the model.
  Tools that are only for the model are refused to the page.

| The page asks | Servo |
|---|---|
| `tools/call` | Decides it [as if the model had called it](#what-a-button-may-do), and gives the answer to the page only |
| `resources/read` | Answers from the same server, and from no other |
| `ui/message` | Puts it at the message field, as `servo.attach` does. It starts no turn |
| `ui/update-model-context` | Keeps it, as `servo.save` does |
| `ui/open-link` | Shows the address, and opens it in the owner's browser after a yes |
| `ui/request-display-mode` | Answers with what it has: `inline` is not offered in this version |
| `notifications/message` | Keeps the last 100 lines for `canvas read` |
| Camera, microphone, location, clipboard, sampling, downloads | Refuses |

- **Sites** that a panel declares are one question, the first time: `Figma's panel wants to reach
  api.figma.com and 2 more`. What it did not declare is closed, as the standard demands. The answer is
  kept for that server and asked again when the list grows.
- **A project's server** needs [the approval it needs today](mcp.md) before any of this.

### What a button may do

A panel can press its own buttons, so a call from it is worth no more than one from the model.

- **The same rules, answers, and mode decide it**, under the same name: `mcp-github
  merge_pull_request`. What is allowed runs, what is denied does not, and the rest asks. The
  question says that the panel asks, and not the model. The hooks for commands run as well.
- **In `auto`** the reviewer decides, and is told that it was a panel. An answer for the session
  that the owner gave to a panel's question holds for the model as well, and the question says so.
- **While nobody is there** it follows `session.on_ask_detached`, and the panel is told that it waits.
- **It is in the session's log**, and the conversation shows it as a line, folded with others.
- **A panel has 4 calls running at once**, and 60 in a minute without a click on it. What is over that
  waits.

### A plugin's own panel

A plugin adds one through the SDK. Its page comes with the plugin.

```rust
pub struct CanvasSpec {
    pub id: String,             // "board"; its name for the model is "<plugin>-board"
    pub title: String,
    pub description: String,    // one line, for the owner's list
    pub entry: CanvasFiles,     // the page and its files, inside the plugin
    pub powers: Vec<CanvasPower>, // Events, Data, Sessions
    pub sites: Vec<String>,     // asked about, as for any panel
}

#[async_trait]
pub trait Canvas: Send + Sync {
    fn spec(&self) -> CanvasSpec;
    /// The page asked for something. No permission question comes before this.
    async fn call(&self, cx: &CanvasContext, name: &str, args: Value) -> Result<Value, CanvasError>;
}

impl Registry {
    pub fn canvas(&mut self, canvas: Arc<dyn Canvas>);
}
```

`CanvasContext` has the session's ID and folder, what the plugin keeps, a way to push a message to
the page, a signal for when the panel is closed, and, once the owner allowed it, `SessionActions`.
The page has these in addition to the standard's messages:

| Message | What it does |
|---|---|
| `servo/call` with `name`, `args` | Runs the plugin's `call`. **Nobody is asked**, because the plugin is code that the owner installed and that could do it anyway |
| `servo/push` | Comes from the plugin |
| `servo/events` with `from?` | The [blocks](rpc.md#the-conversation-as-blocks) of the session as they change, and its state and cost. Redacted, as for any surface. Needs `Events` |
| `servo/data.get`, `.set`, `.delete`, `.list` with `scope` | Values that belong to the plugin, for the `session` or the `project`. JSON, 1 MB each, 50 MB together. Needs `Data` |
| `servo/sessions.list`, `.start`, `.send`, `.stop` | Acts on sessions. Needs `Sessions` |

- **The owner opens one** with `+` in the panel or `/canvas <name>`, and a plugin's command can open
  it for the model.
- **Its page runs only scripts that came with the plugin.** No script in the page's text, and none
  made from a string. A panel shows text from anywhere, such as a commit message, and with
  `servo/call` a script hidden in it would have the plugin's rights.
- **`Sessions` is asked about once for each plugin**: `Board wants to start, message, and stop
  sessions`. The answer is in the user's config. Without it these calls fail, and the rest works.
  - A session that it starts gets the stricter of the owner's default mode and this session's, with
    this session's `ask` and `deny` entries, and is marked in the list as started by the panel. At
    most 5 of a plugin's run at a time.
  - It can message only a session whose mode is no looser than that of its own.
  - A message that it sends starts a turn. The conversation and the model see it as from the panel,
    not from the owner.
  - It cannot answer a question, change a mode, or reach a session that is not in the same project.
- **The model does not see a panel's buttons.** What it should be able to do is a command of the
  plugin, as everything else is. `canvas read` gives it the text.
- **[External plugins](protocols.md#external-plugin-protocol)** (`F53`, deferred) get the same, with
  `canvas.call` and `canvas.push` in their protocol, once they exist. Their approval then covers it.

## How it fits together

```
page <-- messages --> app or web page <-- session connection --> canvas plugin <--> mcp or another plugin
```

- **The page speaks only to the surface around it**, which passes on what is on the lists above and
  drops the rest. A message is at most 1 MB, and 100 each second.
- **The canvas plugin decides**, in the session's host, so both surfaces behave the same. It holds the
  pages and the sites. What waits at the field belongs to the surface.
- **Every kind of panel is a `Canvas`** to it, the pages of MCP servers included: the `mcp` plugin
  hands one over with the page, and answers `tools/call` and `resources/read` through the same
  `call`.
- **Files**: `<session>/plugins/canvas/`, which [no command can write](plugin-system.md) under the
  sandbox. 100 MB for each session, where the oldest versions of a page go first. What a plugin keeps
  for a project is in `~/.servo/canvas/`, by the project's root, and the sandbox denies reading it.
- **A fork has no canvases**, as it has no other plugin state. **Deleting** a session deletes its own.

### Between a session and a surface

These are new calls of the [session connection](protocols.md#session-connection), and `servo rpc`
passes them on.

| Call | From | Holds | Answer |
|---|---|---|---|
| `present`, and `sessions.open` and `sessions.present` of `servo rpc` | Surface | `canvases?`: which of `page`, `panel`, and `browser` it can show | As today |
| `canvas.list` | Surface | none | For each: `name`, `kind`, `title`, `version`, `sites` with `allowed`, `wanted`, or `denied` |
| `canvas.get` | Surface | `name`, `version?` | `html` or `files`, `allow` (sites), `saved` |
| `canvas.message` | Both | `name`, `message`: one of the standard's or of `servo/*` | What the message asks for |
| `canvas.site` | Surface | `name`, `site`, `allow` | `{}` |
| `canvas.close`, `canvas.open` | Surface | `name` | `{}` |
| `canvas.draw` | Host | `name`, `version`, `front` | `state` (`drawn`, `failed`, or `closed`), `errors` |
| `canvas.text` | Host | `name` | `text`, `cut` |
| `canvas.changed` | Host | `name`, and what changed | None |

- **The surface that last had the session in view** is asked first. When it does not answer in 5
  seconds, the call has failed.
- **A session that no surface shows can still reach one.** An app that shows canvases keeps a locked
  file with the kinds it can show in `~/.servo/run/`, as long as it runs. A session that finds one
  sets `wants` in its row of `sessions.watch`, with a kind and a name, and the app opens it as a
  preview. Without such a file, nothing is waited for.

| Where | Addition |
|---|---|
| `parts` in `send` and `steer`, and in `user.message` | A list of `{kind, canvas, label, data?, words?, target?, attachment_id?}`, where `kind` is `page` or `note`. Only `words` are the owner's. `target` has `role`, `text`, `selector`, and `html` |
| Events | `canvas.shown` with `name`, `kind`, `title`, and `version`, and `canvas.closed` with `name`. `permission.remembered` gains the kind `site`, with the page's name |
| [Blocks](rpc.md#the-conversation-as-blocks) | `canvas`, with what `canvas.shown` has |
| SDK, for plugins | `Canvas`, `CanvasSpec`, `CanvasContext`, `Registry::canvas`, and `SessionActions`: list, start, send, and stop, each marked with the plugin |
| SDK, from the host | `SurfaceLink`: which surfaces can show a kind, calling one, and what one sends. `ask_site(site, for, choices)`, a question of the new kind `site`. `decide(argv, origin)`, the permission check for a command that a panel wants to run. `CanvasStore::open(page, canvas)`, for the `mcp` plugin |
| [Web interface](web.md#security) | One more file over HTTP, `/frame`, the same for everyone |
| Sandbox | `~/.servo/canvas` can be neither read nor written |
| Config | `canvas.sites`, and `canvas.panels.<name>` with `{"sites": {...}, "sessions": "allow"}`. Core writes the owner's answer there, as it does for a command that is always allowed. A new narrowing check, `DenyOnly`, lets a project deny and nothing else |

## Failure modes

| What happens | What is seen |
|---|---|
| A page has an error | The model gets the first 5 in the answer of `show`, and all in `read`. The owner sees a mark on the tab |
| A page hangs or uses too much | After 10 seconds without an answer, or over 1 GB, it is unloaded, with a button that loads it again. The app goes on |
| The file is too large, not HTML, or names a file it may not, also one that `permissions.files` guards | `show` fails and names it. Nothing is replaced |
| Two surfaces show the same canvas | Each has its own copy of the page. What is saved is shared, and the later one wins |
| The owner sends while a page is attaching | What is there goes, and what comes later waits for the next message |
| An MCP server ends while its panel is open | The panel stays as it is, says so, and its calls fail until the server is back |
| A page of an MCP server speaks a newer version | Servo answers with its own, as the standard asks. One that does not answer within 10 seconds is shown as failed, with the tool's text |
| A plugin's `call` fails or takes over 60 seconds | The page gets the error. It can be tried again |

## Performance targets

None of these is measured yet.

| Metric | Target | Measured by |
|---|---|---|
| `canvas show` of a 200 KB page to its answer, with the app open | p95 at most 500 ms | End-to-end test |
| A tab brought to the front, loaded before | p95 at most 100 ms | Interface test |
| Memory of a page that is not in view for 5 minutes | None | Interface test |
| A panel's call to its plugin and back, on top of the call itself | p95 at most 10 ms | Criterion bench |

## Testing

| Area | Cases |
|---|---|
| Frame | A link that a script presses; `/frame` opened alone and sent a page by another site; one canvas that speaks to another; the 28 ways above and name lookups, each from the page, an inner frame, a worker, and a page that writes itself anew, in the Mac app and in three browsers. A new way out fails the build, and the ones that are known are listed in the test |
| Pages | Shown, replaced, gone back, closed; with and without a surface; an error; a relative picture, one from outside the folder, a link that leads out, and one that a rule guards; 10 MB and more; a session resumed, forked, and deleted |
| Attaching | From a click and from a script; removed, replaced before and after the owner looked, the 9th; kept through a change of session and a crash; with a message, a steer, and a queued one; how the model sees it for each provider API; hidden and direction characters |
| Notes | On an element, an area, and selected text; on a page, a panel, and the browser; a page that lies about its element; by keyboard and with VoiceOver |
| Sites | Asked, allowed, denied, by `--site`, by config, by a project's config; a redirect to another site; a name that leads to a private address; Servo's own port; after the page is replaced; headless |
| MCP Apps | The standard's own example servers; each message of the table, before the handshake too; tools for only one side; a call in each mode, denied, and with nobody there; more sites than before; a server that ends |
| Plugin panels | A session started from one in `manual` with an owner's mode of `all`, and a message to a looser one; each power, and each without having asked for it; script in the data that is shown; a session in another project; a message to a running session; the 6th session; both scopes of data at their limits |
| Surfaces | The panel closed by the owner; the front tab kept; two surfaces at once; a phone; a page that imitates a question; an app that runs without having the session open; none that runs |

## Decisions

| Decision | Why |
|---|---|
| Three kinds: pages, a browser, and panels, in the order pages, browser, panels | The owner's choice. Pages need the shared parts, the browser is the most useful for coding, and panels come when the frame has proven itself |
| A page is a file, and needs no program behind it | Elsewhere even a chart needs a program with all of the owner's rights |
| What a page says waits at the field, like a file | The owner's choice. It can neither spend money nor speak as the owner |
| It cannot change once the owner has looked | Otherwise a page could show one thing and send another |
| Each site is asked about | The owner's choice, in place of libraries that come with Servo |
| Panels speak MCP Apps, and a plugin's own panel has more | The owner's choice of an own format beside the standard. One set of messages that grows is less to keep stable than two |
| A panel's tool calls follow the permission rules | The owner's choice. A page that clicks by itself gains nothing |
| A plugin's own calls are not asked about | The owner's choice. Scripts from anywhere else are kept out of such a page for that reason |
| `show` answers when the page is drawn | A model that is told "opened" goes on as if it had been seen |
| Notes on any canvas | The owner likes to point and have it attached. The words are the owner's and the rest is not |
| No buttons for the model | Commands are how the model does everything |

## Out of scope

- **Panels inside the conversation** (`inline`), and floating over other apps.
- **Showing Markdown, PDFs, and spreadsheets** as canvases.
- **Sharing a page** with someone else. It can be saved as a file.
- **A gallery of panels**, and installing one from a link.
- **The parts of MCP Apps that are still a draft**, such as downloads and sampling.
