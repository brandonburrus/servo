---
type: Architecture Decision Record
title: "ADR-0194: Servo reads Obsidian's Markdown and writes GitHub's"
description: Files show Obsidian's links, callouts, and pictures, and the model and replies stay with GitHub's Markdown.
tags: [spec, adr, desktop, markdown]
status: draft
generated: { by: "claude-code/1.0", at: "2027-01-02T00:00:00Z" }
---

# ADR-0194: Servo reads Obsidian's Markdown and writes GitHub's

**Status**: Proposed
**Date**: 2027-01-02
**Deciders**: @brandonburrus

## Context

Obsidian adds to GitHub's Markdown: `[[links]]` by the name of a file, more callouts, pictures with `![[…]]`, marked words, and comments. In Servo's file view they are brackets and signs.
Parts of it mean something else elsewhere: `[[ -f a ]]` is a shell's test, and `a == b` a comparison.

## Decision

1. **The view of a Markdown file shows Obsidian's Markdown.** A `[[name]]` is a link only when the project has that file.
2. **Marked words and comments hold only in a vault**, a folder with `.obsidian`.
3. **Replies, the terminal, and the texts for the model keep GitHub's Markdown.** Servo never asks the model for Obsidian's. The files or skills of a vault may.

## Alternatives Considered

- **Everywhere, replies too.** Code and shell lines in replies would be taken for links and marks, and the model's texts would be read wrongly on GitHub, where most of them go.
- **Only in a vault.** Wikis and specs outside Obsidian use `[[links]]` as well, and the check that the file exists already keeps mistakes out.
- **A setting.** The files say what they are, so the owner would be asked something that Servo can see.
- **Not at all.** The model reads such files without help, but the owner can't follow their links in the app.

## Consequences

- One file can look different in Servo and on GitHub, which shows `[[name]]` as text.
- Names have to be looked up before they are links, so Servo needs a call for many names at once.

## Related

[Linked files](../tech/linked-files.md) · [Markdown in the Mac app](../tech/mac-app.md#markdown) · `F240`
