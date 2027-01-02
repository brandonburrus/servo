---
type: Technical Spec
title: Linked files
description: "The planned work on files that link to each other: Obsidian's Markdown in the file view, the docs page on using Servo with an Obsidian vault, a graph of a project's Markdown files, and an index of its code as a graph."
tags: [spec, tech, desktop, markdown, search]
status: draft
generated: { by: "claude-code/1.0", at: "2027-01-02T00:00:00Z" }
---

# Linked files

**Status**: Proposed. The owner asked for these four parts on 2027-01-02, with the index of the code last on the roadmap. Nothing here is built, and no screen of it is designed · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F240`, `F241`, `F242`) · **Decision**: [ADR-0194](../adr/0194-servo-reads-obsidian-s-markdown-and-writes-github-s.md) (proposed) · **Builds on**: [Markdown in the Mac app](mac-app.md#markdown), [`servo rpc`](rpc.md)

Many projects keep their knowledge in Markdown files that link to each other: a spec, a wiki, or a vault of [Obsidian](https://obsidian.md), an app for notes that are
plain files in a folder. Servo shows such files one at a time. This makes them read as they do in Obsidian, and then shows how they hang together.

| Part | What it is | When |
|---|---|---|
| [Obsidian's Markdown](#obsidians-markdown) (`F240`) | Links, callouts, and pictures as Obsidian writes them, in the file view | First |
| [A docs page](#the-docs-page) (`S1190`) | How to use Servo with a vault | After a try on a Mac |
| [A graph of the Markdown files](#a-graph-of-the-markdown-files) (`F241`) | What links to what in the whole project | Later, after a mock that the owner approved |
| [An index of the code](#an-index-of-the-code) (`F242`) | Which code calls, imports, and uses which | Last on the roadmap, and only if it measures well |

## Obsidian's Markdown

**Only the formatted view of a Markdown file changes**, in the Mac app and where its page is used. Replies, memories, plans, pull requests, and the terminal stay as they are. Servo never asks the model for
Obsidian's Markdown. In a vault the model may write it, because the files there or a skill have it do so.

**A vault** is a folder with `.obsidian` in it, at the top of the project or between it and the file. No setting turns any of this on.

### In every Markdown file

| Written | Shown as |
|---|---|
| `[[Note]]`, `[[folder/Note]]` | A link with the name as written, which opens the file in a tab |
| `[[Note\|these words]]` | The same link with these words |
| `[[Note#A title]]`, `[[#A title]]` | A link to that title, in another file or in this one |
| `[[Note#^id]]` | A link to the file. It does not go to the block |
| `![[picture.png]]`, `![[picture.png\|300]]` | The picture, in the second case 300 wide and never wider than the text |
| `![[Note]]`, and a sound, a video, or a PDF | A link. What is in it is not drawn into this file |
| `> [!type] A title` | A callout of that type with its title. `+` after the brackets shows it open and `-` closed, and a click on the title turns it |
| `#tag`, `^id`, a fence with `dataview` or `query` | The text that it is |

- **A name is a link only when it is a file of the project.** When there is none it is the text as written. So `[[ -f a ]]` in a text about a shell is not
  taken for a link, and nothing offers to make a file.
- **The name is found as Obsidian writes it**: without `.md`, in any case, from the top of the vault or by the end of the path. When several files fit, the one in the same folder comes first, then the one with the
  shortest path, then the first by name. Without a vault the top of the project takes its place.
- **Servo looks them up, with a call that is still to be designed.** [`workspaces.named`](rpc.md#about-workspaces) is not enough: it takes 200 names, finds a name without `.md` only by its whole path, minds the case when it
  looks at the end of a path, finds nothing that way in a project of more than 20,000 files and folders, and finds ignored files by their whole path.
- **A file that may not be read or that is outside the project is never found.** One that git ignores is found only by its whole path, as pictures are today.
- **GitHub's five alerts come first**: `note`, `tip`, `important`, `warning`, and `caution` alone on their line look as they do now, a grey line with the name in bold. The other types are Obsidian's, with
  their other names, such as `summary` for `abstract`. A type that is not known looks like a `note` and has its own name as the title, as in Obsidian.
- **Whether types differ by color or icon is open.** The app's alerts have neither today. The owner sees a picture of the callouts before they are built.
- **In code nothing of this holds**, neither in a fence nor between backticks.

### Only in a vault

- **`==words==` are marked.** Elsewhere `==` is often a comparison, so it stays text.
- **`%%a comment%%` is left out**, as in Obsidian. The view of the source has it. A line over the text says that comments were left out, since Servo's model reads them and the owner would not know. Comments of HTML are left out of every file without a word today, and get the same line.

### What it is made of

- **The page reads the syntax itself**, as it does [formulas](mac-app.md#markdown), with no new package. Files and replies share one parser, so the syntax is an option of it that only the view of a file sets. Each rule has to take time in proportion to the text, and is tried with 20,000 equal characters.
- **A file shows at once and its links follow.** Until then `[[Note|these words]]` shows `these words` without a link. Its brackets come back when there is no such file, so text moves only for a name that leads nowhere.

## The docs page

A short page under `Use Servo`, `Using Servo with Obsidian`, for somebody who has a vault and wants Servo to work in it. It says how to:

1. **Open the vault as a project**, in the terminal and in the Mac app, and what the app shows of Obsidian's Markdown.
2. **Add Obsidian's own skills**, with `servo plugin add obsidianmd/obsidian-skills obsidian`, so that the model knows Obsidian's Markdown, Bases, and Canvas when it writes a note.
3. **Keep notes safe**: `/undo` brings back nothing in a folder without git, so a vault should have it.
4. **Write to Servo from inside Obsidian**, if a plugin for the Agent Client Protocol works with [`servo acp`](editors.md).

**It is written only after these were tried on a Mac**, and leaves out what did not work:

- Obsidian's command-line program talks to the app through a socket, and the [sandbox of macOS](executors.md#macos-containment) lets a command reach only the sockets that are named to it, so it most likely fails. The page must not send a reader to a skill that fails each time.
- The plugin for the Agent Client Protocol with `servo acp`: a question, a permission, and a stop.
- A vault in iCloud Drive, which macOS guards, and one without git.

Installing the skills was tried on Linux with Servo 0.36.0.

## A graph of the Markdown files

**What it is for**: to see what a project's texts are about, which files hold it together, and which nothing links to. It is for the owner. The model gets no command for it, since it can search for a file's name.

- **A dot is a Markdown file, and a line is a link between two**, in either way of writing. Files that git ignores and those that may not be read are left out. A link to a file that does not exist is counted and not drawn.
- **It does not open as everything at once.** Servo's own `spec/` has about 590 files and 3,400 links, and drawn all at once it is a ball that says nothing. It opens by folder, and a folder opens to its files.
- **A file can be put in the middle**, with what is one or two links away.
- **A search marks the files that fit**, and a list beside the graph has those without any link. A click on a file shows its name and its links, and another opens it.
- **The keyboard and a screen reader get the same as a list**, since dots alone say nothing to either.
- **The model's work shows in it**: files that the open session changed have the color of a change. Without git Servo does not know them, and none has it.

**The owner approves a clickable mock before any of it is built.** It settles where the graph is, how a folder looks, how a file is put in the middle, and what moves. It shows a large project as well as a small one.

**Servo makes the list of files and links**, and the page only draws it. So a page never reads a whole project.

- A call of `servo rpc` answers with the files, their titles, and their links, and says when something was left out. Later changes need a watch of their own. [`files.watch`](rpc.md#about-files) takes 200 paths, and each call replaces the last, which the panel `Files` uses.
- The limits to begin with are 10,000 files and 1 MB a file. Above them it says what is missing.
- It is made when the graph is first opened and kept in memory. Nothing is written to disk, and nothing runs in a project whose graph was never opened.
- It needs no trust in the project, since it runs nothing of it.

**Targets**: the window answers within 40 ms all the time. The graph of 600 files shows within half a second on the owner's Mac, and one of 10,000 within three.

A list of what links to the open file is not part of this. The owner did not choose it on 2027-01-02.

## An index of the code

**What it is for**: questions that a search by text answers badly. Who calls this function? What does this change reach? Where does this type come from? Dots are files, functions, and types. Lines are calls, imports, and uses.

**It is last on the roadmap, and it has to prove itself first.** Published numbers for such indexes are mixed and come mostly from those who sell them. Servo's model finds its way with `rg` today, which needs no index, is never out of date, and works in every language.

### First a measurement

- **The question**: does a model with the index finish the same work with fewer tokens, or finish more of it, than with `rg` alone?
- **How**: a prototype that is not shipped, on Servo's [evals](quality.md#testing-strategy) and on tasks that need to know who calls what, in one small and one large repository, each several times. The owner sees the price before it runs.
- **Then the owner decides** whether to build it, from the numbers. If it does not help the model, the rest is dropped, or only the view for the owner stays.

### What holds if it is built

- **It stays on the owner's computer.** No code leaves it to be indexed, and no model is asked to make it. Words are not turned into vectors.
- **It lives in Servo's own folder**, not in the repository, and can be deleted at any time without a loss. It counts toward [storage](storage.md).
- **It is never silently out of date.** A file that changed is read again before an answer names it. An answer says which files it could not read.
- **A line that is a guess is called one.** Without the compiler, two functions of one name can't always be told apart.
- **What may not be read is not in it**, and neither is what git ignores.
- **The model gets one command**, which a plugin brings. Its text goes to the owner for approval, as every text for the model does.
- **The owner sees it in the same graph** as the Markdown files, by folder first.

### Still open

- **What reads the code.** Parsers of the tree-sitter family work offline in many languages and guess at calls. Language servers know, but are slow to start, need the project's tools, and run its code, so they need trust. They are
  [parked](../roadmap/open/e05-plugins.md) as `F57`. An index that the project's own tools write (SCIP) is exact where there is one. Each new crate needs the owner's approval.
- **Which languages come first**, and how large a repository it takes.
- **When it is made**: at the first question, or while nothing else runs.

## What is left out

- **Writing Obsidian's Markdown.** The model does so when a vault's own files or skills ask for it.
- **Bases, Canvas files, and Obsidian's plugins**, such as Dataview. They show as the text that they are.
- **An editor for notes.** [Editing a file](mac-app.md#editing-a-file) stays what it is.
