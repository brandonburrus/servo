---
type: Technical Spec
title: Web interface
description: "The planned servo web: sessions and conversations in a browser and on a phone, sign-in with a one-time link and a key in place of a cookie, passkeys, access through Tailscale or SSH only, push notifications, and the changes and agents of a session."
tags: [spec, tech, web, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Web interface

**Status**: Approved by the owner on 2026-12-24. `servo web` works on this computer and through SSH, and is [not in the help yet](#what-is-built) · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F71`, `F162`, `F163`) · **Decisions**: [ADR-0084](../adr/0084-the-web-interface-signs-in-with-a-key.md), [ADR-0160](../adr/0160-an-access-password-comes-on-top-of-the-link.md), [ADR-0176](../adr/0176-a-passkey-comes-on-top-of-the-browsers-key.md), [ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)

`servo web` shows Servo in a browser: on this computer, on another one, and on a phone. Sessions and
conversations are there to be found, followed, steered, and answered, with the changes and the agents
of each. The [Linux app](linux-app.md), and later the Windows one, are this page
in a window of their own, without the server.

**Whoever can use the page can run commands on the machine.** So the page is for the owner alone, and
most of this design is about that.

```
browser  <-- WebSocket -->  servo web  <-- the messages of servo rpc -->  a host for each session
```

The owner approved the commands, the port, where it can be reached from, how a browser signs in,
what the first release holds, and the additions to other contracts, as below. A change to what
the owner sees or does goes back to them before it is built. Its screens are the Mac app's page
([ADR-0150](../adr/0150-the-mac-app-is-a-tauri-app.md)), and what that page does not have yet, such
as signing in, gets a mock first (`S735`).

## What is built

`servo web [--port N]` with signing in, the page, a second run that prints a new link, the password,
passkeys, `status`, `forget`, the signed-in browsers in the settings, and the panel with changes,
agents, and background jobs, and the pages of automations and workflows. Not yet: `start`, `stop`, the setting
for the port, Tailscale, phones, notifications, a line that says that the connection is lost, and
the preview of a hidden page.

`servo --help`, the completions, the docs, and the changelog leave it out until the owner makes it
public, together with the Mac app. The released binaries don't hold the page yet: `task mac:page`
builds it and the next `cargo build` packs it.

## Commands

```
servo web [--port N] [--tailscale[=PORT]]          serve until Ctrl+C
servo web start [--port N] [--tailscale[=PORT]]    keep it on, also after a restart
servo web stop                                     end it, and do not start it again
servo web status [--json]                          address, how it runs, and who is signed in
servo web forget <browser> | --all                 sign a browser out for good
servo web password [--remove]                      ask for a password on top of the link
```

```
$ servo web
Servo is at http://localhost:5470
Sign in:    http://localhost:5470/#7K3M-Q9TX-4HBC
            Works once, for 5 minutes. Run servo web again for another.
Ctrl+C ends it. Your sessions go on.
```

- **`servo web` while one runs** starts no second one. It prints the address and a new sign-in link,
  with a QR code when the address is one that a phone can reach, and exits `0`. That is also how a
  second browser is let in. A signed-in browser can show the same under `Settings`. When the flags
  ask for something else than what runs, it says so and exits `2`.
- **`start`** installs a launchd agent on a Mac or a systemd user unit on Linux, as
  [automations](automations.md#the-service) do. Whichever of the two features ships first builds the
  installer. It keeps the flags it was given, and a second `start` with others changes them. While a
  `servo web` runs in a terminal it refuses, names it, and exits `1`.
- **`stop`** ends it either way, and removes what `start` installed. Signed-in browsers stay known.
- **`status`** exits `0` when it runs and `1` when it does not. Each browser has a name, such as
  `Safari on iPhone`, the address it signed in at, who let it in, when it was last there, and
  whether it is there now. `--json` also says whether it has a passkey.
- **`forget`** closes the browser's connection at once, deletes its push address, and voids an open
  code. It also forgets every browser that this one let in, or a thief could stay by signing in a
  second. What it already told Servo to do is not undone. With no server running it works too.
- **All of them are refused for the agent** (`SERVO_BASH`).
- **They reach the running server** through a socket, `~/.servo/web/control.sock`, in the folder that
  only the owner and no command in the sandbox can open. A lock on `browsers.json` keeps a second
  server out. A server of
  another version understands at least `stop`, and the command says to use it.
- **It does not open the browser itself.** The link would stand in the arguments of a program, where
  every user of the machine can read it.
- **The service has the owner's environment**, read from the login shell when it starts, so that
  sessions started from a phone find the owner's tools and keys. After an update of Servo it starts
  again by itself, and pages connect again.

`"web": { "port": 5470 }` sets the port. It is user-only, and `--port` goes over it. A browser keeps
its sign-in for one address, so the port stays the same. When it is taken, `servo web` says so,
names the setting, and exits `1`. It never takes another by itself. `--port 0` takes any free one,
for a [shared computer](#security).

## Where it can be reached from

| From | How | Address |
|---|---|---|
| This computer | Always | `http://localhost:5470` |
| The owner's devices on Tailscale | `--tailscale` | `https://<machine>.<tailnet>.ts.net` |
| Another computer, over SSH | A tunnel, below | `http://localhost:<port of that machine>` |

- **Servo listens on loopback and nowhere else**, on `127.0.0.1` and `::1`. It takes both or
  neither, so that nobody else can answer for `localhost`, unless the machine has no IPv6. There is
  no flag for another address. On an ordinary network the page would travel unencrypted, or every
  browser would warn about its certificate, and a phone would refuse notifications.
- **Everyone signs in, from everywhere**, this computer included. What Tailscale says about who asks
  is not used, because any program on the machine could claim the same to Servo.

### Tailscale, later

The owner put this off on 2026-12-30, and phones with it. Until then the page is for this computer,
and for others through SSH. A phone on the same Wi-Fi was considered too, and waits as well: it would
need a certificate of Servo's installed on it, or a browser warning that anyone on the network could
use to pose as this computer. What follows is how Tailscale is meant to work once it is taken up.

- **`--tailscale` runs `tailscale serve`** for as long as `servo web` runs. Tailscale brings the
  encryption and a real certificate. Servo looks for it on `PATH` and in the Mac app of Tailscale.
- **It ends with Servo, also when Servo is killed.** A small process of Servo's own starts it, and
  ends it when the pipe between the two closes. Tailscale's `--bg` is never used, since it would go
  on after a restart.
- **Port 443 is used** unless another is named. When something is served there already, Servo says
  so and suggests `--tailscale=8443`. Another port is another address, so browsers sign in again.
- **The first time, it says that the machine's name becomes public.** Every certificate is in a
  public list. When the tailnet has no certificates yet, it shows Tailscale's own link for that.
- **Tailscale Funnel**, which would put the page on the internet, is refused: Servo asks Tailscale
  whether it is on for the port and does not start, and a request with Tailscale's mark for it gets
  a `403`.
- **When it fails while running**, Servo goes on serving this computer, tries again every 30
  seconds, and `status` says what is wrong.

Tailscale's manual and source were read for this, and nothing was tried, since it is not installed
on the machine this was written on. The refusal of a port in use, WebSockets through it, and
Funnel's mark have to be tried first.

### SSH

**Each machine has a port of its own.** A tunnel gives the other machine the address
`localhost:<port>` on the computer in front of the owner. If that is also where this computer's own
Servo is, the other machine can put a page there that stays, and uses the owner's sign-in later. So
over SSH (`SSH_CONNECTION`) `servo web` does not take the default port. It exits `2`, and says what
to run with a port that it picked:

```
$ servo web
Error: over SSH, Servo needs a port that no other machine of yours uses.
Hint: servo web --port 7612, and on the computer in front of you:
  ssh -o ExitOnForwardFailure=yes -L 127.0.0.1:7612:localhost:7612 -L '[::1]:7612:localhost:7612' <host>
```

Tunnel only to a machine that is trusted, on a port that is used for nothing else.

## Signing in

1. `servo web` prints a link with a code after the `#`. A browser never sends that part to a server,
   so it is in no log.
2. The page removes the code from the address bar and makes a key pair (ECDSA P-256), whose private
   half no script can read.
3. It opens a connection. Servo sends 32 random bytes, the **challenge**, and its own ID.
4. The page answers with the code, the public half, and a signature. Servo checks them, forgets the
   code, and keeps the public half with a name for the browser and **the address it signed in at**.
5. On each later connection there is a new challenge, and the page answers with its key's name and a
   signature. Before that nothing else is answered.

**What is signed** is a line of bytes that Servo builds by itself and compares: a fixed label with a
version, `sign-in` or `connect`, Servo's ID, the full address with scheme and port, the challenge,
and for `sign-in` the code and the public half, each with its length before it. A challenge belongs
to one connection and works once. The address, the connection's `Origin`, and its `Host` have to
agree, and a key is good only for the address it signed in at. The page keeps Servo's ID from the
sign-in and signs for no other.

- **There is no cookie and no token.** A cookie for `localhost` goes to every port of the machine,
  and a dev server that a session started could collect it. No cookie setting prevents that.
- **A program that can read the browser's files can take the key.** Chromium was tried, and keeps it
  there unencrypted. So the sandbox has to deny the browsers' folders, [below](#security).
- **A code** has 12 letters and digits (60 bits), works once, for 5 minutes, and only the newest one
  works. Each connection has one try. The code is on screen as well, because an iPhone keeps a page
  on the home screen apart from Safari, and the owner types it there.
- **A browser is forgotten** after 90 days without a visit, or when the owner says so. Safari itself
  throws a page's keys away after 7 days of use without a click on that page, unless it is on the
  home screen. The page says so when it is opened in Safari.
- **A private window** is signed out when it closes.
- **Servo keeps** the browsers, its ID, the port, and the push key in `~/.servo/web/`, mode `0600`
  in a folder of mode `0700`. The sandbox denies commands both reading and writing it, as for
  `trust.json`.

### What goes over the connection

It is a WebSocket at `/connect`. Every message at the door is one JSON text, at most 4 KiB, and all
bytes are base64url without padding.

| Who | Message |
|---|---|
| Servo | `{"challenge", "servo"}` |
| Page | `{"do": "sign-in", "code", "key", "name", "signature"}` or `{"do": "connect", "browser", "signature"}` |
| Servo | `{"password": {"browser", "left", "away"}}` when [one is asked for](#an-access-password), with the tries that are left and whether it was away |
| Page | `{"password"}` |
| Servo | `{"passkey": {"browser", "passkey", "challenge", "left"}}` when [that is asked for](#passkeys), with its ID and the tries for a password in its place. Without a password there is no `left` |
| Page | `{"passkey": {"client", "data", "signature"}}` as WebAuthn makes them, `{"password"}` when there is `left`, or else `{"code"}` |
| Servo | `{"welcome": {"browser"}}`, or `{"refused": <why>}` and the end |

- **Why** is `code`, `browser`, `password` (the last try was wrong), `passkey` (it was not used, or not that one), `unreadable`, `failed` (it could not be kept), or `full`.
- **What is signed** is these parts, each after its length as 8 bytes, the highest first: `servo web
  1`, `sign-in` or `connect`, Servo's ID, the address, the challenge, and for `sign-in` the code as it
  was sent and the public half as an uncompressed point. The signature is the 64 bytes that WebCrypto
  makes.
- **After the welcome** the connection carries lines as a pipe does, and a message is any part of
  them. The page sends at most 1 MiB at once and cuts longer lines. Servo sends binary messages of
  at most 64 KiB.
- **`/browsers` has the same door**, and behind it the page's settings ask for `{"do": "list"}`,
  `{"do": "link"}`, or `{"do": "forget", "browser"}`. The answer is `{"browsers", "password"}`, with
  whether there is a password, `{"link"}`, or `{"failed": <why>}`. A page cannot set the password.
  For its own browser it asks for `{"do": "passkey"}`, which is answered with `{"passkey":
  {"browser", "challenge"}}`, and then `{"do": "keep-passkey", "passkey": {"id", "key", "client",
  "data"}}` on the same connection, or `{"do": "drop-passkey"}`. Both are answered with the list.

### An access password

The owner can set a password that is asked for **on top of** the link, never in its place
([ADR-0160](../adr/0160-an-access-password-comes-on-top-of-the-link.md)).

- **It is asked for** right after a browser signs in with a link, and when a signed-in one comes back
  after 12 hours away. One that has a [passkey](#passkeys) is asked for that when it comes back, and
  the password can stand in for it.
- **Away** means that no page of the browser was connected. A page that stays connected is not asked
  again, nor is another one beside it. One that waits for the password is still away. A computer that
  slept for 12 hours was away too, although its connection held: Servo sees the gap since that page
  last was there. One that wakes by itself in between, as some do at night, was not away that long.
  The settings alone do not count as a page, and a
  connection of theirs ends after 5 minutes.
- **`servo web password`** sets it, from the terminal only, with at least 8 characters, typed twice
  and not shown. `--remove` takes it away, and whoever still waits to give it starts again. Setting one closes every open page, and all browsers are
  asked for it. It is never an argument, and both are refused for the agent.
- **Five wrong ones** and the browser is forgotten, with those it let in. A try is counted and kept
  before it is checked, so that cutting the connection gains nothing. A page has 5 minutes to give
  the password. Only a browser that a link let in can try, so nobody else can guess or lock the
  owner out.
- **Servo keeps** a salted PBKDF2 hash with 600,000 rounds in `~/.servo/web/`.
- **It does not help** against a program that runs as the owner outside the sandbox, nor on a
  connection that is not encrypted.

### Passkeys

A browser can have a passkey: Touch ID, Face ID, Windows Hello, or a security key. It is asked for
**on top of** the browser's own key, never in its place
([ADR-0176](../adr/0176-a-passkey-comes-on-top-of-the-browsers-key.md)).

- **It is asked for** when the browser comes back after 12 hours away, as [the
  password](#an-access-password) is. Whoever sets a new password has it asked for by itself once.
- **It is offered once**: after a browser signs in, and to one that already was signed in when it is
  next opened. Only where the computer or phone can check its owner by itself. `Not now` is final,
  and the settings can still add one, a security key included, or remove it.
- **When the passkey is gone**, the password stands in for it, with its five tries. Without a
  password, a new code from `servo web` does, not one from another browser, and the browser
  forgets the passkey and is offered another. A lost passkey never needs more than the terminal, and never less.
- **One for each browser.** A passkey belongs to the name `localhost` or the Tailscale name, and not
  to a port. So Servo asks for the one it keeps for this browser, by its ID, and reads the page's full
  address in what the browser signed. A dev server on another port can ask for the same passkey, and
  what it gets is refused here.
- **What Servo checks** is the kind, the challenge, the address, that no frame of another site asked,
  the name, that somebody was there and was recognized, and the signature (ES256 only). Each challenge
  belongs to one connection and works once. A new one is taken without proof of what kind of device
  made it, and the counter is not read, since passkeys that are synced leave it at zero.
- **Servo keeps** its ID and the public half with the browser. Nothing of a fingerprint or a face
  leaves the device.
- **What it is worth**: a phone that is unlocked in someone else's hand, and a copied key, open
  nothing once nobody used that browser for 12 hours. Until then they do, a copied key also while a
  page of that browser is open, and whoever goes on using either is not asked and can remove the
  passkey. `servo web forget` ends that. So the sandbox still has to deny the browsers' folders,
  [below](#security).

## What the server does

- **Over HTTP it gives only the page itself**: the same files for everyone, which hold nothing of
  the owner's. Everything else, files and pictures included, goes over the one signed connection. So
  there is no request that another site could make in the owner's name.
- **`Host` is checked first**: it has to be `localhost` with Servo's port, or the Tailscale name.
  That stops a site whose name was pointed at this machine. `127.0.0.1` is sent on to `localhost`,
  and anything else gets a `403`. A connection also needs the `Origin` that fits, or it is refused
  before it counts for a limit.
- **After signing in, the connection carries the messages of [`servo rpc`](rpc.md) unchanged.** The
  page is an app like the others. The server reads nothing in them.
- **A page that comes back starts again.** Phones cut the connection whenever the screen turns off.
  The page connects, opens its session anew, and puts the newest blocks in the place of the old
  ones, whose IDs are the same. An upload that was cut off is done again, and a list that a slash
  command had open is gone.
- **A message is never sent twice.** Each has an ID that the page made. The host keeps it with the
  message and answers a second one with what it said to the first. So the page can simply send again
  what got no answer, after a moment, a restart, or an hour.
- **A page that is gone has detached.** It never counts as a [lost
  terminal](detached-sessions.md#when-the-terminal-is-lost), whatever `on_disconnect` says, because
  a closed tab and a locked phone look the same. That holds when `servo web` itself is killed. Servo
  asks every 15 seconds whether the page is there, and the page says something empty every 10 by
  itself, since that question waits behind all that is sent over a slow line. One without a word for
  30 is gone. What Servo did only for that page ends with it: each session is left, and nothing is
  watched any more.
- **A page that nobody looks at is a preview.** After 60 seconds hidden, its sessions change from
  `surface` to `preview`, and back when it is shown. That counts as leaving, as with `/detach`, so
  `session.on_ask_detached` then applies. A host that only previews watch ends after its 10 minutes,
  and the page goes on showing the stored session.
- **Files are uploaded over the connection**, with the kinds and limits of [terminal
  attachments](terminal-attachments.md#what-can-be-attached). A browser tells no path, so a text goes as
  [all of its lines](terminal-attachments.md#lines-of-a-file) under `/uploaded/<name>`. A slow phone slows its own reading
  down, by the rule for a [slow client](detached-sessions.md#the-connection).
- **When Servo is updated** the page is older than the server. It keeps what is in the field, says
  so in one line, and loads itself again.

It needs these additions, which the Mac app can use as well:

| Where | Addition | Why |
|---|---|---|
| [`servo rpc`](rpc.md) | `folders.list` with `path?` | A browser cannot choose a folder on the machine. It answers the folders inside one, with which are repositories. Without a path it answers the projects of stored sessions and the home folder. It lists no files |
| `servo rpc` | `sessions.present` with `handle`, `as`, `in_view` | Changes a `surface` to a `preview` and back, and says whether the owner has it in view |
| `servo rpc` | `on_lost: "detach"` in `sessions.open` | A client that disappears has detached, whatever `on_disconnect` says |
| `servo rpc` | `event` and `attended` in each row of `sessions.watch` | `event` is the last [notification](visibility.md#notifications) that came due, with its kind, its fixed line, and its time. The host makes them already. `attended` says whether any surface is in view |
| [Session connection](protocols.md#session-connection) | `present`, with the same three | What the two above rest on. The terminal reports its focus with it |
| Session connection | `send_id?` in `send` and `steer` | As above. It is kept in the log with the message |

## The page

On a wide screen:

```
+--------------+-------------------------------------------+
| Search       |  Fix the parser                  $1.84    |
| + New        |  ~/servo  main   Sonnet  High   Manual    |
| Needs you    |                                           |
|  Billing     |   conversation                            |
| Working      |                                           |
|  API     12m |                                           |
| Finished     |                                           |
|  Docs        |  +-------------------------------------+  |
| ~/web        |  | message                             |  |
|  Login test  |  +-------------------------------------+  |
+--------------+-------------------------------------------+
```

On a phone the list and the conversation are two screens:

```
+----------------------+   +----------------------+
| Servo           [+]  |   | <  Fix the parser  = |
| Search               |   |----------------------|
|----------------------|   | The test fails       |
| Needs you            |   | because the parser   |
|  Billing export      |   | drops the last line. |
|  Run git push?    4m |   |  > 4 commands        |
| Working              |   |----------------------|
|  Rate limiter    12m |   | Run this command?    |
| Finished             |   |  git push origin     |
|  Docs cleanup     3h |   |  [ No ]  [ Once ] ... |
|                      |   |----------------------|
|                      |   | message          [^] |
+----------------------+   +----------------------+
```

- **It behaves as the [Mac app](mac-app.md)**, and that document has the rules: the [sidebar's
  groups](mac-app.md#the-sidebar), [the conversation](mac-app.md#the-conversation), and [being
  asked](mac-app.md#being-asked). Both draw the same [blocks](rpc.md#the-conversation-as-blocks).
  Below is only what differs. The sidebar groups by status first here, as drawn above.
- **A session has its own address**, `/s/<id>`, so it can be a bookmark, and several can be open in
  tabs. One that shows an agent has `/s/<id>/<agent>`, such as `/s/<id>/2.1`, and opens there again.
- **The browser owns many keys.** `Cmd+K`, or `Ctrl+K`, finds a session or starts one, in place of
  `Cmd+N`. `Return`, its variants, and `Esc` in the field work as in the Mac app. A card comes just
  before the field, so `Shift+Tab` goes to its `No`, in place of `Cmd+J`.
- **On a phone** `Return` starts a new line, and a button sends. While a turn runs there is a `Stop`
  button beside it, and holding the send button offers steering and queueing.
- **[The panel](mac-app.md#the-panel) is the same**: `Changes`, with comments on lines and undo, and
  `Agents`, each of which can be opened, messaged, and stopped, with the background jobs. On a phone
  the changes are in one column.
- **[Automations](automations.md) and [workflows](workflows.md)** have their pages beside the sessions,
  as in the Mac app. Only an automation's file cannot be opened from here.
- **`/quit` and `/detach`** go back to the list. Nothing opens in an editor.
- **A card is the same on a phone**: nothing can be pressed for 500 ms, the whole command is there,
  and a long one has to be read to its end before anything but `No` works. The keyboard closes when a
  card appears only if nothing is being typed.
- **A new session** needs a folder. The recent projects are offered, then `folders.list`, or a path
  that is typed.
- **It stays in one page.** What is a window of its own in the Mac app lies over the page here, and
  only a link to another website opens a tab.
- **What only an app on the same computer can do is not offered**: the owner's
  [terminals](mac-app.md), the item in the menu bar, and the quick window, with their settings.
- **`Settings` lie over the page**, which goes on under them. They have the pages of the app's window
  and `Browsers`, with the signed-in browsers and a link for another. `Esc`, the button, a click
  beside them, and the browser's Back close them. They are in the address, as `?settings=<page>`, so a
  reload keeps them.
- **The first start** goes through the same [steps](mac-app.md#the-window): a folder, trust, and a
  model provider.
- **On a home screen or in the Dock** it opens without the browser's frame.
- **It looks as the Mac app does**, since it is the same page. Screens that the app does not have are
  approved by the owner as a mock before they are built (`S735`). The
  drawings above say what is there, not how it looks.

## Notifications

- **They come through the push service of the browser's maker**, whether the page is open or not.
  They are off until the owner turns them on in that browser. On an iPhone the page has to be on the
  home screen first.
- **They come for what the terminal [would notify](visibility.md#notifications)**, with the same
  events, delays, and `min_work_s`. Nothing is sent while the owner has the session in view
  somewhere. A terminal that is open on the desk and not in front does not hold them back.
- **The computer that Servo runs on goes on notifying** in its own way, as
  [set](detached-sessions.md#while-nobody-is-attached). With notifications turned on in a browser on
  that same computer, the owner gets both, and `Settings` says so.
- **What it says** is the session's title and the fixed line, such as `Needs you: permission`. Never
  a command, a question, or an answer. A tap opens the session. Nothing can be approved from it.
- **The push service sees** which browser is sent something, when, and from which network address,
  and that all come from one Servo. The text is encrypted for the browser (RFC 8291) and always has
  the same length. The protocol asks for a contact, and Servo gives the address of its own
  repository, never the owner's.
- **Servo sends only to push services it knows**: the exact hosts of Apple, Google, and Mozilla, and
  the names under Microsoft's. Only `https`, on its own port, and following no redirect. The browser
  gives the address, so another one is refused.
- **They need `servo web` to be running**, best with `servo web start`.
- **One for each session.** A newer one takes the place of the older where the system allows it. One
  that was answered elsewhere can still be there, and a tap shows how things are now.
- **A service worker** is what receives them, since browsers have no other way. It does only this,
  and never answers for the page or keeps a copy of it.

Push over a Tailscale name on an iPhone should work and is not confirmed by anyone. It has to be
tried on a real one before it is promised.

## Security

| Who | What stops them |
|---|---|
| A website the owner visits | It has no key. `Origin` is checked, nothing answers across origins, and the page cannot be put in a frame |
| A name that is pointed at this machine | The `Host` check |
| Another port on this machine, such as a dev server | Keys belong to one port, and there is no cookie |
| Someone else on the tailnet | They get the empty page. They have no key and no code |
| A sandboxed command | Three rules, below |
| Text from a model, a file, or a web page | Markdown is drawn with no HTML. A strict content policy allows only Servo's own script. A picture from the network is a link. A link opens only `http`, `https`, and `mailto`, apart from the page and without saying where it came from. HTML and SVG are shown as text, and no file is opened as a page |
| A lost phone | `servo web forget`. Until then, only the phone's own lock, and after 12 hours away the passkey or the password |

**What the sandbox gains for this:**

1. `~/.servo/web` can be neither read nor written.
2. The folders of Chrome, Edge, Brave, Arc, Firefox, and Safari are in the default
   `sandbox.read_deny`, since a key can be copied from them. They hold cookies as well, so this is
   worth having before the web interface.
3. In every network mode the port can be neither listened on nor connected to. That matters in
   `open`, and in the others for a job that [may listen](executors.md#listening-on-this-computer).
   The rule is for every address (`*:<port>`), because one for `localhost` was tried and lets
   `::ffff:127.0.0.1` through. It covers the default port and those in `~/.servo/web/ports.json`,
   read for each command. `servo web --port` adds its port there once it listens on it, and it stays
   until the owner takes it out of the file. In `allowlist` mode the broker finds nobody at them,
   also when `localhost` is allowed.

   **A command that already runs does not get the rule for a port that is chosen later.** What
   follows is planned and not built, so choose a port while no command runs that you don't trust. Before
   Servo listens on a port that was not covered, it writes the port down and looks at the records of
   running commands, which gain the ports that each may listen on. While one of them could take the
   port, `servo web` refuses, names the job or the session, and says to end it or to use another
   port. A command that ran out of its process group is not in these records. `--port 0` is let
   through, since no later run uses the port or the keys of an earlier one.

**Whoever answers at the port while Servo does not can keep the page.** This was tried: a page that
another program served there once stayed in the browser, through a service worker, after the real
server was back. It could then use the owner's key. No header of Servo's can undo that, since its
page is never loaded. What is left of this:

- **Commands in the sandbox** are kept off the port, also while `servo web` is not running.
- **With `start`**, launchd or systemd holds the port, so a crash or an update leaves no gap.
- **What runs as the owner outside the sandbox** can do it, and needs no such trick: it can write to
  a session's log or let itself in ([detached sessions](detached-sessions.md#security)). So can
  everything when there is no sandbox.
- **Another account on the same computer** can do it while `servo web` is off. On a computer shared
  with someone who is not trusted, `--port 0` takes a new port each time, and each run needs a new
  sign-in. The Tailscale name is not affected, as long as Servo runs `tailscale serve` only while it
  holds the port.

More rules:

- **Every signed-in browser is the owner**, with all rights. There are no roles.
- **The page cannot tell a false Servo at its own address.** The signature protects against being
  passed on from another address, and against nobody who serves the page itself.
- **Limits**: 20 connections that have not signed in, each for 10 seconds, where a new one takes the
  place of the oldest, and as many of known browsers that still have to give the password. 32 pages.
  100 browsers. Only a page that is in counts as there.
- **The headers** of every answer: a content policy of `default-src 'none'` with Servo's own script,
  font, manifest, worker, and connection, its styles and those that the page writes into itself, as in the
  Mac app, and pictures of its own and from `blob:`;
  `frame-ancestors`, `base-uri`, and `form-action` of `'none'`; `nosniff`; `Referrer-Policy:
  no-referrer`; and same-origin opener and resource policies. No answer allows another origin.

## How it is built

- **A crate of its own, `servo-agent-plugin-web`**, that depends only on the SDK, behind a feature
  `web` that is on by default as `tui` is. The server is `axum`, which only tests use today.
- **It is not a `Frontend`**, whose contract is one session in one terminal. The CLI starts the
  server and gives it one `servo rpc` for each page, which runs in the same process behind a pipe.
  The server knows nothing of sessions. In a build without the feature, `servo web` says so and exits
  `2`.
- **The page is that of the Mac app**, `app/page`, with a `Host` of its own in `src/host/web.ts`
  ([ADR-0150](../adr/0150-the-mac-app-is-a-tauri-app.md)). What only a browser shows is in
  `src/web.tsx`: signing in, choosing a folder, and the addresses of sessions.
- **The page is React and TypeScript**, built with Vite, in `app/page`. Its types come from the
  [schema](rpc.md#messages). Each block is drawn by itself, so a reply that streams does not draw
  the rest again.
- **The built files are in the binary**, compressed, about 2.4 MB with gzip. Diagrams, fonts, and
  file icons are most of it. They are not in git. `task build`
  makes them. A plain `cargo build` without them works, and `servo web` then says how to make them.
  So does `cargo install --git`.
- **A release builds the page once**, and all four [binaries](distribution.md#how-a-release-is-made)
  and the published crate hold those files, so `cargo install servo-agent` needs no Node. The crate
  names them in its `include`. Cargo was tried, and refuses such a crate, because files that git
  ignores count as changes. So `scripts/publish-crates.sh` first checks by itself that nothing else
  has changed, builds the page, and only then passes `--allow-dirty`.
- **Two latest versions** of Chrome, Edge, and Firefox, and Safari 26 or later.
- **Its checks run in CI** only when the page, the crate, or the protocol changes, within the 10
  minute cap.

## What comes later

[Canvases](canvases.md) (`F68`, `F165`): pages that the model makes and panels from
plugins, in the same place as in the Mac app. What a [browser canvas](browser.md) did is listed in
the conversation and not shown, since a page cannot hold a browser. They add one file, `/frame`,
whose `frame-ancestors` is `'self'`.

## Failure modes

| What happens | What the owner sees |
|---|---|
| The port is taken | `servo web` names the port and the setting, and exits `1` |
| A command that started before could take a newly chosen port | `servo web` names it and exits `1` |
| Tailscale is missing, signed out, or refuses at the start | What to do, and exit `1`. As a service, or later on, Servo keeps serving this computer and `status` says what is wrong |
| The connection is lost | A line in the page. It tries again after 1, 2, 5, and then every 10 seconds, and at once when it is shown. An attempt that hangs for 5 seconds is dropped. What was loaded can be read, and the field can be typed in |
| `servo web` ends, or is killed | The same. Sessions go on |
| The code is wrong, used, or too old | `This link no longer works. Run servo web for a new one.` It does not say which |
| The browser was forgotten, or threw its key away | The sign-in page, with a field for a code |
| The passkey was not used, or is not the one | `The passkey wasn’t used. Try again.`, with the other way in beside it |
| The device makes only passkeys that Servo cannot read | It says so, and the browser goes on without one |
| No WebCrypto, or no storage for the key | Which browsers work |
| A session's host crashes, a folder is gone, a project is not trusted | As in the [Mac app](mac-app.md#failure-modes) |
| The push service refuses | It is tried again for an hour. When the browser has withdrawn, push is turned off for it and `Settings` says so |

## Performance targets

None of these is measured yet.

| Metric | Target | Measured by |
|---|---|---|
| `servo web` started to its address printed | p95 at most 200 ms, without Tailscale | End-to-end test |
| The page opened to the list of 2,000 sessions, on loopback | p95 at most 1 s | Browser test |
| A tap on a session to its newest blocks, when its host runs | p95 at most 300 ms on loopback | Browser test |
| Added to each piece of a reply by the server, against `servo rpc` alone | p95 at most 2 ms | Criterion bench |
| Scrolling 10,000 messages on a laptop | No frame over 32 ms at the 99th percentile | Browser test |
| Back after a screen lock of 30 seconds | p95 at most 1 s on loopback | Browser test |
| Memory of the server with 3 pages and 10 sessions | At most 80 MB, the hosts left out | End-to-end test |

## Testing

End-to-end tests run a real `servo web` with a scripted model, and a real browser for the page
(Playwright, with Chromium, Firefox, and WebKit).

| Area | Cases |
|---|---|
| Journey | From `servo web` in a terminal to a signed-in page, a new session, a message, a steer, an answer, an interrupt, and the same session in the terminal, on a wide screen and on a phone's |
| Sign-in | A code used twice, after 5 minutes, after a newer one, and guessed; two tabs at once; a signature for another address, another server, another port, and an old challenge; a key used at another address than its own; anything sent before signing in; a forgotten browser with an open page, and one that it had let in; no secret in any log, address, or argument |
| Passkeys | Made and used for another address, port, name, or challenge; without a check of the owner; asked for after 12 hours, not with a page open, and after a sleep; the password and a code in its place, and neither when it may not be; offered once |
| Reach | Each wrong `Host` and `Origin`; one of the two loopback addresses taken, and no IPv6; a rebinding name; Funnel on; forged Tailscale headers; `servo web` killed while Tailscale serves; the default port over SSH |
| Sandbox | A command that reads `~/.servo/web` or a browser's folder, writes a browser to it, connects to the port, and listens on it, in every network mode, with `localhost` allowed, through `::ffff:127.0.0.1`, and with a port given only by `--port`; a port chosen while a job runs that may listen on it, by the mode `open` and by name |
| Content | HTML, script, SVG, and style in a reply, a title, a file name, and a command; links of each kind; a picture from the network; hidden and direction characters |
| Connection | Lost in the middle of a send, an answer, and an upload; the same message sent again after 10 seconds, after 10 minutes, and after `servo web` was killed; two messages with the same text; a slow phone; an update while something is typed; a page hidden for 30 seconds and for 2 minutes with a question, for each `on_ask_detached` and `on_disconnect` |
| Commands | Each with one running and none, as a service and not; a second start with other flags; after a restart of the machine; Tailscale missing, signed out, and with its port in use |
| Push | Each event; nothing while the owner looks on; a terminal open and not in front; a browser that withdrew or was forgotten; an address that is not a push service, and a redirect. By hand on an iPhone and an Android phone for each release that changes it |
| Access | Everything by keyboard; VoiceOver and TalkBack; larger text; reduced motion; light and dark; a phone held sideways |
| Build | `cargo build` without the page; a published crate with it; the page's size |

## Decisions

| Decision | Why |
|---|---|
| Loopback only, with Tailscale or SSH in front | The owner's choice. They bring encryption and a name, and no port is open on a network |
| A one-time link, then a key in the browser | The owner's choice ([ADR-0084](../adr/0084-the-web-interface-signs-in-with-a-key.md)) |
| The first release is sessions and conversations | The owner's choice. It is of use sooner, and the terminal shows changes meanwhile |
| All of it fits a phone | The owner's choice. Answering away from the desk is the main reason for a phone |
| `servo web`, `start`, `stop`, and `status` | The owner's choice. `forget` is added, because a lost phone has to be shut out from a terminal |
| Running `servo web` again gives a link | One command to remember, and none more to learn |
| Push from the first release, off by default | The owner's choice. It is the one thing that involves another company |
| React | The owner's choice. Most libraries, and what coding agents write best |
| The Mac app's page and look | The owner's choice. One page to build and to learn |
| A password only on top of the link | The owner's choice ([ADR-0160](../adr/0160-an-access-password-comes-on-top-of-the-link.md)) |
| A passkey on top of the key, after 12 hours away | The owner's choice, in place of an hour ([ADR-0176](../adr/0176-a-passkey-comes-on-top-of-the-browsers-key.md)) |
| One WebSocket for everything | Browsers allow six ordinary connections to a server across all tabs, and a cookie would be the only way to guard a picture's address |
| Hidden pages are previews | A tab that is open behind others would otherwise keep a question waiting as if someone were there |
| A message has an ID, and nothing is replayed | One small addition makes a phone safe after any break. Keeping the connection's state would cover only short ones |
| Port 5470 | The owner's choice. It is below the ports that macOS and Linux hand out for a while, where another program could be given it by chance |
| The port stays the same | The owner signs in once. The risk is another account on the same computer, which has `--port 0` |
| Notifications only through push | One way for every device, in place of a second that works only while a page is open |

## Out of scope

- **Listening on a network address**, and serving over the internet.
- **A relay run by Servo.** There is no server of Servo's, and nothing passes through anyone else's
  but the push service.
- **More than one person**, and browsers with fewer rights.
- **Editing files**, and accepting or rejecting changes (`F115`).
- **Working without a connection.** The page shows what it had loaded.
