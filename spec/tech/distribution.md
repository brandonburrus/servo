---
type: Technical Spec
title: Distribution and updates
description: "Release binaries, the install script, servo update, automatic updates, servo uninstall, and the daily version check: how each file is built, checked, and put in place, and what is never replaced."
tags: [spec, tech, release, cli]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Distribution and updates

**Status**: Approved by the owner on 2026-12-24. All of it exists but the parts marked planned. Used since 0.20.0-rc.1 · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F75`, `F76`, `F173`, `F205`) · **Decisions**: [ADR-0081](../adr/0081-release-binaries-built-in-ci.md), [ADR-0014](../adr/0014-local-releases-with-the-release-skill.md), [ADR-0121](../adr/0121-merging-the-release-pull-request-releases.md), [ADR-0133](../adr/0133-the-owner-can-have-updates-installed.md)

`cargo install servo-agent` needs a Rust toolchain and takes minutes to compile. So each release also
holds binaries. A script installs one, `servo update` replaces it with a newer one, and `servo uninstall`
removes it. `cargo install` stays.

The owner approved the file names, the release order, the commands, flags, and exit codes, the config
key, and the messages below.

## What a release holds

| File | Holds |
|---|---|
| `servo-<version>-aarch64-apple-darwin.tar.gz` | `servo`, `LICENSE.md`, and `README.md`, for Apple silicon |
| `servo-<version>-x86_64-apple-darwin.tar.gz` | The same, for Intel Macs |
| `servo-<version>-aarch64-unknown-linux-musl.tar.gz` | The same, static, for Linux on arm64 |
| `servo-<version>-x86_64-unknown-linux-musl.tar.gz` | The same, static, for Linux on x86_64 |
| `SHA256SUMS` | One line for each archive, as `sha256sum` prints it |

A binary has the default features and the `dist` profile. The workflow sets the variable
`SERVO_RELEASE_BUILD` while it compiles, and the build script turns it into a mark in the binary that
says it is a release binary, as it does with `SERVO_TARGET`. A running Servo never
reads the variable. A build from source has no mark.

## How a release is made

The [release skill](../adr/0014-local-releases-with-the-release-skill.md) prepares one pull request, in any clean checkout: the version, the changelog,
and what `scripts/prepare-release.py` does (archived docs, manifests, golden log). [Merging it](../adr/0121-merging-the-release-pull-request-releases.md)
starts the rest, which runs on GitHub:

1. `.github/workflows/tag-release.yml` creates the GitHub release as a **draft** on the release commit, then the tag, and starts
   `.github/workflows/release.yml` on that tag (`scripts/release-steps.py start`).
2. Two jobs build one Linux target each, and [three make the Mac files](#where-each-is-built). Each file runs its `--version`. Next to them, three share the crates and check that each compiles from its package,
   alone (`scripts/publish-crates.sh --preflight 1/3`), after making sure that crates.io knows each of them, and one builds the
   [Python package](#the-python-package) and runs a script with it.
3. The next job writes `SHA256SUMS`, attests the five files, and uploads them to the draft. It then checks that the draft holds exactly
   the five files, that each archive matches its checksum, and that each has an attestation for this repository and commit
   (`scripts/release-assets.py check`).
4. The run waits for the owner to approve the environment `release`. Then it publishes the crates (`scripts/publish-crates.sh --ci`), through
   [trusted publishing](../adr/0114-crates-are-published-by-the-release-workflow.md). A job beside it, behind the same approval, publishes the Python package.
5. The next job checks the draft again and publishes it, then starts `.github/workflows/docs-pages.yml` for the tag
   (`scripts/release-steps.py publish`).
6. The last job comments the outcome on the release pull request, also when a job failed.

- **Nobody sees a release without its files.** A draft is not public and is never the latest release.
- **Nothing final happens before the binaries exist.** crates.io versions cannot be taken back, so
  they come after the build.
- **A fault should show before the tag.** The same builds and the checks of the crates run, and upload nothing, when a
  `release/v*` branch is pushed and on a pull request that changes the workflow or the install script.
  Each archive is also installed with that script, except the one for Intel Macs, since the script rightly gives that
  runner the other file. Only the attestation and the upload wait for a real tag.
- **A build that fails by accident is run again** on the same tag. A fault in the code or the
  workflow needs a new version, since a tag is never moved. The draft is deleted, and that version
  number is never published anywhere.
- **`cargo install` gives the new version some minutes before `servo update` does**, while the
  crates are published one after another.
- **The crates job runs in the GitHub environment `release`**, whose settings can ask the owner to approve it.
  crates.io trusts that name and the name of the workflow file, for each crate, and gives the job a token
  that ends with it. Another place cannot publish without a token of the owner's.
- **A release candidate publishes its crates too**, as `<version>-rc.<n>`. `cargo install servo-agent` does not pick
  one unless it is named, and like any version it cannot be taken back.
- **A new crate** needs the owner's approval and a first version that the owner publishes by hand, since trusted
  publishing cannot create a crate. The preflight and the crates job stop before any upload when one is missing.
- **Resuming.** Failed jobs are run again on the same tag, and each makes only what is missing: the draft, the tag, the
  crates that are not published, the public release. A tag that names another commit stops the release before anything is made.
  A run that nobody approves ends after 30 days, and can be started again by name on the tag.
- **Workflows start each other by name**, because what a workflow pushes or publishes with its own token starts none.
- **Published files cannot be swapped.** The repository has GitHub's immutable releases turned on,
  which locks the files and the tag when a release is published. The skill opens no release pull request while
  the setting is off, and the job that publishes fails when the published release is not immutable.
- **The page of the [web interface](web.md#how-it-is-built)** is planned to be built once, in a job of its own, for all four binaries.
- **The apps add files to this.** The [Mac app](mac-app.md#getting-and-updating-it) is planned to add one and the
  [Linux app](linux-app.md#getting-and-updating-it) two, built and checked in the same way. The upload then waits for
  all of them.
- **The workflow holds no secret** until the [Mac app](mac-app.md#getting-and-updating-it) ships.
  From then on it signs the macOS files with the owner's certificate, which is in a protected
  environment that opens only for a release tag, after the owner approved the run
  ([ADR-0082](../adr/0082-native-mac-app-over-servo-rpc.md)).
- **The jobs that may write compile nothing.** The upload has `contents: write`, and `id-token: write` with
  `attestations: write` for the attestation. Publishing the release has `contents: write`, and `actions: write` to start the docs
  deployment. The comment has `pull-requests: write`. Every action is pinned to a commit.
- <a id="where-each-is-built"></a>**Where each is built.** Each Linux file on a runner of its own processor. The macOS files are
  compiled on Linux, one job each, and linked in one job on an Apple silicon runner, where the Intel one starts under Rosetta.
  - A hosted Mac took between 6 and 14 minutes to compile the same code, and the account has five Macs for everything.
    Linking takes seconds, and is all that needs Apple's linker and SDK, whose license keeps them on a Mac.
  - `scripts/mac-link.py compile` gives `rustc` a linker that only keeps what it is handed, and `link` hands that to the real one.
  - `ring` is the only C code in the build. Clang on Linux compiles it without system headers, in the mode `ring` has for that.
    The job opens an encrypted connection with each linked binary, because `--version` would not use it.
- **The macOS files load five frameworks only when they are used**: Security for the keychain, and AudioToolbox,
  CoreAudio, Foundation, and CoreFoundation for voice. `scripts/mac-link.py` passes `-delay_framework` to the linker for each,
  which saves each start 1 to 2 ms on an M1 Pro. A build from source does not, because older linkers refuse the option.
  macOS before 15 is expected to ignore it and load them at the start (not tested).
- **The `dist` profile builds for size (`opt-level = "s"`), with one codegen unit and no LTO**, which
  keeps an archive within its [limit](#performance-targets). A build job may take 15 minutes, the owner's
  exception to the 10 minute cap of [quality](quality.md). Each group was built from nothing on one machine:

  | Machine | Setting | Build | Binary | Archive |
  |---|---|---|---|---|
  | 10-core M1 Pro, for Apple silicon | Full LTO, one unit | 7m 26s | 25.2 MiB | 12.5 MiB |
  | The same | Thin LTO, 16 units | 2m 53s | 34.7 MiB | 15.2 MiB |
  | 4-core Linux, for x86_64 | Thin LTO, 16 units | 5m 22s | 45.4 MiB | 18.9 MiB |
  | The same | No LTO, 16 units | 3m 35s | 46.2 MiB | 19.0 MiB |
  | The same, version 0.18.1 | No LTO, 16 units | 5m 18s | 76.5 MiB | 30.5 MiB |
  | The same | For size, 16 units | 4m 13s | 61.4 MiB | 24.2 MiB |
  | The same | For size, 4 units | 4m 11s | 55.0 MiB | 21.9 MiB |
  | The same, version 0.34.0 without the web page | For size, 4 units | 6m 03s | 90.9 MiB | 34.3 MiB |
  | The same | For size, one unit | 7m 05s | 79.5 MiB | 30.5 MiB |
  | The same | `opt-level = "z"`, one unit | 6m 32s | 77.3 MiB | 28.7 MiB |

  Building for size did not change the first frame (18 and 19 ms) or a keypress (3.5 and 3.6 ms) in three
  runs of the TUI bench.

  On GitHub's runners 0.18.1 did not finish for a Mac in 10 minutes with `opt-level = 3`. With `s` and 4 units
  the jobs took 10m 42s for Apple silicon, 11m 35s for Intel Macs, 5m 17s for Linux on arm64, and
  5m 58s for Linux on x86_64, with archives of 19.6 to 21.9 MiB.

### The Python package

[`servo_workflow`](workflows.md#the-python-helper), the module that workflow scripts import, is also the package
[`servo-workflow`](https://pypi.org/project/servo-workflow/) on PyPI, for completion in an editor and to try a script by hand.

- **One file.** `plugins/workflows/pyproject.toml` packages `src/servo_workflow.py`, the file that is compiled into Servo.
  A run always uses Servo's own copy, never an installed one.
- **It has the version of the workspace**, which `scripts/set-release-version.py` sets. PyPI writes a candidate as `1.2.3rc1`,
  and `pip` does not pick one unless it is asked to.
- **PyPI trusts `release.yml` and the environment `release`**, as crates.io does, so there is no token to keep. The job that
  publishes checks out and builds nothing.
- **It never holds up a release.** The crates and the GitHub release do not wait for it. When it fails, the comment on the release
  pull request says so, and running the failed jobs again skips a file that PyPI has.

### The npm package

[`servo-agent-sdk`](https://www.npmjs.com/package/servo-agent-sdk) on npm is the [SDK for TypeScript](agent-sdk.md#in-typescript). It brings `servo` with it, so that whoever builds
an agent installs one thing.

- **One name with a version for each platform.** `1.2.3` is the SDK, and `1.2.3-linux-x64` is a package with `servo` from the archive of that
  platform. The SDK has those as optional dependencies under names of their own (`npm:servo-agent-sdk@1.2.3-linux-x64`), and npm
  installs the one whose `os` and `cpu` fit. `@openai/codex` does the same.
- **Each has a tag of its own**, such as `linux-x64`, so that only the SDK is ever `latest`. A candidate is `next`, and a patch of an older
  version `stable-1.2`.
- **It has the version of the workspace**, as the Python package has, and `scripts/npm-packages.py` packs and publishes it.
- **A release installs the packed SDK** in an empty project, checks its types there, and runs an agent on the `servo` that came with it.
- **npm trusts `release.yml` and the environment `release`**, so there is no token to keep. It never holds up a release, and run again it skips what npm
  has.

### The SDK on PyPI

[`servo-agent-sdk`](https://pypi.org/project/servo-agent-sdk/) on PyPI is the [SDK for Python](agent-sdk.md#in-python), which brings `servo` too.

- **A wheel for each platform.** `scripts/python-packages.py` builds the package once, and puts the `servo` of each archive in a copy with the tags of its platform. The
  programs for Linux need no library, so one wheel is for both glibc and musl.
- **There is no source distribution**, because `pip` would take it where no wheel fits, and it would have no program.
- **A release installs the wheel** in an empty environment and runs an agent on the `servo` that came with it.
- **It is trusted and published as `servo-workflow` is**, in a job of its own, so that one goes out when the other does not.

## The install script

```
curl -fsSL https://getservo.dev/install.sh | sh
curl -fsSL https://getservo.dev/install.sh | sh -s -- --version 0.13.0 --dir ~/bin
```

The script is `docs/public/install.sh`, served by the [docs site](docs-site.md). It is written for a
plain POSIX `sh`, and needs `curl`.

1. It finds the system and processor. A shell that runs under Rosetta gets the Apple silicon file.
2. It downloads the archive and `SHA256SUMS` of the newest stable release, or of `--version`.
3. It checks the archive with `sha256sum` or `shasum`, and unpacks only `servo` under a temporary
   name in `--dir`, `~/.local/bin` by default.
4. It runs the new binary's `--version`, then renames it into place, which is one step.

- **It never uses `sudo` and edits no file but the binary.** When the folder is not on `PATH` it
  prints the line to add, for the shell in use.
- **It warns when another `servo` comes first on `PATH`**, and names it.
- **It refuses a folder where Cargo installed Servo**, and says to run `cargo uninstall servo-agent`
  first. Otherwise Cargo would go on claiming a file it did not make.
- **A failure changes nothing** and exits `1`: the old binary stays, and nothing is left behind. A wrong
  argument exits `2`. A release without a file for the system gets the matching `cargo install` command.
- **It ends with** `Installed servo 0.13.0 to ~/.local/bin/servo. Run servo to start.` The first start
  opens the [guided setup](provider-setup.md) when no model is configured.
- **A download that is cut off runs nothing**, because the last line of the script starts it.

**On macOS the binary has no Apple signature** until the [Mac app](mac-app.md#getting-and-updating-it) ships, which
brings one for both. Neither the script nor `servo update` is affected,
since macOS marks only what a browser or a similar app downloads. For a file from a browser the docs
give the one command that removes the mark. macOS may also ask again for access to the keychain
after an update, as it does after `cargo install` today, because it tells unsigned programs apart by
their contents.

## `servo update`

| Command | What it does |
|---|---|
| `servo update` | Installs the newest stable release |
| `servo update --check` | Reports the running and the newest version and changes nothing. Exits `0` when it is current and `7` when there is a newer one |
| `servo update --version <v>` | Installs exactly that release, a release candidate included. An older one asks first |
| `--yes` | Answers that question for a script |
| `--json` | Prints one object: `current`, `latest`, `update_available`, `installed_by` (`release`, `cargo`, `app`, or `source`), and `updated`. It never asks, so an older version needs `--yes` |

`--check` with `--version` is a usage error.

1. It asks `github.com` for the newest release by the address that `releases/latest` leads to. That is
   never a draft or a release candidate. When the running version is the same or newer, as with a
   release candidate, it is current.
2. It downloads `SHA256SUMS` and the archive for the target this binary was built for, checks the
   archive, and reads the one regular file named `servo` out of it. Any other entry is ignored, and
   one over 200 MiB is refused. The file is written next to the running binary under a random name
   that must not exist yet, and only the owner can read, write, and run it.
3. It runs the new binary's `--version` for at most 10 seconds and compares the answer.
4. It gives the new file the old one's permissions and renames it into place.

- **The old binary stays until the rename**, which is one step. Any failure before it removes the
  temporary file and changes nothing else. So does `Ctrl+C`, which exits `130`.
- **A link is followed**, so the file it leads to is replaced and the link stays.
- **Only HTTPS to GitHub.** A redirect anywhere but `github.com` and `githubusercontent.com` is
  refused. A download is at most 100 MiB and 5 minutes. Proxy settings are honored as elsewhere.
- **Open sessions move to it** the next time they are idle ([detached
  sessions](detached-sessions.md#moving-to-a-new-version)), and go on with the version they run when
  the installed one is older. The command says how many there are.
- **Refused for the agent** (`SERVO_BASH`), and left out of its help.
- **Refused in a `!` command too**, with `Run servo update in another terminal`. There `servo` is the
  session's own copy of the program, and the sandbox does not let it write to the real one.

### What is not replaced

| Installed by | How Servo knows | What it says |
|---|---|---|
| Cargo | The folder above the binary's has a `.crates.toml` that lists `servo-agent` | `Servo was installed with cargo. Update it with: cargo install servo-agent --locked`. The command names `--version` when one was given, and `--root` when the folder is not Cargo's own. A second line says to repeat any feature options used before |
| The [Mac app](mac-app.md#carrying-servo) (planned) | The file that the links lead to is inside the app. Changing it would break the app's signature | `This servo belongs to the Servo app. Update the app` |
| The [Linux app](linux-app.md)'s package | It is `bin/servo` beside the package's updater in `lib` | `This servo belongs to the Servo app, and is updated with it`. A second line has the command that does, `sudo /usr/lib/servo-agent-app/update` |
| A build from source, or a copy of what Cargo installed | No release mark | `This servo was built from source, so there is nothing to update` |
| Anything, in a folder Servo cannot write | The folder refuses a temporary file | `Servo cannot write to <folder>. Update it the way it was installed` |

Cargo is checked first. `--check` answers for all of them as it does for any other, and names what to
run. Without it each exits `2` and changes nothing.

## `/update`

| Command | What it does |
|---|---|
| `/update` | Installs the newest stable release, as `servo update` does |
| `/update auto` | Says whether [automatic updates](#automatic-updates) are on |
| `/update auto on`, `/update auto off` | Turns them on or off in the user config |

- **It runs in the terminal's process**, not in the session's, which runs from a copy. The model has no way to it.
- **It keeps the version that runs.** Before the program is replaced, the terminal makes the
  [copy](detached-sessions.md#versions-and-updates) that its sessions are started from, so a `/new` after the update still runs the
  terminal's version.
- **It asks the installed program for its version first.** When that is the newest already, as after an update from another terminal, it
  says to start `servo` again and downloads nothing.
- **`Esc` cancels it**, and the installed program stays.
- **What is [not replaced](#what-is-not-replaced)** is named with the command to run, and `auto on` is refused for it. `auto off` always works.
- Refused in a terminal that was started from a session's own shell.

## `servo uninstall`

| Command | What it does |
|---|---|
| `servo uninstall` | Lists what goes and what stays, asks, and removes the binary and, once there are any, the services Servo installed (planned) |
| `--data` | Also deletes what Servo made in its home, and its secrets in the keychain |
| `--dry-run` | Prints the list and changes nothing |
| `--yes` | Answers the question for a script |

- **The owner's data stays by default**: config, sessions, and secrets. The last line names the folder.
- **Services go first** (planned), so nothing starts again on its own: those of [automations](automations.md) and the
  [web interface](web.md).
- **`--data` deletes only the files and folders that Servo makes, by name**, and then the home if nothing else is in it. `SERVO_HOME`
  can name any folder, the owner's home included. Links are not followed. Exported sessions stay, since they
  are named by title and cannot be told from the owner's own files.
- **The program goes last**, after the secrets, the worktrees, and the home. A step that fails stops the rest and
  exits `1`, so the command can be run again.
- **Open sessions are stopped first**, working or not, with or without `--data`. A warning before the question
  says how many there are, and a yes, or `--yes`, agrees to it. Each host is ended as
  [`servo session stop`](detached-sessions.md#leaving-and-coming-back) does. A process that has a session and is
  no host, such as a `servo run`, gets `SIGTERM`, and `SIGKILL` when it still has the session after 10 seconds.
  Its number comes from the lock that it holds. What a killed one left running is stopped too. If one cannot
  be stopped, or another is opened meanwhile, nothing is removed and the exit code is `1`. With `--data` the
  home is read again afterwards, so work that a stopped agent left in a worktree stays.
- **Declining exits `1`**, and having nobody to ask exits `2` and names `--yes`.
- **A worktree that holds work is never deleted**, also with `--data`: changes that are not committed,
  commits that are on no other branch, or a lock. They are in Servo's home by default, so what stays is listed.
- **What Cargo or an app installed is left to them**, as for [an update](#what-is-not-replaced). The services
  and data are handled, and the command for the rest is printed.
- Refused for the agent, and in a `!` command, which `SERVO_SOCKET` tells apart.

## The daily check

```jsonc
"update": { "check": true }   // user config only
```

- **It runs only when a terminal starts**, in the background after the first frame, at most once in
  24 hours. A terminal left open does not look again. It never runs in `servo run`, in a session
  host, for the agent, or in a build from source.
- **It makes one request**, for the same address as `servo update --check`. It sends the program
  name `servo` and nothing about the owner, the version, or the session. GitHub sees the network
  address, as it does for any visit. It waits at most 10 seconds.
- **The result is kept** in `cache/update.json` in Servo's home: when it was tried, what was found,
  and when the line was last shown. The time is written before the request and under a lock, so an
  unreachable network is also tried once a day, and two terminals make one request. A time in the
  future counts as none. Only a well-formed version is ever shown. Under the `macos` sandbox
  commands cannot write there.
- **When there is a newer version** the terminal shows one line, at most once a day: `Servo 0.13.0
  is available. Update with servo update`, or with the cargo command when Cargo installed it. It is
  not in the session's log, and the model never sees it.
- **A check that fails says nothing**, also with automatic updates on. `servo doctor` shows what the last one found and when, beside
  its version line, and makes no request.

## Automatic updates

```jsonc
"update": { "auto": true }   // user config only, off by default
```

`/update auto on` writes it in the user config.

- **The daily check installs what it finds**, in the background and with every step of [`servo update`](#servo-update). It is
  the same request at the same time, so it runs at most once in 24 hours, when a terminal starts, and never in `servo run`, in a session
  host, or for the agent.
- **It looks also when `update.check` is off**, since turning it on asks for that.
- **Only a newer stable release**, and only over a release binary. For Cargo's the daily line stays as it is, when `update.check` is on.
- **The open sessions move to it** as after `servo update`. One line says `Servo was updated to 0.22.0. This session moves to it the next time it is idle`. A terminal that [stays](detached-sessions.md#moving-to-a-new-version) ends it with `Start servo again to use it`.
- **One that fails changes nothing**, names the reason and `servo update` in one line, and is tried again a day later, when a terminal starts.
- **It gives way to another update.** The second finds the lock and leaves the program alone.
- **A terminal that ends in the middle** can leave a file named `.servo-update.<random>` beside the program. The next update removes
  those that are over an hour old.

## What this trusts

- **A checksum proves the file is the one in the release, not who made it.** Both come from GitHub.
  Someone who takes over the GitHub account can publish a release that every `servo update` accepts.
  The owner chose this over a signing key. Immutable releases keep an existing version from being
  changed, and an attestation lets anyone check by hand which commit and workflow built a file: `gh
  attestation verify <file> --repo brandonburrus/servo`. With automatic updates on, nobody looks before it is installed.
- **The install script is trusted as the docs site is**, and is served over HTTPS only.
- **No config key names where updates come from**, so neither a project nor a user file can redirect
  them.

## Failure modes

| What happens | What Servo does |
|---|---|
| No network, or GitHub answers with an error | `servo update` says so and exits `1`. The daily check says nothing |
| The checksum differs | Removes the download, exits `1`, and says that the file does not match the release |
| The new binary does not start, or reports another version | Removes it and exits `1`. The old one stays |
| No file for this system in that release, as for one made before `F75` | Says so and names the cargo command |
| `--version` names a release that does not exist | Exits `2` and names it |
| An older version, and nobody to ask | Exits `2` and names `--yes`. The question says that an older Servo cannot open sessions that a newer one wrote in a newer format, and does not start with a config key it does not know, such as `update.check` before `F76` |
| Two updates at once | The second finds the lock, in Servo's home, and exits `1` |
| The disk is full | The temporary file is removed and nothing else changes |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| Checking, unpacking, and replacing, without the download | p95 at most 2 seconds | End-to-end test with a local server |
| Added to the first frame by the daily check | 0 ms | The TUI bench |
| An archive | At most 35 MiB | The release workflow |

## Testing

Tests must cover every row, end to end where they need the whole program. They are the acceptance test for
`F75`, `F76`, and `F173`. They use a local server in place of GitHub, through a build of the test binary and
never through a setting.

| Area | Cases |
|---|---|
| A release | The whole order on a release candidate; a resume at each step, also with a draft that lacks files; the workflow: five files, each checksum, each attestation, each static binary starting in a bare container; a job that fails and is run again; the workflow refusing to publish crates for a draft that lacks a file; a crate that crates.io does not know; and the skill refusing to publish with immutable releases off |
| The script | Each of the four targets; Rosetta; `--version` and `--dir`; a wrong checksum; no checksum tool; a folder Cargo installed to; a cut-off script; a folder not on `PATH`; another `servo` first on `PATH`; `dash` and `bash` |
| `servo update` | Newer, current, older with yes, no, and nobody to ask, and a release candidate; `--check` and `--json` in each; a link; a redirect to another host; an archive with other entries, a link, or a path in place of `servo`; in a `!` command; every row of Failure modes leaves the old binary running; an idle terminal opens its session in the new version, and one in which something is typed stays |
| Not replaced | The Mac app's copy, through the link in `~/.local/bin`; Cargo in its default folder and in another root, with the right command; a copied binary; a build from source; a folder that cannot be written; refused for the agent |
| `servo uninstall` | Each option; yes, no, and nobody to ask; a session open in a terminal and in a run, both stopped, and one that has to be killed; a home with files that are not Servo's, links, and exports; a worktree with changes, with commits of its own, locked, and with neither; Cargo and a build from source; a folder that cannot be written |
| `/update` and automatic updates | Newer and current; on, off, and shown; Cargo and a build from source; the check turned off; a wrong checksum; a `/new` after the program was replaced, also in a terminal that had only joined a session; what a killed update left |
| The daily check | Once in 24 hours, also when it fails, with two terminals, and after the clock went back; the line once a day; off in config; refused in a project file; none in `servo run`; `servo doctor` makes no request |

## Decisions

| Decision | Why |
|---|---|
| CI builds the binaries, from the tag | The owner's choice. A clean machine builds them, and an attestation ties each to its commit |
| The binaries are built before the crates are published | A crates.io version cannot be taken back. A failed build then costs a version number and nothing else |
| The release is a draft until its files are checked | `servo update` would otherwise find a version with nothing to download |
| The workflow publishes the crates | The owner's choice. No crates.io token is stored anywhere, and a release does not depend on one machine |
| The program for each platform is a version of the one npm package | One name to hold and to trust, where a package for each platform needs five, each set up by hand before its first release. A script that downloads `servo` after the install is refused by many package managers, and fails without a network |
| The Python helper is on PyPI too, published by the release | The owner's choice. An editor cannot find the copy inside Servo, and one version for both says which belong together |
| Checksums, and no signing key | The owner's choice. There is no key to keep or lose. [What this trusts](#what-this-trusts) says what it leaves open |
| Each install is updated by what installed it | The owner's choice. Replacing Cargo's file would leave Cargo wrong about its version |
| The daily check is on by default | The owner's choice. One request a day, and one key turns it off |
| Automatic updates are off by default | The owner's choice ([ADR-0133](../adr/0133-the-owner-can-have-updates-installed.md)) |
| `update.check` and `update.auto` are user-only | A project must not decide whether the owner's machine makes a request, or what is installed on it |
| An archive of up to 35 MiB, not 30 | The owner's choice, when 0.25.0 for Intel Macs was 74 KiB over 30. Packing with `xz` would ask Linux users to have it installed |
| 15 minutes for a release build job | The owner's choice, over splitting each Mac build into two jobs that pass a gigabyte between them |
| `7` for an available update | A script can tell it from an error (`1`) and from today's codes |
| Release binaries are built for size, without LTO | Version 0.18.1 did not finish on a hosted Mac in 10 minutes otherwise. Thin LTO took half as long again for an archive of the same size. Full LTO took 2.6 times as long as thin for an archive 2.7 MiB smaller |
| No Apple signature yet | It needs a paid developer account. [ADR-0081](../adr/0081-release-binaries-built-in-ci.md) says when to look again |

## Out of scope

- **Homebrew and other package managers** ([PRD](../PRD.md#out-of-scope)), and Windows (`F120`).
- **Updating while no terminal is opened**, which would need a service.
- **Keeping the previous binary.** `servo update --version` brings it back.
