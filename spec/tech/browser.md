---
type: Technical Spec
title: Browser canvas
description: "The browser canvas: a part of the Mac app only, embedded Chromium that the model drives with one command, which sites it may open, what stays with the owner, taking over, how requests are held to that, and how Chromium is delivered."
tags: [spec, tech, desktop, browser, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Browser canvas

**Status**: Approved by the owner on 2026-12-24, and that it is a part of the Mac app only on 2026-12-27. Built but for [what is left](#not-built-yet), and not released · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F164`, `F166`) · **Decisions**: [ADR-0086](../adr/0086-a-browser-the-model-drives-asks-for-each-site.md), [ADR-0087](../adr/0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md), [ADR-0112](../adr/0112-the-browser-is-a-part-of-the-mac-app.md), [ADR-0157](../adr/0157-the-mac-app-has-one-crate-with-unsafe-code.md)

The model changes a web page and cannot see what came of it. With this it opens the page, clicks
through it, reads the errors, and the owner watches, or takes the mouse. It is a [canvas](canvases.md)
like the others: a tab beside the conversation, with [annotations](canvases.md#notes).

It is Chromium, drawn as a real view, and it is **a part of the [Mac app](mac-app.md)**: no plugin and no crate of
its own, and nothing for it in the terminal or the [Linux app](linux-app.md). In the terminal the owner can install a
command line browser for the model, such as Vercel's
[agent-browser](https://github.com/vercel-labs/agent-browser). Servo adds nothing for that.

The owner chose the engine, that a session's own servers open freely and other sites ask, what stays
with the owner on any site, the command, and that the web interface shows only what was done.

## Not built yet

Everything on this page but this is built:

- Updating the app from the mark for an old Chromium. The app cannot update itself yet (`S726`).

## What the owner sees

```
+----------------------------------------------------------+
| Changes  Browser                                         |
|----------------------------------------------------------|
| Sign in x   Docs x   +                                   |
| <  >  R  localhost:5173/login                        ... |
|----------------------------------------------------------|
|                                                          |
|   (the page)                                             |
|                                                          |
|----------------------------------------------------------|
| [Share with Servo]  Annotate   Only you see this tab     |
+----------------------------------------------------------+
```

- **The row under the page has its buttons first**: `Share with Servo` while only the owner sees the tab, then `Annotate`, which is green while it
  is on and has its tools beside it. What is said comes after them, and is cut first where there is little room. What
  answers it, such as `Take over`, is at the right end.
- **It says what matters now**, the first of these that holds: that the model asks for the page, that only the
  owner sees this tab, that the owner has it, that the model waits for an answer, that the page may not load from a site, or
  what the model did last.
- **A page is a view of its own over the window.** While something of the app covers it, such as a menu, the app shows the
  last picture of the page in its place.
- **An address loses its `https://`.** A page that is not encrypted keeps its `http://`, but for this computer's.
- **What is typed as an address and is none** is not searched for, because that would tell somebody of it.
- **The conversation has the same steps** as commands, folded, in every surface that opens the
  session, as for any command. Only the Mac app has the tab.
- **`+` opens one for the owner.** A tab that the owner opened belongs to the owner: the model cannot
  see it until `Share with Servo` is pressed.
- **Nothing opens when the model begins to use it.** The conversation gets one line with the page's icon, name, and address,
  and the way to the browser is highlighted until the owner looked at it: `Browser` beside the button of the closed panel,
  or `New` on its tab. Only `browser hand-over` opens the panel.
- **A click of the model leaves a ring** at its place for about a second.
- **A file that is loading has a row of its own**, over the one under the page: how far it is, with `Cancel`, and then `Show in
  Finder`. It stays until it is closed or the next one comes. What the owner gets in a tab of [their own](#files-for-the-owner) is there too.
- **What a command took a picture of** is small under its step in the conversation, and large after a click.
- **An out-of-date Chromium has a mark** with its age, which says what that means. The settings and the question about a site say it too.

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
browser picture [<ref>] [--full] [--show [-c <caption>]]
                                      what the tab shows, one thing, or the whole page as a picture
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
- **`picture` is for a model that can see**, and for how a page looks. What it covers is [below](#pictures-for-the-model).
  Of a longer page `--full` holds the first 3,136 pixels, and says so, since nobody could read one made smaller.
- **Exit codes**: `0` done, `1` failed, refused, or answered with no, `2` used wrongly.
- **Only the model's own line can use it.** A script, a job, or a program in the sandbox that runs
  `browser` is refused, or a package without a network could send something through a site that is
  allowed. How the two are told apart is in [permissions](permissions.md#how-a-command-is-decided). An
  address or text in a variable has to be written out for that reason.
- **Agents do not have it** in the first version.

### Which sessions have it

**A session has the command while the Mac app has it open, and a session of the app while the app runs.** One that is started or resumed there has it in its prompt.
One that the app opens later has it from the next request on, without a reload: its prompt stays, with the provider's cache,
and [a message after the owner's](agent-loop.md#a-command-that-comes-and-goes) tells the model. When the app goes, a
message says so in the same way. In any other session the command does not exist, and the prompt does not name it.

- **It works while the app runs, also in a session that the app closed**, such as one that a job or a timer wakes later. This
  holds for a session that was started in the app, or that had the browser of one before. The app says with
  [`browser.lend`](rpc.md#the-browser) that it has a browser. A command that finds no app in the session then waits up to 15
  seconds, with `wants_browser` in the session's row of `sessions.watch`, and the app opens the session as a preview. That
  does not count as the owner being there, until they look at it. When the app does not run, the command fails at once:

  ```
  $ browser open localhost:5173
  Error: the browser is in the Servo app for Mac, which is not running.
  Hint: ask the owner to open it.
  ```

- **With two apps**, the one that last had the session in view keeps its tabs until it leaves.
- **`servo run` and automations do not have it**, because no app starts them.
- **A setting of the app turns it off**, at once and for every session that is open: the tab goes, and the app
  [takes its offer back](#how-it-is-held-to-this), so the command goes as when the app does. Turned on again, the tabs are there and [load
  when they are shown](#tabs-that-rest). Without the [`canvas` plugin](canvases.md), which carries the command to the app,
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
- **In config**, `experimental.browser.sites` is a map such as `{"*.example.com": "allow", "ads.example":
  "deny"}`. A project can deny, and not allow.
- **A click can lead to another site.** The browser stops before it, asks, and goes on or stays. A
  redirect is the same.
- **The owner goes anywhere** in a tab without being asked: where they type, and where their click leads. Only what they
  type is let through to a server on this computer or in the local network. When the tab ends up at a site that is not
  allowed, the model can neither see nor use it until that is answered.
- **While nobody is there** it follows
  [`session.on_ask_detached`](detached-sessions.md#while-nobody-is-attached). A session that should
  not wait needs its sites in config.
- **A site inside a page**, such as a sign-in in a frame, is left out of what the model reads and can
  click unless it is allowed as well. Such a frame has a process of its own in Chromium, which the app talks to apart.
  A field for a password, a card, or a code in it is the owner's to fill in, also when the page around it is the
  session's own, and a file is asked about for the frame's site.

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
  It holds until the app quits. A site that the model may open is not on that list by itself. No setting
  settles it ahead: `canvas.sites` is for [canvases](canvases.md#sites) alone.
- **When such a page goes to another site by itself**, without a click or a key in the 2 seconds
  before, it stays where it is, whoever has the tab, also for a site that may be opened, and the bottom line says so. A new
  tab that a page wants without a click is not opened either. The address could carry
  something. A redirect counts as what led to it. A script that waits for a click gets past that, and what it sends goes
  to a site that the owner allowed, or where their own click led.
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
| A download | Asked, with its name, size, and site. It goes to the session's `tmp/downloads`, marked as downloaded, at most 500 MB. One that a page begins by itself is refused. In a tab that the owner opened or holds it is [theirs](#files-for-the-owner) |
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
- **`browser hand-over "Sign in to GitHub"`** asks for it. The app shows the tab with the words of the
  model, `Take over`, and `No`. The command ends when the browser is given back, and
  says where it is then. The time it waits does not count for the shell's limit.
- **The model never moves the keyboard's focus** in the app. Its typing goes to the page, wherever the
  owner is typing.

### Files for the owner

- **A page in a tab that the owner opened or holds gives its files to the owner.** They go to `~/Downloads`, marked as
  downloaded, in any size. The model is not told.
- **What follows within 10 seconds of a click, a key, or an address of theirs** loads without a question. For any other the
  row asks, `The page gives you this by itself`, with `No` and `Download`. While one asks or loads, others that nobody
  asked for are refused.

### Tabs that rest

- **A tab that nobody looked at or used for 5 minutes stops**, and after 30 its page is closed. It stays in the row with
  its name, and loads again when the owner looks at it or the model uses it.
- **One that would lose something goes on**: where something was typed and not sent, where something plays, or which the
  owner took over from the model, or whose file asks or loads.
- **After a restart of the app all tabs are there like that.** `servo rpc` keeps [their addresses](rpc.md#the-browser)
  below `~/.servo/browser`, which no command can read, since the model does not see a tab that was not shared with it.
  They go with the session.
- **No short name is given twice in a session**, in any of its tabs and also after a restart. What the model remembers of
  a page that was closed is gone, and never something else.

### What lies over the page

The page is a view of Chromium's over the app, so a menu of the app would be under it. While something of the app covers
its place, or the owner annotates, a picture of the page is there and the page itself is far outside the window, where it is
still drawn. **One of the two is always seen**: the page goes only when its picture is on the screen, and the picture only when
the page is back. The view is not hidden for it, since one that is shown again is empty until Chromium draws it.
Pictures of a tab are taken one after the other: for one of a part Chromium gives the page that size, and one that begins
meanwhile would leave the page with it.

### The icon of a site

A tab shows the icon that its page names, or else `/favicon.ico`. It has a globe while there is none. Chromium loads it through
the proxy as a picture of the page, so it can come only from where the page may load from. It is not in
`browser network` or `browser console`. An icon over 500 kB is left out.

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
- **They are in `~/.servo/browser/chromium/`**, by the project's root and by session, which no command can
  read or write. Cookies are encrypted with a key in the keychain, the entry `Servo Safe Storage`. It is not
  the one that Chromium's other apps share, so macOS has nothing to ask the owner about.
  macOS ties it to who signed the app: a copy that is signed ad hoc is asked about anew after each build.
- **The settings list each project** with its size, the sites that have cookies, and the sites that
  were allowed, with their dates. Each can be taken back or cleared alone, and all that sites saved at once. A site that config
  settles names its file there.
- **Clearing all of a project gives it a new profile**, because Chromium holds the old one until the app quits. The old folder
  is deleted at once, and what Chromium still wrote there before it starts again. Open pages begin again in the new one.
  One site is cleared by Chromium itself, in all of the profile.
- **Deleting the last session of a project offers to clear it too**, with its size and how many sites have cookies. The switch
  is off at first. An archived session counts as one that is left.
- **Which sites have cookies** is read from Chromium's file with macOS's own `sqlite3`. Chromium writes it up to 30 seconds late.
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
  developer protocol (CDP). This part is a package of its own, so it can be tested against an ordinary Chromium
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
- **One proxy knows each profile by its password**: there is one for each project's other sites, and one for each of a
  session's own servers, with the sites that its pages may load from. So the proxy never has to take a page's word. The
  app sends the lists, and again when one changes. The address is the same for all, because Chromium is started with it
  (`--proxy-server`): nothing gets out before a profile is ready, and Chromium's own requests go there too, without a
  password. A proxy set for a profile would lose against it.
- **The app answers when Chromium asks for the password**, which needs `--disable-chrome-login-prompt`. Without it, a
  window of Chrome's own asks the owner.
- **Chromium keeps the proxy's address** for as long as the app runs. When `servo rpc` starts again, it is told where the
  proxy was and starts it there. Its passwords are new, so the open pages are closed and can be opened again.
- **Two checks agree on a site**: the app before each step and each change of address, and the
  proxy for each connection.
- **Direct connections (WebRTC)** are limited to what goes through the proxy, and Chromium looks up no name itself
  (`--host-resolver-rules`).

| Call | Holds | Answer |
|---|---|---|
| `browser.offer`, from the app | It has a browser for this session, for as long as it is connected. With `is_withdrawn`, no longer | None |
| `browser.run`, from the host | `run`, a number, `args`, `cwd` | `exit`, `stdout`, `stderr`, `picture?`, in base64 |
| `browser.cancel`, from the host | `run`. Sent when the command is interrupted or runs out of time | None |
| `browser.ask`, from the app | `run`, and what it `wants`: a `site` with the address, a `script`, an `upload` with the files, or a `download` with its address, name, and size | `decision`, one of `deny`, `once`, `session`, and `project`; the `reason` when it may not; and the `files` as they were checked, which are the ones to give |
| `browser.proxy`, of [`servo rpc`](rpc.md#the-browser) | A profile and what it may reach | The proxy's `address`, and the profile's name and `password` |

The first four are calls of the [session connection](protocols.md#session-connection). The app can already answer the
owner's questions there, so they give it no new power. The `state` of the session tells the app what else it needs:
`permissions.sites`, what config, the project, and the session allow and deny, and `ports`, where the session's jobs may
listen, with the job and its process. The question to the owner is a [grant](protocols.md#event-types), as for a port.
In the sandbox, `~/.servo/browser` and `~/.servo/grants.json` can be neither read nor written.

### What Chromium asks for by itself

**The browser sends nothing to Google**, or to anyone else, that no page asked for. This is the owner's rule. Left alone,
Chromium asks Google for updates of its parts, the time, what a form's fields are for, whether a password was leaked,
translation, and whether its AI search is offered here.

- **Each of these is switched off**, by a switch, a feature, or a preference. Three minutes after its start it would also
  measure whether the computer can run a model of its own, and then fetch one. It is told that the graphics cannot.
- **The proxy refuses what is left.** A request without a profile's password is refused, wherever it goes. One with a
  password is refused at the addresses of these services, because Chromium makes some of them for a profile.
- **A test holds it there**, because each new Chromium can add one: with pages of its own open, forms filled in, and an
  address that does not exist, the proxy may see no other request.

It has a price: Chromium does not warn about dangerous sites, and learns of a revoked certificate only with a new version.
A site that the owner opens can still load from Google itself.

### Pictures for the model

A command hands one over with [`CommandIo::pictures`](pictures.md#making-a-picture-fit), which makes it fit. Its first bytes say whether it is a PNG, JPEG, GIF, or
WebP file, and any other is refused. The picture belongs to the `bash` call that the command ran in, and is stored as an
attached file is.

- **`tool.finished` holds it in `parts`** by its ID, and the message for the model has it after the text. The provider sends
  it [with the result, or right after it](provider-apis.md#rules-for-every-encoder) where the API takes only text there.
- **At most 4 for each call.** More are refused with a line that says so.
- **Fields for passwords, cards, and one-time codes are covered**, as `read` leaves them out, before
  the picture is kept or sent, and so is a frame of a site that is not allowed. The same holds for the picture in an [annotation](canvases.md#notes). Servo
  looks up where they are before and after it takes the picture, and takes it again when they moved.
  After the third time the command fails and says why. What a page shows as ordinary text cannot be
  told apart, here or in `read`.
- **`--show` also [shows the owner](pictures.md#showing-the-owner-a-picture) the picture**, with what is covered still covered.
- **A model that cannot see** gets an error that names `browser read`. With `--show` only the owner sees the picture.
- **It is not only for this**: [picture files and MCP servers](pictures.md) use it, and any plugin's command can, but not in a job, whose result is a
  file of text.

## Servers in the sandbox

A dev server has to listen on a port, and the sandbox refuses that for an ordinary command unless the network is
`open`. The model names the port, `job start --port 5173 -- npm run dev`, and the owner is asked once. The rules are in
[executors](executors.md#listening-on-this-computer), and why in [ADR-0087](../adr/0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md).

## Delivering Chromium

- **It is CEF**, Chromium made for embedding, through the Rust package `cef`, **inside the app**. It cannot be kept beside
  it: Chromium's sandbox lets its processes read only the app that started them, so they cannot load it from elsewhere.
- **It adds about 110 MB to the download** and 340 MB on disk, and there is one download for each processor.
- **It is signed and notarized with the app**, as macOS wants for all that the app loads.
- **A fix for Chromium is a new version of the app.** Dependabot looks for a new version of the package once a day, which
  follows each stable CEF by a few days, and opens a pull request for it alone. That runs the browser's tests on a Mac,
  as a new Chromium can bring something new that asks Google. The owner approves the release as any other.
- **It is behind Chrome.** On 2026-12-29 the newest stable CEF 158 was from 2026-12-03. From 14 days on the tab has a mark,
  and the question about a site says how old it is.
- **Its own sandbox stays on.** Servo never starts Chromium without it.
- **It starts with the first tab.** Until then nothing of it is loaded. Its files are read once in the background when the
  owner looks at the browser, so that they are in the memory that macOS gives away as soon as anything else wants it. Each of
  Chromium's processes needs them at once, and a disk that has not read them since the Mac started takes seconds to give them.

### What the prototype showed

A prototype (`S743`) ran on 2026-12-29 on macOS 26 with Apple silicon: a Tauri window, its page on one side and Chromium
on the other, driven through the developer protocol in the app's own process.

| Question | Answer |
|---|---|
| Does it work in a Tauri app? | Yes. Chromium wants an app object of its own class, and Tauri uses the one that is there when it is made first |
| Does it start from beside the app? | No, whatever it is told about where the app is |
| Is every process of it in the sandbox? | Yes, all but the app itself |
| Does every request reach the proxy? | Yes: pages, sockets, all kinds of workers, and event streams. Direct connections and WebTransport get nowhere |
| Do profiles stay apart? | Yes, cookies and passwords, with two open at once |
| Does a click through the protocol count as a real one? | Yes, for the page. The app can tell it from the owner's, which arrives as an event of macOS |
| What does it take? | About 370 MB of memory with one tab, and 0.3 ms for a step of the protocol |
| Does it send anything to Google? | No, in 10 minutes with filled-in forms and a failed address, with everything switched off. Without that, it asked seven of Google's services |
| What does a crash do? | A page, the graphics, and the network each come back, and the app goes on. A crash in Chromium's main part would take the app along, since it runs in it |

The owner then tried it by hand on their Mac, on 2026-12-29, with a page for typing, dragging, menus, VoiceOver, and
scrolling. Everything worked, also text that several keys compose. What was tried was not recorded one by one, so the
browser's own tests by hand (`S187`) repeat typing in Japanese and VoiceOver.

## Failure modes

| What happens | What is seen |
|---|---|
| The Mac app is not running, or quits | The command fails and says so. The tabs [come back](#tabs-that-rest) with their addresses, and load when they are shown or used |
| A page's process crashes | The tab says so with a button, and the step fails. Other tabs go on |
| Chromium itself crashes | The app may go with it. Sessions go on in their hosts, and the app opens again where it was |
| The app runs and does not open the session in 15 seconds | The command fails and says so |
| A page never finishes loading | A step waits up to 10 seconds, then answers with what is there and says that it still loads |
| The server is not up yet | `open` tries for 10 seconds on the session's own servers, then says that nothing listens |
| A job ends and another program takes its port | The next connection asks, since it is not the session's any more |
| The disk is full, or a profile is damaged | The browser says so, and offers to clear that project's |
| Two sessions of a project use the browser | Each has its own tabs. Sign-ins to other sites are shared |

## Performance targets

Measured on 2027-01-02 on GitHub's Mac (`macos-26`), which is slower than an owner's, and not always equally slow. Three are over their target there. No
owner's Mac was measured yet.

| What | On GitHub's Mac |
|---|---|
| The first tab after the app started | About 1 s in a quick run, 1.3 to 2.3 s in the slowest |
| The same when the Mac has read nothing of Chromium yet | 1.6 to 2.1 s in a quick run, and 1.5 to 2.4 s in the slowest. Without reading ahead it was 3.7 to 14.9 s in the quick one |
| A click to its answer | p95 284 ms |
| `read` of 2,000 buttons | p95 367 ms, over the target. On a Linux machine it was 331 ms, about 290 of it Chromium's own accessibility tree |
| Added by the proxy | p95 1.0 ms, and 74 ms for the first to a local port, half of them within 43 ms |
| Memory | No process of Chromium without a tab. With one, 7 processes that count about 630 MB together, in which what they share counts more than once |

`app/shell/test/browser_speed.py` and, for a click and `read`, `SPEED=1 npx vitest run test/browser.test.ts -t "as quick"` in
`app/page` do it again, both in the workflow `mac-browser.yml`.

| Metric | Target | Measured by |
|---|---|---|
| The first tab after the app started, and after the Mac started | p95 at most 2 s | `browser_speed.py` |
| A click to its answer, on a page that does nothing slow | p95 at most 400 ms | `app/page/test/browser.test.ts` |
| `read` of a page with 2,000 elements | p95 at most 300 ms, at most 4,000 tokens | The same |
| Added to a request by the proxy | p95 at most 5 ms, and 60 ms for the first to a local port | `browser_speed.py` |
| Memory with no tab open | None: Chromium is not started | `browser_speed.py` |
| A tab that is not in view for 5 minutes | [Frozen, and unloaded after 30](#tabs-that-rest) | Interface test |

At most 8 tabs are open for each session.

## Testing

The part of the app that has the logic runs against an ordinary Chromium with local test sites. The path from the
model's command to it is tested with a scripted model and a stand-in for the app. The rest is tested in the app.

| Area | Cases |
|---|---|
| Journey | A dev server started in the sandbox, opened, a form filled in and sent, an error found in the console, fixed, and seen to be gone |
| Which sessions | Started in the app, in a terminal, by `servo run`, and by an automation; opened in the app afterwards, between two turns and during one; opened in a terminal later, with the app running and not; turned off in the app; without the `canvas` plugin |
| Reading | Frames, shadow DOM, a list of 10,000, a menu, a dialog, a canvas element, another script than Latin; cut and gone on; a stale name; text that tells the model what to do, and that it is marked |
| Input | Each step on ordinary, covered, disabled, moving, and hidden elements; a page that listens for real input; an editor that is not a field |
| Sites | Each row, and each answer, in every permission mode; `browser` from a script, a job, and a line that cannot be read; a rule, a hook, and a reviewer that allow; redirects by server, script, form, and meta; a click that opens a window; a name that leads to a private address, and one that changes; another session's server; Servo's own port; `file:` by each way in; a frame of another site; nobody there; the config of a project that allows |
| Own pages | A site that may be opened and not loaded from, and the other way round; two servers of one session where only one may load from a site, open at once and one in a frame of the other; a page that goes elsewhere by itself; a service worker of an earlier session; every way out of [the frame's test](canvases.md#testing), here through the proxy |
| The owner's | Each row of the table, on an own server and elsewhere; a password field that changes its type; `eval` with hidden characters; an upload of a guarded file; a download larger than it said |
| Taking over | A sign-in, and nothing of it in `network` afterwards; during a click, while typing, and while loading; steps, `read`, and `picture` meanwhile; given back by a message; `hand-over` answered with no, and with nobody there; the owner typing in the message field while the model types in the page |
| Profiles | Two projects; two sessions of one; a sign-in that goes to another site and comes back; cleared; a command that reads the folder |
| Pictures | Each covered field, in a frame, and on a page that moves while the picture is taken; from a pipe; from a job, refused; the 5th; a model that cannot see; each provider API; after a resume and a fork |
| Delivery | The app's signature with Chromium in it; Chromium's processes in the sandbox; the age that the mark shows |
| Nothing by itself | Pages of its own, filled-in forms, an address that fails, a foreign language, and 10 minutes of waiting, with no other request at the proxy; the same without the switches, where the test has to notice |

## Decisions

| Decision | Why |
|---|---|
| Embedded Chromium, as a real view | The owner's choice. The page behaves as in a browser, and the model gets all of its tools |
| Inside the app | It cannot be kept beside it, and for that case it is the owner's choice. It is how such apps are usually made |
| Nothing to Google by itself | The owner's choice |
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
