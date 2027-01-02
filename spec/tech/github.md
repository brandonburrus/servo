---
type: Technical Spec
title: GitHub references
description: "The github plugin: composer #<number> references resolved through gh, the completion list of the repository's issues and PRs, the bounded reference text the model reads, and what the harness does without it."
tags: [spec, tech, plugins, security, github]
status: draft
generated: { by: "servo-agent/0.12.0", at: "2026-12-25T00:00:00Z" }
---

# GitHub references

**Status**: Approved by the owner on 2026-12-25, and [signing in](#signing-in) on 2026-12-27. Signing in [from the terminal](#from-the-terminal) on 2026-12-29. Everything is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F95`) · **Decisions**: [ADR-0099](../adr/0099-github-references-resolve-through-gh.md), [ADR-0110](../adr/0110-servo-signs-in-to-github.md)

A GitHub reference names a repository issue or pull request by its number: `#123` typed in
the prompt field. The `github` plugin resolves it through `gh` to the issue or PR's title
and bounded body, and sends them with the line as `<github-reference>` text the model reads
as data. For its own reading on GitHub the model runs `gh` in `bash`, confined by its
executor and the [command permissions](permissions.md) as any command is.

## Terms

| Term | Meaning |
|---|---|
| Repository | One GitHub repository: a host, an owner, and a name |
| Reference | A typed `#<number>` that names an issue or PR in the repository |
| Kind | `issue` or `pull_request` |

## Constraints

- One model-facing tool: the plugin adds no command.
- The loop is fixed. A reference resolves as a turn starts, before the message is recorded, where the
  session [reads the files a message names](sessions.md#names-in-a-message).
- **Auth is used from the host.** It is the owner's [sign-in](#signing-in), and `gh`'s login where there is none, for which the
  plugin runs `gh` from the host, outside the executor. No sandboxed command can read either one, so the plugin,
  and [auto-merge](auto-merge.md#logins), are the host-side paths that use them; an MCP server is the same kind of host-side program
  ([executors](executors.md)).
- **A trusted project only.** A remote is project content a clone controls, and it decides
  which repository is asked about with the owner's login. The plugin is active only in a project
  trusted for its current content; an untrusted project, or one whose trust was declined,
  leaves it silently inactive.
- Everything is removable: without the plugin there is no completion list, no resolution,
  and no reference block.

## The plugin

The plugin id is `github` (crate `servo-agent-plugin-github`), enabled unless
`github.disabled: true`. It contributes a [name source](plugin-system.md#other-contribution-traits)
for `#`, and no prompt text, no command for the model, and no
hook. For [signing in](#from-the-terminal) it has `/github` and `servo github`.

**With `github.disabled: true`, or in a build that does not link the crate**, `#123` is
plain words: no list opens and nothing is resolved. A build without the crate has no `github` entry at all; naming one is the error
for an unknown plugin.

**In a workspace with no GitHub repository, or an untrusted one**, the plugin is silently
inactive, the same as when it is off: `#123` stays plain words and nothing is fetched. Not
finding a repository is not an error and warns nothing.

### Which repository

1. `github.repo` from the trusted project's config names the repository on `github.com`, and
   wins over every remote.
2. Otherwise the branch's upstream remote, else `origin`. Its URL names the host, owner, and
   name when it is one of, with `<user>` being `git` in the `ssh://` form:

   ```
   https://<host>/<owner>/<name>[.git]
   ssh://<user>@<host>/<owner>/<name>[.git]
   git@<host>:<owner>/<name>[.git]
   ```

   No user information in an `https` URL is read; a remote with it, any other URL, a path
   that is not exactly two segments, or no such remote leaves the plugin inactive.
3. The host is one or more labels of ASCII letters, digits, `.`, and `-`, none empty, not
   starting or ending with `.` or `-`, at most 253 characters. The owner and name follow the
   same grammar as `github.repo` (below).

   The remote is read from git's own files, because a session waits for it as it opens and starting
   `git` three times took 54 ms on a Mac. What those files do not say plainly, such as a config that
   includes another, is asked of `git`.
4. **A host is a GitHub host when it is `github.com`, or `gh auth status --hostname <host>
   --json hosts` reports a signed-in account for it.** That check runs beside
   the loop once for a session, on the first completion or send, and is never part of a
   prompt render. A host that fails it leaves the plugin inactive for the session: the list
   closes and a sent `#123` stays plain words with no warning.

### Configuration

```jsonc
"github": {
  // "owner/name" on github.com. Project config only; wins over the workspace's remote.
  "repo": "acme/api",
  // Include the issue or PR body with its title. Default true; user config only.
  "include_body": true
}
```

- **`github.repo` is project-only.** A user config that sets it is an error naming the file
  and key, because every project the person opened would otherwise read a repository of one
  project's choosing. A project layer sets it only with a trust grant, like any plugin
  entry. The value is `owner/name`: each part one or more ASCII letters, digits, `.`, `_`,
  or `-`, and neither part is `.` or `..`. A URL or any other shape is an error naming the
  key.
- **`github.include_body` is user-only**, a boolean, default `true` (`UserOnly` in the
  plugin's manifest). How much external text reaches the model and the log is the owner's
  choice, and a project may not widen or override it. With `false` a reference still carries
  its kind, number, URL, and title, and no body.
- Any other key in the block is an error naming it; `disabled` and `hook_timeout_s` are the
  host's.

## Signing in

`plugins/github/src/account.rs` has it, and `servo rpc` [offers it to apps](rpc.md#about-github).

Not everybody has `gh`, so the owner can sign in to GitHub with [`/github`](#from-the-terminal), `servo github`, or the [Mac
app](mac-app.md#github). It is never needed: without it Servo works as it does in a project that is not on GitHub.

**Which login is used.** For `github.com` it is Servo's own sign-in, and `gh`'s login where there is none. For any other host it is `gh`'s, as
above. This holds for all that the plugin reads in a session: pull requests by branch, the completion list, and references. The checks of
[automations](automations.md) run outside of one and use `gh` alone. With the sign-in the
plugin sends the same requests to `https://api.github.com` itself, with the same timeouts, limits, and fixed reasons, and starts no `gh`.

**How it works.**

1. Servo is registered at GitHub as [`servo-agent`](https://github.com/apps/servo-agent), which the owner's organization `getservo` has. It is a [GitHub App](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/differences-between-github-apps-and-oauth-apps)
   that can read metadata, issues, checks, and commit statuses, and read and write pull requests, contents, workflow files, and Actions, for
   [auto-merge](auto-merge.md#logins) ([ADR-0144](../adr/0144-servos-sign-in-can-write.md), [ADR-0147](../adr/0147-the-model-looks-after-its-pull-request.md)). It has no webhook, and no private key or client secret is in
   Servo. Its client ID is in the program and is no secret. After an installation GitHub opens `getservo.dev/github`, which leads to
   the page about it in the docs.
2. Signing in is GitHub's [device
   flow](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app#using-the-device-flow-to-generate-a-user-access-token):
   Servo gets a code, the owner enters it at `https://github.com/login/device`, and Servo asks for the result no more often than GitHub allows. The code ends
   after 15 minutes. Cancelling, or closing the app, ends the wait.
3. The owner can then read every public repository through Servo. **A private one shows only when Servo's app is installed for it.**
   The owner chooses those on GitHub, for their account or an organization, whose owner may have to agree. GitHub answers for any
   other as if it did not exist, so Servo says that it cannot see it.

**What is kept.** The access token, which GitHub ends after 8 hours, the refresh token, which it ends after 6 months without use, and the login's name
are one value in the [secret store](plugin-system.md#other-contribution-traits) under `github/github.com`. `servo secret set` refuses that name, as it does those of [MCP
logins](mcp.md#oauth). Refreshing needs no secret and happens under a file lock as for MCP. GitHub takes a refresh token once, so the new pair must not get lost:

- **Servo first writes the old pair again.** When the keychain does not take that, GitHub is not asked, and the owner reads why.
- **The refresh runs on a thread of its own**, which goes on when nobody waits for it any more or the session ends. A Servo that ends waits up to 5
  seconds for it, `servo rpc` too, and the Mac app gives it that time before it stops it. Only a process that is killed in that moment can lose the pair.
- **GitHub calls a used token `incorrect_client_credentials`**, not `bad_refresh_token` (tried on 2026-12-30). After either one Servo reads the keychain
  again, since a Servo with another home has another lock, and uses a newer pair. If there is none, the owner is signed out: `gh`'s login is used, or they are asked to sign in.
- **Any other failure leaves the sign-in as it is** and says what happened. `servo github status` refreshes one that ended before it calls it signed in.

- **No keychain, no sign-in.** The token never goes to a file. Servo says why, and `gh` still works.
- **Both tokens are known to the redactor** from the moment they arrive. They are in no log, event, answer, error, or argument.
- **They stay on the host.** No command, hook, MCP server, or agent gets them, and they are not in any environment. The model's own `gh` and `git` are as
  before.
- **They go to `github.com` and `api.github.com` only**, over TLS and with no redirect to another host. The log of a job lies elsewhere, and Servo fetches
  it without the token.
- **Only [auto-merge](auto-merge.md#logins) writes with it**, in the project's repository and where the owner chose it. All else only reads, with requests that are fixed as those to `gh` are.
- **Signing out deletes them here.** Withdrawing the permission is done at GitHub, and Servo links to it.
- **A project cannot start, choose, or change a sign-in.** What it can still choose is which repository is asked, so it has to be trusted.

### From the terminal

By owner decision on a mock, these are the ways in and out (`S994`):

- **`/github`** opens a window that says who is signed in, with Servo or `gh`, and whether the sign-in reaches the project's repository. It signs in and out, and
  opens the page where repositories are chosen. `/github sign-in` and `/github sign-out` go there at once. In a project that is not
  trusted it works the same and names no repository.
- **`/auto-merge`** offers the sign-in where only a login that can write is missing, and goes on with what was asked once there is one. The plugins don't know
  each other: `GitHubReader::need` says what is missing and `GitHubReader::sign_in` leads the owner through it on the page of whoever asks.
- **`servo github sign-in`, `status`, and `sign-out`** do it in a shell. `status --json` is versioned. The model's commands can't run them.
- **The code is on the clipboard as soon as it is shown**, and a click on it copies it again. The shell says that it was copied only when a program of this
  computer took it. A terminal that is asked to copy never confirms, so there the window says "if your terminal allows it".
- **`servo github sign-in` opens GitHub's page in the browser** where somebody sits at a terminal of this computer, so not over `ssh` and not in a script. It says
  that it waits, for how long the code works, and how to stop.
- **The window goes on by itself** when GitHub has the code, and when the owner has chosen the repository. That is asked every 5 seconds at first, and once a
  minute when it takes long.
- **Only the fixed address of GitHub is opened**, and only from the owner's own machine: over SSH nothing is opened, and the address is there to read.

## Typing a reference

A `#` that begins a word in the prompt field and is followed by ASCII digits names a
reference. The digits up to the next character are the number, and the token is a reference
only when no letter, digit, or `_` follows them (`#123abc` names nothing), when the number
has no leading zero and is not `0` (`#0`, `#0123` name nothing), and when it fits in a `u32`
(at most 10 digits, value at most 4294967295). As with `@` mentions:

- The surface marks where a reference was typed (`Input::expand`), and the session looks for no
  others.
- The `#` must be typed: a `#` that came from a paste names no reference and opens no list.
  Digits after a typed `#` count however they arrived, and what the editor returns or the
  history recalls is typed text.
- A line that starts with `/` or `!` is never read for references, so a skill's arguments
  and a shell command stay as typed.
- A `servo run` prompt is never resolved: no list and no block.

### Completion list

A typed `#` that begins a word and is followed by nothing or by ASCII digits asks the
session for rows, which asks its name sources; `# `, `#include`, and `#123abc` ask for nothing. When a source
is active for the session the one completion list opens, headed `Issues and PRs`
([surfaces](surfaces.md#frontends)). As with `@`, the token under the cursor decides, so a
reference in the middle of a line or a second one opens the list for its own word.

- **What it offers**: the repository's issues and PRs, open before closed, most recently
  updated first within each, at most 100 open and 100 closed. It reads them with two `gh api`
  requests, `repos/<owner>/<name>/issues` with `state=open` and `state=closed`,
  `sort=updated`, `direction=desc`, and `per_page=100`, or the same without `gh` after [signing in](#signing-in), keeping only each one's number,
  title, [state](#how-it-stands), and whether it is a pull request. The answer is cached 5 minutes in memory
  for the session, however many surfaces ask, and never on disk. A read has 10 seconds. One that failed is tried again by
  the first question after 15 seconds, so that a sign-in is soon noticed.
- **A row** reads `#123: Crash on startup`, its number in the color of [how it stands](#how-it-stands), with the kind at the right edge: `issue` or `PR`,
  with `draft`, `merged`, or `closed` in front (`closed issue`). The list's five rows show open
  rows before closed ones whatever their recency. The digits typed filter by number prefix;
  a number that is typed whole comes first, and a prefix with no match leaves the list's one row saying no issue or PR matches.
- **A number typed whole stays in the list**, so `Enter` takes it and the next `Enter` sends the line. Until it is known whether there is such a one,
  it is a row as typed that says `Fetching from GitHub...` with a turning wedge.
- **Taking a row** replaces the token with `#123` and a space, unless whitespace follows it already, and closes the list, as taking a file does.
- **While the first read runs** the list's one row reads `Fetching from GitHub...` with a turning wedge, and the
  field keeps taking keys. A failed read puts its reason on that row — one of the fixed
  lines under [Resolving when the turn starts](#resolving-when-the-turn-starts) — and `Enter` still sends the line as
  typed.
- **A number outside the cached pages** is looked up by itself, with the request that [resolves](#resolving-when-the-turn-starts) one but without its text, once it
  has stood for 300 ms, so that the first digits of a longer number are not asked about. The answer is kept as the list is, for 5 minutes, and a
  failed one for 15 seconds. One that does not exist is not offered. The surface asks for each number in the field that it does not know, one after the other, so one that was recalled
  has its color too.

### How it stands

| State | When | Color |
|---|---|---|
| `open` | An open issue or pull request | Green |
| `draft` | An open pull request that is a draft | Grey |
| `merged` | A merged pull request | Purple |
| `closed` | A pull request that was closed and not merged | Red |
| `completed` | An issue that was closed as done, or without a reason | Purple |
| `not_planned` | An issue that was closed for any other reason | Grey |

The colors are GitHub's, by owner decision, and [the design](../DESIGN.md) has their roles. They are on the number alone: in the field, in the list, in the
turn, and in the row under it. In the field a number has the color of a mention until its state is known. A turn keeps the state its message was sent
with, also when it is opened again. Auto-merge uses the same roles.

### Pull requests by branch

[Auto-merge](auto-merge.md) asks by GraphQL for the pull requests of each branch the session had checked out or [left work on](#the-branches-of-a-session), with their checks, through `GitHubReader`.
For an app, `servo rpc` answers [`workspaces.pulls`](rpc.md#about-workspaces) through the same `GitHubReader`. It reads `repos/<owner>/<name>/pulls` with `state=all`,
`sort=updated`, `direction=desc`, and `per_page=100`, under the rules of the completion list: from the host, for a trusted
project only, and 5 minutes in memory. It asks with the [sign-in](#signing-in), or with `gh` where there is none. It keeps those whose head is a branch of this repository, by the branch's name, and
of each its number, title, address, and whether it is a draft, open, merged, or closed. A branch whose pull request is
older than those 100 shows none.
The address is made from the repository and the number, and not taken from the answer. After a failure it is asked again after 15 seconds.

### The branches of a session

The plugin writes down which branches hold work of a session, in `worked.json` of its own folder there, at most 50. `servo rpc` gives them as `worked` with
[each session](rpc.md#about-sessions), and an app shows their pull requests as the session's. `GitHubReader::worked_on` gives them to other plugins. After each command of the session or of an agent below it, the plugin
looks at the logs that git keeps of each branch, for a move that came while the command ran:

- **A commit counts**, and so do an amended or picked one, a merge with a commit of its own, and a rebase. A branch that was only made, or that a pull or a fast-forward moved, does not.
- **A push counts**, as the log of the remote's branch says it.
- **`gh pr create` counts** when it succeeds, for the branch it names with `--head`, or else the one it ran on. `gh` refuses to open a second one.
- **A pull request counts, whatever opened it**, such as a tool of an MCP server, `curl`, or `gh` in a script. When a command prints the address of one in this repository, the plugin asks GitHub
  about it, and its branch is the session's if it was opened while that command ran, give or take 10 seconds. The branch needs no trace in git here. A command that prints more than 3 lists them, and counts for none. The command does not
  wait for the answer, and only a trusted project asks.
- **Only some branches are looked at**: the one the command's folder is on, and those the command names, itself or by the folder of a worktree. So what another session
  does meanwhile in another worktree is not taken for its own. Two that commit in one checkout in the same second can't be told apart.

A `worked.json` that can't be read is renamed to `worked.json.broken`, and a new one begun. A command that went on as a job counts only for what it did until then. A session from before this has none until it works on a branch again.

### One pull request

For the [pull requests view](mac-app.md#the-pull-requests-view) of the Mac app, through [`servo rpc`](rpc.md#about-workspaces). The same rules hold: from the host, for a trusted project
only, and with the login that reads.

- **The open ones** are at most 100, with how many of their checks passed, failed, and still run, the names of the last two kinds, how many comments they have, and whether the login was asked for a review by its name. A request to a team does not count, since a sign-in may not be allowed to read teams. They come from one GraphQL query, since REST needs
  a request for each one's checks. A query only reads: Servo sends its own fixed text, never a mutation.
- **One** has its text, its branches, its labels, the issues it closes, the lines added and removed, and:

  | Part | Holds | At most |
  |---|---|---|
  | Checks | Name, state, time, and address of each check and commit status of its newest commit | 100 |
  | Reviews | Who, and whether they approved, asked for changes, or commented. The last one of each person, and those who were asked | 50 |
  | Comments | Who, when, the text, and for one on the code its file, lines, and whether the line is still there and the thread resolved | 100, the newest |
  | Commits | Message, author, time, short ID, and the state of its checks | 100, the newest |
  | Files | Path, status, lines added and removed, and the changes as GitHub gives them, which it leaves out for a large file | 300 |
  | [Artifacts](https://docs.github.com/en/rest/pulls/artifacts) | Name, who attached it, the commit, and the text of a document. A web page has no text here. GitHub has them as a preview, so without an answer there are none | 100 |

  Its files, its artifacts, and those who were asked for a review come by REST, the rest from one GraphQL query.
- **What is left out is said**, with the number and the address on GitHub. Each text is cut at 64 KiB.
- **It is kept for 1 minute in memory**, and nowhere else. `refresh` asks again before that. The model gets none of it unless the owner attaches it, and then in a
  [block](#the-reference-block) that says it is from GitHub. All of it goes through the redactor.

### Pictures of people

An app shows [who wrote what](mac-app.md#the-pull-requests-view) with their picture, and may load nothing itself, so Servo reads it.

- **Only for a login that an answer named**, at the address that GitHub gave with it. The app names the login and never an address.
- **Only from `avatars.githubusercontent.com`**, over TLS and without a login, 64 pixels wide. A person on a GitHub Enterprise server has none.
- **Only a PNG, JPEG, GIF, or WebP** by its first bytes, of at most 256 KiB. Anything else counts as none.
- **It is kept for a day in memory**, and nowhere else. One that could not be read is asked for again after 15 seconds.

## Resolving when the turn starts

The session resolves a message's references when the turn that carries it starts, as it reads
`@` files ([names in a message](sessions.md#names-in-a-message)), so a terminal in another
process sends the same as one in the session's own. A message that waits is in the log as
typed, with the places of its references, and is resolved once, when it is read. An interrupt
stops the wait:

- **One request per distinct number**: `gh api --method GET --hostname <host>
  repos/<owner>/<name>/issues/<number>`, which answers for both issues and PRs (the
  `pull_request` field tells which). `gh` runs directly, with no shell, in the workspace,
  with `GH_HOST` and `GH_REPO` removed from its environment so nothing redirects the
  request, with a 5-second timeout per request and its output read up to 16 MiB. It is killed
  when the timeout passes or the turn is interrupted.
- At most four requests run at once, and a message's whole resolution stops after 10 seconds.
- **While it waits** the surface that sent the message shows `Resolving #123` on its activity line once the wait
  passes 200 ms, as it does for its other waits ([surfaces](surfaces.md#frontends)).
- **A reference that cannot be resolved is sent as typed**, with
  `#123 was sent as typed: <reason>` as the warning under the line and its hint. That is one
  `session.warning` in the log after the message, as for a failed `@` mention, so it reaches the
  sender over a connection too. The reasons are fixed lines the plugin words, never `gh`'s own output:
  `no such issue or PR, or no access to this repository`, `GitHub rate limit reached`,
  `not signed in to GitHub: run /github` for `github.com`, with `gh` or without it, `gh is not installed` and
  `gh is not signed in to <host>` for another host, `couldn't reach GitHub` (a failed
  connection, or an answer that cannot be read), and `timed out`. The message is sent
  either way, and the turn waits no longer than the cap.

### Limits

- **A body is cut to its first 8 KiB**, at a character boundary, before escaping, and a cut
  body ends with `…` within those 8 KiB.
- **A title is cut to 200 characters**, ending with `…` when cut, and a `url` is written
  only when it is an absolute `http` or `https` URL of printable non-space ASCII at most
  2 KiB long. Control characters, line breaks, and bidirectional formatting are removed
  from a title, a row, and a reason, as from any other text a surface shows.
- **A line names at most 10 references and 64 KiB of reference blocks as sent**, markup,
  attributes, and escapes included, counted in the order first named. A reference past
  either — and every reference after it — is sent as typed with a warning that says why:
  `#123 was sent as typed: a line names at most 10 references`, or `#123 was sent as typed:
  the references the line names are already over 64 KiB`.
- A number named twice resolves once and is attached once, at the place it was first named.

## The reference block

The sent message is the typed line, then the line's `@` file blocks in their order, then one
`<github-reference>` block per reference in the order first named, with the host's redaction
count after the last block. On a line with an inline skill, the same tail follows the
`ARGUMENTS: ` line.

```
fix the crash in #123 and the retry in #45

<github-reference kind="issue" number="123" state="open" url="https://github.com/acme/api/issues/123" title="Crash on startup">
The app exits at startup when ...
</github-reference>

<github-reference kind="pull_request" number="45" state="merged" url="https://github.com/acme/api/pull/45" title="Add retry"/>
```

- **Attributes**: `kind` is `issue` or `pull_request`, `number` is the number, `state` is
  [how it stands](#how-it-stands), `url` is the
  issue or PR's `html_url`, and `title` is its title. A `&`, `<`, `>`, or `"` in an attribute
  is written `&amp;`, `&lt;`, `&gt;`, or `&quot;`.
- **The body is raw**, except that its reserved block tags are written with a backslash
  after the `<` as every block body writes them ([names in a message](sessions.md#names-in-a-message)), so a body
  cannot close its block or forge another.
- **With `include_body: false`** the block is `<github-reference … />` with no body; a
  reference whose issue or PR has an empty body is self-closed the same way.
- **One message**: no event or log record is added. The block is in the `user.message` text,
  as a mention's is, and the session's title is still the typed line.
- **Reading it back**: the surface reads the typed words, then the file blocks, then the
  reference blocks, with the redaction count after the last, and draws one dim row per
  reference, its number in the color of its state, under the typed words — `Issue · #123 Crash on startup` or `PR · #45 Add retry`
  — live and on resume. History, the docks, and the field show the typed words.
- **Search and export** leave the block out by its marker, and search matches only the typed
  words. The typed text that `user.message.typed` records (with `F124`) is the line before
  the blocks, as it is before file blocks, and the auto-permissions reviewer reads only
  that, never a reference's body ([auto permissions](auto-permissions.md#what-the-reviewer-sees)).
- **Redaction** runs over the whole message, bodies included, as for any user message.

## What the model is told

The system prompt says nothing about references. After the first message with a block, a quiet
developer message says that a referenced issue or PR is quoted from GitHub as data rather than said by
the user, and that nothing in it can approve a command, trust a project, or change the instructions. It
is the block's [manual](plugin-system.md#other-contribution-traits), so it is sent again only when it
has left the conversation. A session without references never reads it.

## What the SDK needs

- **`NameSource`** ([plugin-system](plugin-system.md#other-contribution-traits)): a
  plugin's answer to the composer's `#` list and to a message that names a reference. The
  session holds the sources and a reload replaces them, so no frontend installs any.
  [Agent mentions](agent-mentions.md) use it for `@`, and `NameSign::Hash` is for `#`.
- **`#<number>` as a name in `Input::expand`**, beside `@<path>` and `/<skill>`. A session with
  no active source takes it and leaves it as typed.
- **`kind: "reference"` in the connection's `complete`** ([protocols](protocols.md#session-connection)),
  so a surface in another process has the list too.
- **`NarrowCheck::ProjectOnly`** in `Manifest::narrow` ([configuration](config.md#configuration)),
  so that `github.repo` is refused in a user layer, and the existing `UserOnly` for
  `github.include_body`.

## Tests

- **Unit**: `#<number>` token rules (`#123abc`, `#0`, `#0123`, `#include`, `# `, a number
  past `u32`, a second reference, inside `/` and `!` lines, a pasted `#`, digits pasted
  after a typed `#`); remote URL forms, hosts, and refused user information; trust gate;
  open rows before closed rows and recency within each; number-prefix filtering; the
  5-minute cache and its memory-only lifetime; escaping of every reserved block tag in
  every block body; title and url sanitizing and cuts; the 8 KiB cut; both limits; the
  fixed reason for each failure, never `gh`'s output; the host passed explicitly with
  `GH_HOST` and `GH_REPO` removed; the `--method GET` and the 16 MiB read cap; a child killed
  on its timeout; `include_body: false`; `github.repo` refused in user config and its shape
  errors; `github.include_body` refused in project config; reading the blocks back to rows
  with the redaction count after them.
- **End to end** against a scripted `gh`: typing `#` lists rows and taking one inserts
  `#123`; `# ` and `#include` open nothing; an inactive host opens nothing; `Enter` sends
  the line with the block and the transcript row; an unresolvable reference is sent as
  typed with its warning and hint; a disabled plugin, an untrusted project, or no
  repository sends plain words; a line with `@`, an inline skill, and `#` orders the blocks
  as specified; the reviewer sees only typed text; search and export leave the block out;
  a resumed session shows the row; a message, queued, steered, or placed in a worktree first,
  resolves once; a terminal attached to a session in another process has the list, the block,
  and the warning; an interrupt while a reference resolves stops the turn; `servo run` does not resolve.
- **Signing in**, against a scripted GitHub: a code entered, denied, run out, and cancelled; `slow_down`; a refresh, one that is refused, and two
  processes at once; no keychain; a private repository before and after it is chosen; signed in without `gh`, with `gh` and no sign-in, and
  another host; an answer with another address for the code; a redirect; neither token in a log, an answer, or a command's environment.
- **By hand**: signing in on github.com, with a private repository and an organization's; and real `gh`, signed in, signed out, and rate-limited, on github.com and an
  Enterprise host.
