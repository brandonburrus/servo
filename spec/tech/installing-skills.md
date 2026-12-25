---
type: Technical Spec
title: Installing skills
description: "The proposed servo skill add, update, and rm commands: where a skill may come from, what the owner sees before it is written, where it goes, how its source is remembered, and what trust means for it."
tags: [spec, tech, skills, cli, security]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Installing skills

**Status**: Proposed. The owner asked to explore this on 2026-12-24, and no contract here is approved · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F174`) · **Decisions**: [ADR-0024](../adr/0024-publish-the-skills-plugin.md), [ADR-0043](../adr/0043-content-bound-trust-and-host-enforced-narrowing.md)

Servo loads a skill that is in one of its folders, but has no way to put one there. Other tools do.
`npx skills` and `gh skill install` both write to `.agents/skills`, which Servo reads, so a skill can be
installed today.

What neither fits is that a skill is **instructions the model follows, often with programs it runs**. Snyk
[looked at 3,984 public skills](https://snyk.io/blog/toxicskills-malicious-ai-agent-skills-clawhub/) in February 2026 and confirmed
76 as malicious. The reason to have a command of our own is to show the owner what would be installed before it is
there, and to make a changed skill as visible as a new one.

## Commands

```
servo skill add <source> [NAME...] [--ref REF] [--list] [--yes]
servo skill update [NAME...] [--check] [--yes]
servo skill rm <NAME>... [--yes]
```

```sh
servo skill add anthropics/skills --list       # what is there
servo skill add anthropics/skills pdf          # show it, ask, install it
servo skill add anthropics/skills pdf --ref v2 # stay on a tag or a commit
servo skill add ./my-skills review             # from a folder
servo skill update --check                     # what changed at the source
```

- **They work on the owner's own folder only.** A project's skills are committed with the project, reviewed there, and
  trusted with `servo trust grant`, as today.
- **`--list`** prints the names and descriptions and installs nothing.
- **Without a name**, a source with one skill means that one. With several, a terminal offers a list to
  choose from, and otherwise the command prints the names and exits `2`.
- **`--yes`** answers the question for a script. Without it and without a terminal, the command exits `2`.
- **`update --check`** changes nothing, and exits `7` when there is something newer, as [`servo update --check`](distribution.md#servo-update)
  does. A source that cannot be reached exits `1`, also when another skill has something newer.
- `servo skill ls` gains a `SOURCE` column, and `source` in `--json`.

## Sources

| Written | Means |
|---|---|
| `OWNER/REPO` | A repository on GitHub |
| `https://…` or `git@…:…`, `ssh://…` | Any Git repository |
| `./DIR`, `/DIR`, `~/DIR` | A folder on this computer, which is copied |

`--ref` names a branch, a tag, or a full commit. Without it, it is the default branch.

- **`git` fetches it**, so a private repository works with the sign-in the owner already has, and Servo gets no
  key of its own. Only HTTPS and SSH are allowed (`GIT_ALLOW_PROTOCOL`). Git never asks for a password here.
- **A source or ref cannot become an option of Git.** One that starts with `-`, or a ref that Git's own rules for names refuse,
  is refused before Git starts, whether it was typed or remembered. They are passed after `--end-of-options`. Without this, a
  ref such as `--upload-pack=...` runs a program.
- **Nothing is checked out.** The commit is fetched alone, without history or submodules, into an empty repository in a
  temporary folder, and files are read from it. So no hook or filter in the source takes part. For `anthropics/skills`,
  with 484 files, this took 1.3 seconds and 4.2 MB on 2026-12-24.
- **Skills are found** as `SKILL.md` at the top, one level down, under any `skills/` folder, or in a hidden
  `.agents/skills` or `.claude/skills`. One at the top of a source is installed under the name in its frontmatter.
- No program of the skill is ever run, and nothing it depends on is installed.

## Before it is written

```text
pdf   from github.com/anthropics/skills at 719bc4d7
Use this skill whenever the user wants to do anything with PDF files. …

  12 files, 67 KB, into ~/.agents/skills/pdf
  8 programs in scripts/, which the model can run
  Every session can use it, in every project

  Install it?
    No
    Read it first
    Yes
```

- **`No` is first.** `Read it first` opens every text file of the skill in the pager, `SKILL.md` first, and
  then asks again.
- **What a reader would miss is named above the question**: characters that are invisible or change the direction
  of text, HTML comments in Markdown, files that are not text, and hidden files. With `--yes` each is a
  warning on stderr, except invisible characters, which are refused.
- **It does not call a skill safe.** Servo looks for things that hide, not for bad intent, and says nothing when
  it finds none.
- **Text from the source cannot change the question.** In names, descriptions, paths, diffs, Git's messages, and what
  the pager shows, characters that control the terminal, change direction, or are invisible are spelled out. A line break in
  a description becomes a space.
