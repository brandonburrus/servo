---
type: Technical Spec
title: GitHub Action
description: "The GitHub Action: running a Servo task in a workflow, who may start it, what it can reach on a runner, and how its answer and changes get back to the repository."
tags: [spec, tech, ci, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# GitHub Action

**Status**: Built, not released · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F156`) · **Decisions**: [ADR-0051](../adr/0051-stop-kind-and-plugin-cli-verbs.md), [ADR-0081](../adr/0081-release-binaries-built-in-ci.md), [ADR-0162](../adr/0162-the-action-keeps-servo-apart-from-its-job.md)

`servo run` works in a workflow by itself, but everyone has to install Servo, pass a key, read exit
codes, and work out what a model on a runner can reach. The action does the first three and has safe
defaults for the fourth. It runs a task the workflow's author wrote, and nothing more.

## Using it

```yaml
permissions:
  contents: read

jobs:
  servo:
    runs-on: ubuntu-latest
    cache-mode: none
    outputs:
      changed: ${{ steps.servo.outputs.changed }}
      artifact: ${{ steps.servo.outputs.artifact }}
    steps:
      - uses: actions/checkout@v7
        with: { persist-credentials: false }
      - id: servo
        uses: getservo/servo-action@v0.28.0
        with:
          task: Find the flaky test in this repository and fix it.
          model: anthropic/claude-sonnet-5-6
          api-key: ${{ secrets.ANTHROPIC_API_KEY }}
          max-cost: "2"
```

- **The version of the action is the version of Servo.** `@v0.28.0` installs Servo 0.28.0, and there is
  no input for another one. `@v0` names the newest release, and `@v1` will from Servo 1.0 on.
- **It installs the [release binary](distribution.md)** for the runner, checked against its
  checksum, into the runner's temporary folder. Linux and macOS runners work. Windows fails with a
  message.
- **It adds no feature to Servo.** The action is steps around `servo run`, in Python 3.10 and Bash that
  every runner has. It depends on no other action except GitHub's own for artifacts, pinned to a commit.

## Where it lives

The code and its tests are in `action/` of this repository. People use it from
[`getservo/servo-action`](https://github.com/getservo/servo-action), since the Marketplace lists only an
action at the root of a repository. A workflow there looks for a new release every night:

- It takes only an immutable release that is not a candidate, and runs `scripts/action-repository.py` of
  that tag, which writes the action, the install script, and a `VERSION` file.
- It publishes them in one commit under the same version, and moves the tag of the major version.
- It uses its own repository's token, so no key can write from one repository to the other. That token
  cannot change a workflow, so a change to `action/repository/update.yml` is copied over by hand.

## Inputs

| Input | Meaning | Default |
|---|---|---|
| `task`, `task-file` | What to do, as text or as a file in the checkout. Exactly one | Required |
| `input` | Text that the task is about, at most 1 MiB, given to the model as [piped input](visibility.md) | None |
| `model` | As `servo run -m`, with its provider. Required without `config` | `SERVO_MODEL` |
| `api-key` | The provider's key | None |
| `base-url` | The address of a provider that is not built in and speaks chat completions | The provider's own |
| `config` | A user config file, as text, in place of the one made from the three above. `api-key` still gives the key | None |
| `permissions` | `auto`, `manual`, or `all`, as `servo run --permissions` | `auto` |
| `allow` | Commands that run without a check, one on each line | None |
| `max-cost`, `max-requests`, `max-tokens` | The limits of [headless runs](visibility.md#limits) | `max-requests` is `200`, the others are unset |
| `max-time` | As `servo run --max-time` | `30m` |
| `effort` | As `servo run --effort` | The model's own |
| `output-schema` | A JSON Schema file, as `servo run --output-schema` | None |
| `agent` | An agent definition to run as | None |
| `result` | `outputs`, `comment`, or `pull-request` ([below](#getting-the-work-back)) | `outputs` |
| `allow-untrusted` | Run although an outsider can steer it ([below](#who-may-start-it)) | `false` |
| `save-session` | Keep the session as an artifact, to read what happened | `false` |
| `github-token` | Used by the action's own steps, and never given to Servo | `${{ github.token }}` |

- **A task is read as text and never as a script.** Inputs reach the steps through the environment,
  so a title or a branch name with shell characters in it does nothing.
- **An unknown value is an error** before Servo is installed, for `result`, `permissions`, and the switches.
  Servo refuses the others itself, before its first request.

## Outputs

| Output | Holds |
|---|---|
| `answer` | The last reply, or the JSON that fits `output-schema`. At most 256 KiB, and cut with a note after that. GitHub allows 1 MB for all outputs of a job |
| `status` | `completed`, `error`, `usage`, `interrupted`, `limit`, `permission`, or `schema` |
| `exit-code` | The exit code of `servo run` that `status` names: `0` to `6`, or another when Servo was killed |
| `cost` | In USD, or empty when a price is not known |
| `changed` | `true` when files in the checkout changed |
| `artifact` | The name of the artifact that holds `answer.md`, `changes.patch`, and `result.json`. It is `servo-` and the run's ID, attempt, and job with a random end, never text from the model |
| `url` | The comment or pull request, when `result` asked for one |

**The step fails when Servo does not complete**, with the outputs set. When the action itself stops first, as
for a bad input, there are none. The job's summary shows the
status, the cost, the number of files changed, and the answer as plain text.

**`answer` is text that someone else wrote.** The docs say never to put `${{ ... }}` with it in a
`run` script, and to pass it through `env` instead. The action writes each output with a random
delimiter that it first checks is not in the value, so an answer cannot set another output.

## Who may start it

A run is **trusted** when someone with write access started it, on this repository's own code. The
action checks both before it installs anything:

| Event | Trusted when |
|---|---|
| `push`, `schedule`, `workflow_dispatch`, `repository_dispatch`, `release` | Always, since starting one needs write access |
| `pull_request` | Its branch is in this repository, and `github.actor`, `github.triggering_actor`, and the pull request's author can write |
| `issues`, `issue_comment`, `pull_request_review`, `pull_request_review_comment`, `discussion`, `discussion_comment` | Both actors can write, and so can the author of the issue, discussion, pull request, or comment that the event is about. For a pull request, its branch is also in this repository |
| `pull_request_target`, `workflow_run`, and any other | Never |

- **The code must be the event's own.** The checkout's `HEAD` has to be `github.sha`, or the head of
  the pull request when its branch is in this repository. A workflow that a member starts by hand
  and that checks out a fork's pull request is not trusted, because the fork's config, skills, and
  instructions come with it.
- **Whether someone can write** is what GitHub answers for them on this repository: `write` or
  `admin`. An answer that cannot be had counts as no, and so does a bot, such as Dependabot.
- **A run that is not trusted stops** with the status `usage`, and says who or what makes it so.
- **`allow-untrusted: true`** goes on with a warning in the log, on a runner that GitHub hosts. It never makes the run trusted: the
  project's config is not trusted, and `result` can only be `outputs`. The checkout may not keep the job's token then: the
  action stops before Servo starts and names `persist-credentials: false`.
- **The check is about who started it, not what it reads.** A scheduled task that goes through new
  issues, a `repository_dispatch` that carries a customer's text, or a task that opens a web page
  gives an outsider's words to the model in a trusted run. The docs say so, and say to use `result:
  outputs` there.

## What Servo can reach on a runner

**On Linux the action keeps Servo and its commands apart from the job.** `lib/isolate.sh` uses the
runner's `sudo` once, to start them in mount, process, and IPC namespaces of their own and to give root
up for good:

| In the job | What Servo's commands get |
|---|---|
| Root, Docker, systemd | Nothing. They have no groups and no capabilities, cannot gain any, and see no socket of the runner in `/run` |
| The provider's key | Nothing. Servo takes it from a file into its memory (`SERVO_API_KEY_FILE`), removes the file, and closes its process to others. So it is in no variable that a program of Servo's own, such as Git, could show |
| Where the key is sent | Nothing. Servo's folder is in the root of the namespace, where only its home can be written, and the config, `~/.agents`, and Servo's plugin packages are read-only |
| `github-token`, and the token that the runner holds | Nothing. The runner's processes, its folder, and its temporary folder are not there |
| `ACTIONS_*` tokens and GitHub's files for passing values to later steps | Nothing. The variables are removed and the files are not there |
| The tools and files of the runner | All that the user can read. A write outside the checkout works, and is thrown away with everything else when Servo ends |
| The checkout | Everything, `.git` included. The action warns when `actions/checkout` left its credentials there, and does not start with `allow-untrusted` |
| Other variables of the job | All but `SERVO_*`, `INPUT_*`, `GH_*TOKEN`, and those of the runner's temporary folder, because a project's tools need theirs. The docs say to put no secret there |
| The network | Everything, the runner's own ports included |

- **Without this it does not start.** A job that runs as root, as one with `container:` does, and a Linux
  runner without `sudo` are refused.
- **Servo's own Linux sandbox is off there** (`sandbox.mode` is `none` in the config that the action writes), because
  this holds the same commands. With a `config` of the user's own, that config decides.
- **On a macOS runner the `macos` sandbox stands in for this** ([executors](executors.md#macos-containment)). It
  closes writing, the key, and other processes. A command can still read most files, the runner's
  temporary folder included, where `actions/checkout` keeps the token unless it is told not to.
- **The checkout is still the model's.** A later step of the same job that runs something in it runs what
  the model wrote, so the docs keep whatever matters in another job. `cache-mode: none` in the examples
  keeps the checkout out of caches that later runs restore.
- **A runner of one's own** has to be thrown away after each job and have no cloud role, because the
  network is open. `allow-untrusted` is refused there.
- **Use a key made for this**, with a spending limit at the provider. The docs open with that. The
  network is open, so a misled model can send away what it can read.
- **What the action does after Servo has ended** starts nothing that a command could have changed. It
  names its programs in full, copies a saved session without links, and lets Git see no repository inside
  the checkout, since Git starts itself in one with the config there.
- **The runner's folder is found from the processes above the action.** Where that fails, on a runner of one's
  own, the action warns that a command could read it.
- **The trust check stays the same** on both systems.

## Getting the work back

### The safe way: `result: outputs`

The default. The job that runs the model needs only `contents: read`. What it made is in the outputs
and the artifact, and a second job without a model writes to GitHub:

```yaml
  publish:
    needs: servo
    if: ${{ needs.servo.outputs.changed == 'true' }}
    runs-on: ubuntu-latest
    permissions: { contents: write, pull-requests: write }
    steps:
      - uses: actions/checkout@v7
        with: { persist-credentials: false }
      - uses: getservo/servo-action/publish@v0.28.0
        with:
          artifact: ${{ needs.servo.outputs.artifact }}
          as: pull-request
```

`publish` takes `artifact`, `as` (`comment` or `pull-request`), `title`, `branch`, `commit`,
and `github-token`. It runs no model and no code from the artifact, and it treats everything in it
as text someone else wrote:

- **The artifact** may hold only the three files, as regular files of at most 10 MiB each. It is
  unpacked into an empty folder outside the checkout. Nothing in it says where to post or what to
  build on.
- **The commit is checked.** `commit` is `github.sha` unless the workflow says otherwise, and has to
  be the checkout's `HEAD`, with nothing changed in it. A workflow that gave Servo another commit
  has to pass the same one here. The base comes
  from the event: the pull request's own branch, the branch of a push, a schedule, or a run by hand, and the
  default branch for the rest.
- **The patch** is applied to the index, and the result is checked, with renames counted as a
  removal and an addition. It is refused when it touches `.github/`, a submodule, or `.gitmodules`,
  adds a symbolic link, or is over 10 MiB.
- **A pull request** gets the branch `servo/<run id>`, with the attempt behind it from the second on, one commit, and the answer as its
  description. It is opened as a draft. Its description lists first what a reviewer could miss:
  files that became executable, and changes to `.gitattributes`, which can hide a file from the
  diff, and to `CODEOWNERS`. A branch that exists is never overwritten. The repository's setting
  that lets Actions create pull requests has to be on, and the error names it.
- **A comment** goes to the issue or pull request of the event. A second run edits the comment that
  the same account wrote with the action's mark, never one by someone else with that mark in it.
- **It makes the trust check again**, from the event. For a run that is not trusted it accepts only
  the workflow's own token.
- **The text is made harmless**: `@name` notifies nobody, `#1` and commit names make no links,
  images and raw HTML are shown as text, and it is cut at 60,000 characters. A last line says that
  Servo wrote it and links the run.

### Directly: `result: comment` or `pull-request`

The action does the same in one job, after Servo has completed the task. The job then needs write permissions,
and the token is on the
same machine while the model runs. It is refused with `allow-untrusted`. The docs put this form second and say
why. The commit comes
from GitHub again there, because the model could have changed the checkout's Git objects.

### Before anyone has reviewed it

A pull request runs the repository's own checks, and a patch can change what those run: a build
script, a package's install step, a makefile. **With the workflow's own token those checks wait
until someone with write access approves them**, so a person looks first. The docs recommend that
token for this reason. A GitHub App token starts them at once, with the repository's secrets, and
the docs say what that means before they show how.

## How it runs Servo

1. Checks the inputs, who started the run, and which commit is checked out. It records that commit.
2. Installs Servo with its home in the runner's temporary folder.
3. Writes `config` as the user config, and trusts the project's own config (`--trust`)
   when the run is trusted. When it is not, a project config that needs trust stops the run as it
   does for any [headless run](config.md#configuration).
4. Runs `servo run --json` with the task on standard input, `--no-session` unless `save-session` is
   set, and the limits. A line for each step of the work goes to the log. While Servo's output is
   printed, the runner's [workflow
   commands](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-commands)
   are turned off with a random word, so text the model writes is not read as one.
5. Makes the patch between the recorded commit and the files as they are, with commits the model
   made included: tracked and new files, ignored ones and repositories inside the checkout, submodules included, left out. It uses a Git
   folder of its own beside the checkout, made before Servo started, so no hook, filter, or config that a
   command left in `.git` is used.
6. Sets the outputs, uploads the artifact, and publishes when `result` asks for it.

- **The key is masked in the log** before anything else happens. Servo's own redaction applies as
  well.
- **Cancelling the job** interrupts Servo, which stops its commands and exits `3`.
- **A saved session** can hold the contents of any file Servo read. In a public repository anyone
  can download an artifact, so `save-session` warns there.

## Failure modes

| What happens | What the action does |
|---|---|
| No task, two tasks, a bad value, Windows, a job as root, or no `sudo` on Linux | Fails before Servo is installed, and says which |
| The run is not trusted | Stops with `usage` and the reason |
| The binary cannot be downloaded, or its checksum differs | Fails with the message of the [install script](distribution.md#the-install-script) |
| No model | Fails before Servo is installed |
| `api-key` is empty, as a secret that is missing is | Fails before Servo is installed, unless there is a `config` |
| A limit is reached | `status` `limit`. The answer so far and the patch are still there |
| The patch no longer applies in `publish` | Fails and names the first file. The artifact stays |
| Nothing changed and `result` is `pull-request` | No pull request. The answer is in the summary |
| GitHub refuses to post | Fails with GitHub's message and the permission that is missing, after the outputs are set |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| From the step's start to `servo run` | p95 at most 15 seconds on a hosted runner | The times in the test workflow's log |
| Added after Servo ends, with a patch of 1 MiB | p95 at most 10 seconds | The times in the test workflow's log |

## Testing

The rows are covered by the unit tests in `action/tests` or by the workflow `action.yml`, which runs the
action on GitHub's runners with a made-up model. A comment and a pull request were tried in
`getservo/servo-action` itself. A real model is tried by hand before the first release.

| Area | Cases |
|---|---|
| Runners | Linux on both processors; macOS; Windows is refused; a runner that already has a Servo |
| Inputs | Each one; both and neither task; a task with quotes, `$(...)`, and a line break; an unreleased version |
| Trust | Each event of the table from someone who can write and someone who cannot; a fork's commit checked out by hand; Dependabot; a pull request by an outsider on a branch of this repository; a runner of one's own; a fork; a re-run by another person; an issue by an outsider that a member labels; `allow-untrusted`; a permission check that fails |
| Reach | `break-out.sh` tries, as the model's command, each way out of the table above; nothing it wrote outside the checkout is there afterwards; later steps have `sudo` and Docker; a warning for a checkout with credentials |
| Outputs | Each status; an answer over 256 KiB; a schema that fits and one that does not; new, changed, deleted, binary, and ignored files; commits the model made; a changed `.git/config`; workflow commands and an output's delimiter in the model's text |
| Publishing | A comment, and the same one edited; a pull request; `.github/`, a rename out of it, a submodule, a symbolic link, and a large patch are refused; an executable bit, `.gitattributes`, and `CODEOWNERS` are listed; an artifact with a link or a fourth file; another commit; a changed checkout; a comment by someone else with the mark; another token for a run that is not trusted; each YAML example as it is in the docs; `@name`, an image, and HTML; a branch that exists; a missing permission; each `result` in one job |

## Decisions

| Decision | Why |
|---|---|
| It runs a task and has no ready-made review | The owner's choice. A review is an example in the docs. A built-in one is parked |
| Outputs by default, and posting directly as an option | The owner's choice. A job without a model is the only one that needs to write |
| Outsiders are refused by default, with a way to turn it off | The owner's choice. The network is open, and the run spends the owner's money |
| It is published from `getservo/servo-action`, and written here | The owner's choice. The Marketplace can list it, and it is still tested with Servo |
| `permissions` is `auto` by default | The owner's choice, and [Servo's own default](permissions.md). `all` would check nothing, and `manual` would refuse most work |
| No `version` input | Two versions that can differ would have to be tested together |
| `max-requests` has a default | Nobody watches a run in CI. 200 is well above an ordinary task |
| Pull requests are drafts, made with the workflow's own token | A person decides when one is ready, and approves its checks before they run |
| Servo is kept apart with the runner's own root | [ADR-0162](../adr/0162-the-action-keeps-servo-apart-from-its-job.md) |

## Out of scope

- **A built-in pull request review**, and answering `@servo` in comments. Both are parked in the
  [roadmap](../ROADMAP.md#deferred).
- **The Marketplace.** The owner lists it by hand after the first release, as Servo Agent.
- **Changed files kept with Git LFS, and submodules.** They are named in the log and left out of the patch.
- **Resuming a session from an earlier run**, Windows, and GitLab or other services.
