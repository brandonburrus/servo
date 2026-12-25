---
type: Technical Spec
title: GitHub Action
description: "The planned GitHub Action: running a Servo task in a workflow, who may start it, what it can reach on a runner, and how its answer and changes get back to the repository."
tags: [spec, tech, ci, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# GitHub Action

**Status**: Approved by the owner on 2026-12-24, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F156`, no priority set) · **Decisions**: [ADR-0051](../adr/0051-stop-kind-and-plugin-cli-verbs.md), [ADR-0081](../adr/0081-release-binaries-built-in-ci.md)

`servo run` already works in a workflow, but everyone has to install Servo, pass a key, read exit
codes, and work out what a model on a runner can reach. This adds an action that does the first
three and has safe defaults for the fourth. It runs a task the workflow's author wrote, and nothing
more.

A point marked † is not stated in GitHub's documentation, and is checked on a real run before release.

The owner approved the inputs, the outputs, who may start a run, and how work gets back. A change to one goes back to the owner before it is built.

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
        uses: brandonburrus/servo/action@v0.13.0
        with:
          task: Find the flaky test in this repository and fix it.
          model: anthropic/claude-sonnet-5-6
          api-key: ${{ secrets.ANTHROPIC_API_KEY }}
          max-cost: "2"
```

- **The version of the action is the version of Servo.** `@v0.13.0` installs Servo 0.13.0, whose
  number is read from the files at that tag†. There is no input for another one. A tag that has no
  release, or a branch whose version is not released yet, fails and says so.
- **It installs the [release binary](distribution.md)** for the runner, checked against its
  checksum, into the runner's temporary folder. Linux and macOS runners work. Windows fails with a
  message.
- **It adds no feature to Servo.** The action is steps around `servo run`, and depends on no other
  action except GitHub's own for artifacts, pinned to a commit.

## Inputs

| Input | Meaning | Default |
|---|---|---|
| `task`, `task-file` | What to do, as text or as a file in the checkout. Exactly one | Required |
| `model` | As `servo run -m` | `SERVO_MODEL`, or the project's config |
| `api-key` | The provider's key | None |
| `base-url` | The provider's address, for one that needs it | The provider's own |
| `config` | A user config file, as text | None |
| `max-cost`, `max-requests`, `max-tokens` | The limits of [headless runs](visibility.md#limits) | `max-requests` is `200`, the others are unset |
| `output-schema` | A JSON Schema file, as `servo run --output-schema` | None |
| `agent` | An agent definition to run as | None |
| `result` | `outputs`, `comment`, or `pull-request` ([below](#getting-the-work-back)) | `outputs` |
| `allow-untrusted` | Run although an outsider can steer it ([below](#who-may-start-it)) | `false` |
| `save-session` | Keep the session as an artifact, to read what happened | `false` |
| `github-token` | Used by the action's own steps, and never given to Servo | `${{ github.token }}`† |

- **A task is read as text and never as a script.** Inputs reach the steps through the environment,
  so a title or a branch name with shell characters in it does nothing.
- **An unknown value is an error** before Servo starts.

## Outputs

| Output | Holds |
|---|---|
| `answer` | The last reply, or the JSON that fits `output-schema`. At most 256 KiB, and cut with a note after that. GitHub allows 1 MB for all outputs of a job |
| `status` | `completed`, `error`, `usage`, `interrupted`, `limit`, `permission`, or `schema` |
| `exit-code` | The exit code of `servo run` that `status` names: `0`, `1`, `2`, `3`, `4`, `5`, or `6` |
| `cost` | In USD, or empty when a price is not known |
| `changed` | `true` when files in the checkout changed |
| `artifact` | The name of the artifact that holds `answer.md`, `changes.patch`, and `result.json`. It is `servo-` and the run's ID, attempt, and job, never text from the model |

**The step fails when Servo does not complete**, with the outputs set. The job's summary shows the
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
  `admin`†. An answer that cannot be had counts as no, and so does a bot, such as Dependabot.
- **A run that is not trusted stops** with exit code `2` and this message: `This run can be steered by
  someone without write access, and Servo has no sandbox on this runner. See
  getservo.dev/docs/github-action`.
- **`allow-untrusted: true`** goes on with a warning in the log. It never makes the run trusted: the
  project's config is not trusted, and `result` can only be `outputs`.
- **The check is about who started it, not what it reads.** A scheduled task that goes through new
  issues, a `repository_dispatch` that carries a customer's text, or a task that opens a web page
  gives an outsider's words to the model in a trusted run. The docs say so, and say to use `result:
  outputs` there.

## What Servo can reach on a runner

**On Linux nothing holds a command back**, until Servo has [containment](executors.md) there
(`F39`). GitHub's runners also let the user become root without a password. So the design assumes
that a misled model can do anything the job can, and gives the job as little as possible:

| In the job | What the action does |
|---|---|
| The provider's key | Given to the `servo` process only. Servo withholds it from its commands, but on Linux a command can read it from that process |
| `github-token`, and every permission of the job | Never given to Servo. But the runner holds the job's token from the start, and a command that becomes root can read it there. **So whatever the job's `permissions` allow, the model can do**, `id-token: write` included. With `contents: read` that is reading the repository |
| The cache | A job started by a push, a schedule, or by hand may save caches that later jobs of the default branch restore and run. The examples set `cache-mode: none`, and the action warns when `ACTIONS_CACHE_MODE` allows saving |
| The checkout's credentials | Not needed. The action warns when `actions/checkout` left them, since a command could push with them |
| `ACTIONS_*` tokens and GitHub's files for passing values to later steps (`GITHUB_ENV`, `GITHUB_PATH`, `GITHUB_OUTPUT`, `GITHUB_STATE`, `GITHUB_STEP_SUMMARY`) | Removed from Servo's environment. A command can still find the files, so no later step of the same job should be relied on |
| Other secrets | Any that the job names, in any step, for the same reason as the token. The docs say to name none |
| A runner of one's own | A command can leave processes, changed tools, and files for the next job, and can ask a cloud machine for its credentials. The docs require a runner that is thrown away after each job and has no cloud role. `allow-untrusted` is refused when `RUNNER_ENVIRONMENT` is `self-hosted` |

- **Use a key made for this**, with a spending limit at the provider. The docs open with that.
- **On a macOS runner the `macos` sandbox is on**, and a command cannot read the key
  ([executors](executors.md#macos-containment)). The rule about who may start a run is the same
  there, so that one rule holds everywhere.
- **When `F39` ships**, the action turns the Linux sandbox on and the rule is looked at again.

## Getting the work back

### The safe way: `result: outputs`

The default. The job that runs the model needs only `contents: read`. What it made is in the outputs
and the artifact, and a second job without a model writes to GitHub:

```yaml
  publish:
    needs: servo
    if: ${{ !cancelled() && needs.servo.outputs.changed == 'true' }}
    runs-on: ubuntu-latest
    permissions: { contents: write, pull-requests: write }
    steps:
      - uses: actions/checkout@v7
        with: { persist-credentials: false }
      - uses: brandonburrus/servo/action/publish@v0.13.0
        with:
          artifact: ${{ needs.servo.outputs.artifact }}
          as: pull-request
```

`action/publish` takes `artifact`, `as` (`comment` or `pull-request`), `title`, `branch`, `commit`,
and `github-token`. It runs no model and no code from the artifact, and it treats everything in it
as text someone else wrote:

- **The artifact** may hold only the three files, as regular files of at most 10 MiB each. It is
  unpacked into an empty folder outside the checkout. Nothing in it says where to post or what to
  build on.
- **The commit is checked.** `commit` is `github.sha` unless the workflow says otherwise, and has to
  be the checkout's `HEAD`, with nothing changed in it. A workflow that gave Servo another commit
  has to pass the same one here. The base branch comes from the event.
- **The patch** is applied to the index, and the result is checked, with renames counted as a
  removal and an addition. It is refused when it touches `.github/`, a submodule, or `.gitmodules`,
  adds a symbolic link, or is over 10 MiB.
- **A pull request** gets the branch `servo/<run id>`, one commit, and the answer as its
  description. It is opened as a draft. Its description lists first what a reviewer could miss:
  files that became executable, and changes to `.gitattributes`, which can hide a file from the
  diff, and to `CODEOWNERS`. A branch that exists is never overwritten. The repository's setting
  that lets Actions create pull requests has to be on†, and the error names it.
- **A comment** goes to the issue or pull request of the event. A second run edits the comment that
  the same account wrote with the action's mark, never one by someone else with that mark in it.
- **It makes the trust check again**, from the event. For a run that is not trusted it accepts only
  the workflow's own token.
- **The text is made harmless**: `@name` notifies nobody, `#1` and commit names make no links,
  images and raw HTML are shown as text, and it is cut at 60,000 characters. A last line says that
  Servo wrote it and links the run.

### Directly: `result: comment` or `pull-request`

The action does the same in one job, after Servo has ended. The job then needs write permissions,
and **the model has them the whole time it runs**, by the rule above. It is for a repository where
that is acceptable, and is refused with `allow-untrusted`. The docs put this form second and say
why.

### Before anyone has reviewed it

A pull request runs the repository's own checks, and a patch can change what those run: a build
script, a package's install step, a makefile. **With the workflow's own token those checks wait
until someone with write access approves them**, so a person looks first. The docs recommend that
token for this reason. A GitHub App token starts them at once, with the repository's secrets, and
the docs say what that means before they show how.

## How it runs Servo

1. Checks the inputs, who started the run, and which commit is checked out. It records that commit.
2. Installs Servo with its home in the runner's temporary folder.
3. Writes `config` as the user config, and trusts the project's own config (`servo trust grant`)
   when the run is trusted. When it is not, a project config that needs trust stops the run as it
   does for any [headless run](config.md#configuration).
4. Runs `servo run --json` with the task on standard input, `--no-session` unless `save-session` is
   set, and the limits. A line for each step of the work goes to the log. While Servo's output is
   printed, the runner's [workflow
   commands](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-commands)
   are turned off with a random word, so text the model writes is not read as one. A command that
   means harm can still find a way to give one on Linux, which is one more reason not to rely on
   later steps.
5. Makes the patch between the recorded commit and the files as they are, with commits the model
   made included: tracked and new files, ignored ones left out. Git runs with the repository's
   hooks, filters, and config off, since a command could have changed them.
6. Sets the outputs, uploads the artifact, and publishes when `result` asks for it.

- **The key is masked in the log** before anything else happens. Servo's own redaction applies as
  well.
- **Cancelling the job** interrupts Servo, which stops its commands and exits `3`.
- **A saved session** can hold the contents of any file Servo read. In a public repository anyone
  can download an artifact, so `save-session` warns there.

## Failure modes

| What happens | What the action does |
|---|---|
| No task, two tasks, a bad value, or Windows | Fails before Servo is installed, naming the input |
| The run is not trusted | Stops with `usage` and the message above |
| The binary cannot be downloaded, or its checksum differs | Fails with the message of the [install script](distribution.md#the-install-script) |
| No model or key | Fails with Servo's own message, `status` `usage` |
| A limit is reached | `status` `limit`. The answer so far and the patch are still there |
| The patch no longer applies in `publish` | Fails and names the first file. The artifact stays |
| Nothing changed and `result` is `pull-request` | No pull request. The answer is in the summary |
| GitHub refuses to post | Fails with GitHub's message and the permission that is missing, after the outputs are set |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| From the step's start to `servo run` | p95 at most 15 seconds on a hosted runner | The test workflow |
| Added after Servo ends, with a patch of 1 MiB | p95 at most 10 seconds | The test workflow |

## Testing

A workflow in this repository must cover every row, with a model served by the test server and never
a real one. It is the acceptance test for `F156`.

| Area | Cases |
|---|---|
| Runners | Linux on both processors; macOS; Windows is refused; a runner that already has a Servo |
| Inputs | Each one; both and neither task; a task with quotes, `$(...)`, and a line break; an unreleased version |
| Trust | Each event of the table from someone who can write and someone who cannot; a fork's commit checked out by hand; Dependabot; a pull request by an outsider on a branch of this repository; a runner of one's own; a fork; a re-run by another person; an issue by an outsider that a member labels; `allow-untrusted`; a permission check that fails |
| Reach | The environment of a command holds no `ACTIONS_*`, no token, and no path of GitHub's files; a warning for a checkout with credentials, and for a job that may save caches |
| Outputs | Each status; an answer over 256 KiB; a schema that fits and one that does not; new, changed, deleted, binary, and ignored files; commits the model made; a changed `.git/config`; workflow commands and an output's delimiter in the model's text |
| Publishing | A comment, and the same one edited; a pull request; `.github/`, a rename out of it, a submodule, a symbolic link, and a large patch are refused; an executable bit, `.gitattributes`, and `CODEOWNERS` are listed; an artifact with a link or a fourth file; another commit; a changed checkout; a comment by someone else with the mark; another token for a run that is not trusted; each YAML example as it is in the docs; `@name`, an image, and HTML; a branch that exists; a missing permission; each `result` in one job |

## Decisions

| Decision | Why |
|---|---|
| It runs a task and has no ready-made review | The owner's choice. A review is an example in the docs. A built-in one is parked |
| Outputs by default, and posting directly as an option | The owner's choice. A job without a model is the only one that needs to write |
| Outsiders are refused by default, with a way to turn it off | The owner's choice. On Linux a hostile pull request could read the key |
| It lives in this repository | The owner's choice, for now. One version, tested and released with Servo |
| No `version` input | Two versions that can differ would have to be tested together |
| `max-requests` has a default | Nobody watches a run in CI. 200 is well above an ordinary task |
| Pull requests are drafts, made with the workflow's own token | A person decides when one is ready, and approves its checks before they run |
| The docs count everything the job may do as the model's | A command can become root on GitHub's runners, so anything finer would be a promise Servo cannot keep |

## Out of scope

- **A built-in pull request review**, and answering `@servo` in comments. Both are parked in the
  [roadmap](../ROADMAP.md#deferred).
- **A repository of its own and GitHub's Marketplace.** The owner wants it later. The Marketplace
  lists only an action at the root of a repository†.
- **Changed files kept with Git LFS.** They are named in the summary and left out of the patch.
- **Resuming a session from an earlier run**, Windows, and GitLab or other services.