- **What is shown is what is written.** The files are read once, and those bytes are shown, checked, and installed, also
  when the source changes while the question is open.
- With several skills there is one question, and each is described.

**It is refused**, with nothing written, when it breaks a rule of the [skills
plugin](../adr/0024-publish-the-skills-plugin.md), or holds a link, a submodule, a second
`SKILL.md`, a `.servo.json`, a path that leaves its folder, two names that differ only in case, more than 1,000 files, or more than 20 MB.

## Where it goes

- **`~/.agents/skills/NAME`.** Other agents read the same folder, so one copy serves all of them. When it is not among the
  folders Servo searches, the command is refused and names `skills.global_dirs`.
- **A name that one of the owner's skills already has is refused**, naming its folder. When a skill of the current project
  would hide the new one, the question says so.
- The skill is written beside its final place under a temporary name and then renamed, so a session never finds half of a
  new one. An update moves the old folder aside first, and puts it back if the second move fails.
- **Sessions that are open** take it with `/reload`, and the last line says so.

### Its source is remembered in its folder

`.servo-source.json`, in the skill's own folder, holds the source, the path in it, the ref if one was given, the commit, and a
SHA-256 of the installed files. `skill` does not list hidden files, so the model is not told of it.

- **It moves and goes with the skill.** A list kept elsewhere goes on naming skills whose folders are gone.
- One that comes with the source is left out and written anew.
- It is read only in the owner's folder, so a repository cannot choose where an update comes from. It is still checked as a typed
  source is, and the question of an update names it.

## Trust

- **The answer to the question is the trust.** Nothing asks later, and every session in every project can use the skill.
- **The model is refused all three commands** under `SERVO_BASH`, and they are left out of its help. A `!` command is refused too,
  which `SERVO_SOCKET` tells apart, because its sandbox would not let it write there.
- That is a guardrail. What keeps the model from writing a skill into the owner's folder is the sandbox, and with the `none`
  executor nothing does, as today. A `SKILL.md` that it writes into a project ends that project's
  [trust](../adr/0043-content-bound-trust-and-host-enforced-narrowing.md).
- Nothing updates by itself, and no session looks for updates.

## Updating and removing

- **`update` shows what changed**, as a diff of the text files and a list of the others, with the same warnings and the same
  question. Without a name it goes through every skill that has a source.
- **A skill the owner edited is not overwritten.** It is named, and `servo skill rm` and `add` start over. `--yes` does not change that.
- A skill installed at a tag or a commit stays there.
- **`rm` asks, and removes the folder.** It takes only skills that have a source. For another it names the folder, since Servo did
  not put it there. An edited one is named as such in the question.

## Failure modes

| What happens | What Servo does |
|---|---|
| `git` is missing, the repository or ref does not exist, or sign-in fails | Exits `1` with the line Git gave |
| No answer from the source in 60 seconds | Stops Git and exits `1` |
| A name that the source does not have | Exits `2` and lists the names |
| One skill of several is refused | Installs none, and names the reason |
| The write fails | Removes the temporary folder. An update leaves the old version |
| A source that is gone, on `update` | Names it, goes on with the others, and exits `1` |

## Testing

| Area | Cases |
|---|---|
| Sources | Each row, with a local Git server; a tag, a commit, and an unknown ref; a source and a ref that start with `-`, typed and remembered; a private repository without sign-in; another transport; a repository with hooks, filters, and submodules, none of which runs |
| The question | No, read, and yes; each warning; `--yes` with each; no terminal; control characters in a name, a description, and a path |
| Refusals | Each one, with nothing left behind |
| Writing | A name that is taken and one that is hidden; a folder that is not searched; a session that reloads during the write |
| Trust | A source folder that changes while the question is open; a `bash` call and a `!` command |
| Update and remove | Nothing new; a changed program; an edited skill; a tag; a source that is gone; a skill from another tool |

## Decisions to make

| Question | Proposed | Instead |
|---|---|---|
| Do we build it, when `npx skills` and `gh skill` exist? | Yes, small: Git, a review, and no registry | Name those tools in the docs, and build nothing |
| Which folder? | `.agents/skills`, shared with other agents | `~/.servo/skills`, which only Servo reads and searches first |
| `--yes` on invisible characters | Refuse | Warn |
| Also into a project, with `--project`? | Not now. It would have to renew the project's trust, and an update would take its source from repository text | Later, as a feature of its own |

An ADR records the answers when the owner gives them.

## Out of scope

- **Skills of a project**, as above.
- **A registry, search, and ratings.** The [PRD](../PRD.md#out-of-scope) leaves out a marketplace until there are other users.
- **A single file from a URL, and archives.** Neither has a version to compare with on `update`.
- **Turning one skill off without removing it.** `servo skill enable|disable` would be a feature of its own.
- **Scanning for bad intent**, and sending a skill to a service that does.
