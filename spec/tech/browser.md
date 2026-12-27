---
type: Technical Spec
title: Browser canvas
description: "The planned browser canvas: a part of the Mac app only, embedded Chromium that the model drives with one command, which sites it may open, what stays with the owner, taking over, how requests are held to that, and how Chromium is delivered."
tags: [spec, tech, desktop, browser, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Browser canvas

**Status**: Approved by the owner on 2026-12-24, and that it is a part of the Mac app only on 2026-12-27. Nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F164`, `F166`) · **Decisions**: [ADR-0086](../adr/0086-a-browser-the-model-drives-asks-for-each-site.md), [ADR-0087](../adr/0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md), [ADR-0112](../adr/0112-the-browser-is-a-part-of-the-mac-app.md)

The model changes a web page and cannot see what came of it. With this it opens the page, clicks
through it, reads the errors, and the owner watches, or takes the mouse. It is a [canvas](canvases.md)
like the others: a tab beside the conversation, with [notes](canvases.md#notes).

It is Chromium, drawn as a real view, and it is **a part of the [Mac app](mac-app.md)**: no plugin and no crate of
its own, and nothing for it in the terminal or the [Linux app](linux-app.md). In the terminal the owner can install a
command line browser for the model, such as Vercel's
[agent-browser](https://github.com/vercel-labs/agent-browser). Servo adds nothing for that.

The owner chose the engine, that a session's own servers open freely and other sites ask, what stays
with the owner on any site, the command, and that the web interface shows only what was done.

## What the owner sees

```
+----------------------------------------------------------+
| Changes  Agents  localhost:5173                       +  |
|----------------------------------------------------------|
| <  >  R  localhost:5173/login           Note   Take over |
|----------------------------------------------------------|
|                                                          |
|   (the page)                                             |
|                                                          |
|----------------------------------------------------------|
| Clicked "Sign in"             Blocked: fonts.example.com |
+----------------------------------------------------------+
```

- **The bottom line says what the model did last**, and the place it clicked is marked for a moment.
- **The conversation has the same steps** as commands, folded, in every surface that opens the
  session, as for any command. Only the Mac app has the tab.
- **`+` opens one for the owner.** A tab that the owner opened belongs to the owner: the model cannot
  see it until `Share with Servo` is pressed.
- **An out-of-date Chromium has a mark**, with its age and a button that updates it.

## The `browser` command

One line in the model's prompt, in the [sessions that have it](#which-sessions-have-it).

```text
browser open <address> [--new]        open in this tab, or a new one
browser read [--all] [--find TEXT] [--from REF]
                                      the page as text, with a short name for all that can be used: e1, e2
browser click|hover <ref>             browser select <ref> <option>
browser type <ref> <text> [--clear] [--enter]
browser press <key>                   such as Enter, Escape, Control+A
browser scroll <ref>|up|down
browser wait --text T | --gone T | --address A | --idle [--timeout S]
browser picture [<ref>] [--full]      a picture, for a model that can see
browser console [--errors]            browser network [<id>] [--failed]
browser size <width>x<height>|full    browser back|forward|reload
browser tabs                          browser close [<tab>]
browser eval <script>                 browser upload <ref> <file>...
browser hand-over <why>               let the owner do something, and wait
```

- **Every step answers with what changed**: the address, the title, and what appeared or went away, in
  at most 300 tokens. The model rarely has to read the whole page again.
- **`read` gives the accessibility tree** and not the HTML: roles, names, and states, about what a
  screen reader would say. It is at most 4,000 tokens unless `--all` is given, and says where it was
  cut and how to go on. The first line says where the text is from and that it is not the owner's.
- **A short name is good until the page changes under it.** After that a step fails and says to read
  again. It never clicks something else.
- **Typing and clicking are real input**, as from a mouse and a keyboard, and not imitated by a
  script.
- **`console` and `network`** hold the last 500 of each since the page was opened, a line for each.
  `network <id>` shows one: its address, status, headers, and times. What was sent and received is
  shown for the session's own servers only. `Authorization`, `Cookie`, and `Set-Cookie` are left out
  everywhere.
- **What it prints is [redacted](visibility.md)** like all output. A password field is never read out,
  and neither are fields for cards and one-time codes.
- **A picture needs something new**, because a command can give the model only text today:
  [below](#pictures-for-the-model).
- **Exit codes**: `0` done, `1` failed, refused, or answered with no, `2` used wrongly.
- **Only the model's own line can use it.** A script, a job, or a program in the sandbox that runs
  `browser` is refused, or a package without a network could send something through a site that is
  allowed. How the two are told apart is in [permissions](permissions.md#how-a-command-is-decided). An
  address or text in a variable has to be written out for that reason.
- **Agents do not have it** in the first version.

### Which sessions have it

**A session has the command when it was started or resumed in the Mac app.** The prompt is made then, and does not
change by itself. In any other session the command does not exist, and the prompt does not name it. A session
that was started in a terminal and is opened in the app gets it with `/reload`.

- **It works while the app runs.** When the app does not have the session open, it [opens
  it](canvases.md#between-a-session-and-a-surface) as a preview. When the app does not run, the command fails at once:

  ```
  $ browser open localhost:5173
  Error: the browser is in the Servo app for Mac, which is not running.
  Hint: ask the owner to open it.
  ```

- **With two apps**, the one that last had the session in view keeps its tabs until it leaves.
- **`servo run` and automations do not have it**, because no app starts them.
- **A setting of the app turns it off.** Without the [`canvas` plugin](canvases.md), which carries the command to the app,
  it is not there either.

## Which sites

A site is a host name with its port. The browser is outside the sandbox, so an address is enough to
carry something out: `https://evil.example/?<your code>`. So the address is what is asked about, not
only what happens there.

| Where | What happens |
|---|---|
| A port that a running job of this session [was allowed to listen on](executors.md#listening-on-this-computer) | Opens |
| A site that config or an earlier answer allows | Opens |
| A site that config denies, and always Servo's own port | Refused |
| Anything else, another port of this computer included | The owner is asked |
| `file:`, `chrome:`, `data:`, and every other kind of address | Refused |

```
  Open github.com in the browser?

  https://github.com/acme/api/pull/12
  The model can read, click, and type there, also where you are signed in.
  What it reads goes to your model provider.

    No
    Yes, once
    Yes, for this session
    Yes, always in this project
```

- **It is asked in every permission mode**, `all` and `auto` included. **Only the owner's answer or
  the user's own `browser.sites` can allow a site**: no rule about commands, no hook, and no
  reviewer can. The steps themselves are never asked about, in `manual` either.
- **`Once` is for this tab, until it leaves the site.** "This session" is in the session's log.
  "Always" is kept for the project in
  [`~/.servo/grants.json`](executors.md#listening-on-this-computer).
- **In config**, `browser.sites` is a map such as `{"*.example.com": "allow", "ads.example":
  "deny"}`. A project can deny, and not allow.
- **A click can lead to another site.** The browser stops before it, asks, and goes on or stays. A
  redirect is the same.
- **The owner goes anywhere** in a tab without being asked. When the tab ends up at a site that is not
  allowed, the model can neither see nor use it until that is answered.
- **While nobody is there** it follows
  [`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached). A session that should
  not wait needs its sites in config.
- **A site inside a page**, such as a sign-in in a frame, is left out of what the model reads and can
  click unless it is allowed as well.

**Whose server it is** follows from the job that named the port. Each time a connection is made,
Servo looks whether that job still runs and whether the program that listens there belongs to it. If
not, it is any other port, and is asked about. Without a sandbox, `--port` is only a statement, and
is believed.

### What a page may load

**Opening a site and loading from it are two permissions**, because they give away different things.
One lets the model go there. The other lets a page send there what it holds, without the model.

- **A page of the session's own server** reaches that server and the sites that it may load from.
  Everything else is blocked and listed under the page, with `Allow`, as for [a page the model
  made](canvases.md#sites). The model wrote that page or could have, so it is no better than one.
  **A yes is for one server of the session**, its host and port, and not for its other servers. Pages
  of one server can read each other, so a yes for only one of them would hold nothing back.
  `canvas.sites` settles it in config, and a site that the model may open is not on that list by
  itself.
- **When such a page goes to another site by itself**, without a click or a key in the 2 seconds
  before, the owner is asked, also for a site that may be opened. The address could carry something.
  A script that waits for a click gets past that, and what it sends goes to a site that the owner
  allowed.
- **A page of another site** loads what it likes from the internet, or few sites would work. It
  reaches nothing on this computer or in the local network.

## What stays with the owner

On an allowed site the model reads, clicks, and types without being asked. These are different,
everywhere but on the session's own servers:

| Step | What happens |
|---|---|
| Any key while a password, card, or one-time code field has the focus | Refused. The model is told to hand over |
| Copying, cutting, and pasting with keys | Refused everywhere, as the clipboard is the owner's |
| `eval` | Asked each time, with the whole script |
| `upload` | Asked each time, with the files. Only files that the model could read itself, everywhere |
| A download | Asked, with its name, size, and site. It goes to the session's `tmp/downloads`, marked as downloaded, at most 500 MB |
| Camera, microphone, location, notifications, the clipboard, USB, a certificate | Refused, also for the owner |
| A dialog of the page | Shown to both. Whoever answers first |

A field counts as one for a password by its type and its `autocomplete`, looked at before each key. A
site that hides what a field is for gets past that.

**This limits, and does not prevent.** On a site where the owner is signed in, a click can buy, send,
or delete, and no browser can tell which button does. And text on a page can try to lead the model.
The question about the site is where that is decided, so it says so.

### Taking over

- **The owner takes over by clicking or typing in the page**, or with the button. Scrolling and moving
  the pointer do not count. The bar says `You have it`, with `Give back`.
- **Meanwhile the model waits.** A step that it tries says that the owner has the browser. It cannot
  read or take a picture either, and `console` and `network` record nothing, so a password or a code
  that the owner sent is not there afterwards. What the page shows when it is given back, the model
  sees, but for what is in such fields.
- **It goes back** with `Give back` or with the next message to the session. Nothing else gives it
  back: a pause can be the owner looking for a password.
- **`browser hand-over "Sign in to GitHub"`** asks for it. The owner gets a card and a notification,
  as for a question, with `Take over` and `No`. The command ends when the browser is given back, and
  says where it is then. The time it waits does not count for the shell's limit.
- **The model never moves the keyboard's focus** in the app. Its typing goes to the page, wherever the
  owner is typing.

## Profiles

**For other sites, each project has a browser of its own**: its cookies and sign-ins are shared by the
sessions of that project, and apart from the owner's browser and from other projects.

**Each of a session's own servers has another**, that goes with the session. Every server on this
computer shares cookies with the others, and what a page once left there can answer for the next
server on that port. So nothing is carried from one session to the next, and what one server's pages
may load does not open for another's. A page that calls a second server, such as an API, does so in
its own.

- **A tab moves between them** when it goes from one to the other, as a sign-in through another
  site does. A form that is sent across, and a popup that talks to the page that opened it, do not
  survive that. The owner is told when it happens.
- **They are in `~/.servo/browser/`**, by the project's root and by session, which no command can
  read or write. Cookies are encrypted with a key in the keychain.
- **The settings list each project** with its size, the sites that have cookies, and the sites that
  were allowed. Each can be cleared. Deleting a project's last session offers to.
- **A session in a worktree** uses its project's.
- **Nothing is taken over from the owner's browser**, and passkeys and extensions do not work in this
  one.

## How it is held to this

```
model -- bash -- session's host -- session connection -- Mac app -- Chromium
                                                            |
                                         servo rpc: a proxy for each profile -- network
```

- **The app has all the logic**: names for elements, reading, waiting, and what is refused. It speaks Chromium's own
  developer protocol (CDP). This part is a Swift package of its own, so it can be tested against an ordinary Chromium
  without the app's window.
- **The session's host passes the command on** and gives its answer back, through the [`canvas` plugin](canvases.md). It
  checks that [the model's own line](permissions.md#how-a-command-is-decided) made the call, and redacts the answer.
- **The host asks the owner and keeps the answers.** The app says which site, script, or file it is about. The host
  knows the config, the earlier answers, the files that the model may read, and the ports of the session's jobs, and
  follows the rules for when nobody is there.
- **The model never sends CDP.** It is as strong as the owner's own hands: it reads local files, for
  one.
- **No port is opened for it.** The app talks to Chromium in its own process.
- **A proxy in `servo rpc` holds the network to the rules.** Chromium sends everything through it,
  and only Chromium has its password. By default Chromium goes around a proxy for this computer, so
  it is started with `<-loopback>` in its list of exceptions, which takes that away. The proxy looks
  a name up itself, checks the address, and connects to that same address, so a name cannot change
  in between.
- **Each profile has a proxy** with an address and a password of its own: one for each project's other
  sites, and one for each of a session's own servers, with the sites that its pages may load from. So
  the proxy knows by the password whose request it is, and never has to take a page's word. The
  app sends the lists, and again when one changes.
- **Two checks agree on a site**: the app before each step and each change of address, and the
  proxy for each connection.
- **Direct connections (WebRTC)** are limited to what goes through the proxy.

| New | Holds | Answer |
|---|---|---|
| `browser.run`, from the host | `args`, `cwd` | `exit`, `stdout`, `stderr`, `pictures` |
| `browser.cancel`, from the host | Which `browser.run`. Sent when the command is interrupted or runs out of time | `{}` |
| `browser.session`, from the host | `servers`: the ports that jobs of this session may listen on, with the job. `sites`: what config and earlier answers say. Sent when the app opens the session, and when either changes | None |
| `browser.ask`, from the app | `kind` (`site`, `load`, `eval`, `upload`, or `download`), `tab`, and what it is about: the address, the script, or the files | `allow`, and for a site how long. `refused` with the reason when a rule settles it |
| `browser.proxy`, of [`servo rpc`](rpc.md) | `project`, `session?`, `server?`, `profile`, `allow`, `ports` | `address`, `password` |
| A question of the kind `site` | The site, the whole address, and why it is asked | One of the choices. [`ask_site`](canvases.md#between-a-session-and-a-surface) |

The first four are calls of the [session connection](protocols.md#session-connection). The app can already
answer the owner's questions there, so they give it no new power. In the sandbox,
`~/.servo/browser` and `~/.servo/grants.json` can be neither read nor written.

### Pictures for the model

`CommandIo` gains `picture(media_type, bytes)`. The picture belongs to the `bash` call that the
command ran in, and is stored as an attached file is.

- **`tool.finished` gains `parts`**, which holds it by its ID, and the message for the model gets it
  after the text. The provider sends it with the result where its [API](provider-apis.md) takes
  pictures there, and right after the result where it does not.
- **At most 4 for each call**, each made smaller to fit 1,568 pixels. More are refused with a line
  that says so.
- **Fields for passwords, cards, and one-time codes are covered**, as `read` leaves them out, before
  the picture is kept or sent. The same holds for the picture in a [note](canvases.md#notes). Servo
  looks up where they are before and after it takes the picture, and takes it again when they moved.
  After the third time the command fails and says why. What a page shows as ordinary text cannot be
  told apart, here or in `read`.
- **A model that cannot see** gets an error that names `browser read`.
- **It is not only for this**: any plugin's command can use it, but not in a job, whose result is a
  file of text.

## Servers in the sandbox

A dev server has to listen on a port, and the sandbox refuses that today unless the network is
`open`. With `F166` the model names the port, `job start --port 5173 -- npm run dev`, and the owner
is asked once. The rules are in [executors](executors.md#listening-on-this-computer), and why in
[ADR-0087](../adr/0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md). It does not depend on
the browser and can come sooner.

## Delivering Chromium

- **It is CEF**, Chromium made for embedding. The app downloads it the first time a browser is opened,
  106 MB on Apple silicon and 117 MB on Intel, after a yes. It is kept beside the app's own files and
  updated by itself.
- **It is signed by the owner's team**, because macOS loads nothing else into the app. A workflow
  looks for a new stable CEF once a day, and the owner approves its signing as they do a release. It
  is published in this repository as `browser-<version>`, notarized, with a signature that the app
  checks before it unpacks anything. Such a release is never marked as the latest (`make_latest:
  false`), because the install script and `servo update` take the one that is.
- **The app looks once a day**, and says when a new one is there. It is used after the app starts
  again, since Chromium can be loaded once in a process.
- **It is behind Chrome.** On 2026-12-24 the newest stable CEF was 10 days old, and Chrome had fixed
  security problems twice since. From 14 days on the tab has a mark, and the question about a site
  says how old it is.
- **Its own sandbox stays on.** Servo never starts Chromium without it.

**A prototype comes first** (`S743`), and waits for nothing else here. Reading Chromium's source
suggests that its sandbox lets a page's process read only what is inside the app itself, so that one
kept elsewhere would not start. If that is so, **Chromium goes into the app**: the download grows by
about 105 MB for each processor, there is one download for each, and a fix for Chromium means a new
version of the app. The owner chose this over a separate program that is drawn into the panel, and
over Apple's web view.

The prototype has to answer:

1. Whether Chromium starts from outside the app, with its sandbox on, in a signed and notarized app.
2. Whether typing in Japanese, VoiceOver, drag, menus, and scrolling work as in a browser, and what
   a crash of Chromium does to the app.
3. Whether every request reaches the proxy: to this computer, from sockets and workers, name
   lookups, and direct connections. Whether each profile keeps to its own proxy and password, with
   several open at once.
4. Whether a click through CDP counts as a real one, and whether the app can tell the owner's input
   from the model's.
5. What it takes in memory and on disk.

## Failure modes

| What happens | What is seen |
|---|---|
| The Mac app is not running, or quits | The command fails and says so. The tabs come back with their addresses, and load when they are shown |
| Chromium is not there yet | The owner gets the question about the download. The command waits up to 10 minutes, and says why |
| A page's process crashes | The tab says so with a button, and the step fails. Other tabs go on |
| Chromium itself crashes | The app may go with it. Sessions go on in their hosts, and the app opens again where it was |
| A page never finishes loading | A step waits up to 10 seconds, then answers with what is there and says that it still loads |
| The server is not up yet | `open` tries for 10 seconds on the session's own servers, then says that nothing listens |
| A job ends and another program takes its port | The next connection asks, since it is not the session's any more |
| The disk is full, or a profile is damaged | The browser says so, and offers to clear that project's |
| Two sessions of a project use the browser | Each has its own tabs. Sign-ins to other sites are shared |

## Performance targets

None of these is measured yet.

| Metric | Target | Measured by |
|---|---|---|
| The first tab after the app started, Chromium being there | p95 at most 2 s | Interface test |
| A click to its answer, on a page that does nothing slow | p95 at most 400 ms | End-to-end test against Chromium |
| `read` of a page with 2,000 elements | p95 at most 300 ms, at most 4,000 tokens | The same |
| Added to a request by the proxy | p95 at most 5 ms, and 60 ms for the first to a local port | Criterion bench |
| Memory with no tab open | None: Chromium is not started | Interface test |
| A tab that is not in view for 5 minutes | Frozen, and unloaded after 30 | Interface test |

At most 8 tabs are open for each session.

## Testing

The part of the app that has the logic runs against an ordinary Chromium with local test sites. The path from the
model's command to it is tested with a scripted model and a stand-in for the app. The rest is tested in the app.

| Area | Cases |
|---|---|
| Journey | A dev server started in the sandbox, opened, a form filled in and sent, an error found in the console, fixed, and seen to be gone |
| Which sessions | Started in the app, in a terminal, by `servo run`, and by an automation; opened in the app afterwards, before and after `/reload`; opened in a terminal later, with the app running and not; turned off in the app; without the `canvas` plugin |
| Reading | Frames, shadow DOM, a list of 10,000, a menu, a dialog, a canvas element, another script than Latin; cut and gone on; a stale name; text that tells the model what to do, and that it is marked |
| Input | Each step on ordinary, covered, disabled, moving, and hidden elements; a page that listens for real input; an editor that is not a field |
| Sites | Each row, and each answer, in every permission mode; `browser` from a script, a job, and a line that cannot be read; a rule, a hook, and a reviewer that allow; redirects by server, script, form, and meta; a click that opens a window; a name that leads to a private address, and one that changes; another session's server; Servo's own port; `file:` by each way in; a frame of another site; nobody there; the config of a project that allows |
| Own pages | A site that may be opened and not loaded from, and the other way round; two servers of one session where only one may load from a site, open at once and one in a frame of the other; a page that goes elsewhere by itself; a service worker of an earlier session; every way out of [the frame's test](canvases.md#testing), here through the proxy |
| The owner's | Each row of the table, on an own server and elsewhere; a password field that changes its type; `eval` with hidden characters; an upload of a guarded file; a download larger than it said |
| Taking over | A sign-in, and nothing of it in `network` afterwards; during a click, while typing, and while loading; steps, `read`, and `picture` meanwhile; given back by a message; `hand-over` answered with no, and with nobody there; the owner typing in the message field while the model types in the page |
| Profiles | Two projects; two sessions of one; a sign-in that goes to another site and comes back; cleared; a command that reads the folder |
| Pictures | Each covered field, in a frame, and on a page that moves while the picture is taken; from a pipe; from a job, refused; the 5th; a model that cannot see; each provider API; after a resume and a fork |
| Delivery | `releases/latest` still leads to Servo after a new Chromium; the first download, broken off, with a wrong signature, and an older one than is there; an update while tabs are open |

## Decisions

| Decision | Why |
|---|---|
| Embedded Chromium, as a real view | The owner's choice. The page behaves as in a browser, and the model gets all of its tools |
| Inside the app if it cannot be kept beside it | The owner's choice. It is how such apps are usually made |
| The session's own servers open, every other site asks | The owner's choice. An address alone can carry the owner's code away |
| Passwords, files, and scripts stay with the owner | The owner's choice. The rest can be done without asking, or nothing would get done |
| Two commands, `canvas` and `browser` | The owner's choice. Each can be turned off, and rules can name them |
| Only the steps are shown on the web | The owner's choice |
| The owner's tabs are not shared by themselves | Opening one to look something up is not a decision to show it |
| Text of the page, with short names | It costs a small part of the HTML, and names are what a click needs |
| A part of the Mac app only, with no plugin | The owner's choice. Someone in a terminal can use a command line browser, so a plugin would serve the app alone |
| The host asks and keeps the answers | Config, grants, and the rules for when nobody is there are already in it |
| A proxy in place of Chromium's own hooks | The hooks do not see every socket and worker |
| A profile for each project, and one for each of a session's own servers | A sign-in lasts, and stays with the work that it is for. What a server left behind does not |
| Only the model's own line can use it | A package in the sandbox could otherwise act on the owner's sites |
| Loading from a site is not opening it | A yes for the model to look something up is not a yes for a page to send things there |

## Out of scope

- **The owner's own browser**, with its sign-ins and tabs.
- **A browser in the web interface**, and a live picture of one.
- **A browser in the terminal or the Linux app**, and support for a command line browser.
- **Recording and replaying steps**, and making tests from them. The model can write a test.
- **Other engines.**
