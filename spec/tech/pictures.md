---
type: Technical Spec
title: Pictures for the model
description: "The planned view-image command and pictures from MCP servers: which files the model may look at, how a picture is made small enough, what the model reads beside it, and what happens where a picture can't go."
tags: [spec, tech, attachments, mcp, permissions]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# Pictures for the model

**Status**: Planned · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F232`)

The model makes a chart, takes a screenshot in a test, or gets a mock, and can't look at it. Only the owner can attach a picture, and only
[`browser picture`](browser.md#pictures-for-the-model) can show the model one. With this the model opens a picture file by itself, and sees the pictures that MCP servers return.

The way for a picture from a command to the model exists: `CommandIo::picture`, its record in `tool.finished`, and [every provider API](provider-apis.md#rules-for-every-encoder).
This adds two uses of it.

## The `view-image` command

```text
view-image <path>...                       look at up to 4 picture files
view-image --region X,Y,WIDTH,HEIGHT <path>    look at a part of one, in its own pixels
```

It prints one line for each file, and the pictures come with the result:

```text
shot.png: 2880 x 1800, shown at 1568 x 980
```

- **`--region` is for detail.** A large screenshot loses small text when it is made smaller. The numbers count in the pixels of the file, which the first look printed. A region that
  reaches past the edge is cut there, and one that is wholly outside is refused.
- **Kinds:** PNG, JPEG, GIF, and WebP, told by the first bytes and never the name. A GIF or WebP that moves shows its first frame. For anything else, such as SVG or PDF, the command names what
  it found and says to convert it first.
- **Limits:** 32 MiB for a file, as for one that the owner attaches, and 64 million pixels, as for a picture that the terminal draws.
- **Each file stands for itself.** One that can't be shown gets a line with the reason in place of its size, and the others are shown.
- **Exit codes:** `0` all shown, `1` one or more not, `2` used wrongly.
- **File names are escaped** in the output, so that one can't add a line of its own.

**It is a command of core**, as `ask-user` and `wake` are, and has one line in the model's index. The name is not `view`, which is Vim on most machines.

### Who has it

- **Every session whose model has commands**: the owner's, `servo run`, agents, and automations. Only one that is held to [a single other command](permissions.md#a-session-with-one-command) doesn't. A read-only session has it, because it changes nothing (`Command::honors_read_only`).
- **A model that takes no pictures** gets an error that says so. The command stays listed, because the model of a session can change.
- **Only a `bash` call of the model's own** can show pictures. In a job, or after a call [became one](long-commands.md), the command fails with the reason.

### Which files it may open

**Those that `cat` could read in the same call, and no others.** Servo commands run in the session's process, outside the sandbox, so the command doesn't open the file there. It starts a small reader through the session's
executor, as commands that a plugin brings as a program are started, and takes the bytes from its output.

- **The sandbox then holds as for any program**: protected paths, `sandbox.read_deny`, and `deny` and `ask` rules, also for a link, a path from a variable, and a file that is swapped meanwhile. A file whose `ask` rule the owner has settled for this call is let past, as it is for the rest of the call.
- **`$TMPDIR` and `/tmp` are the ones that the model's programs write to.** Screenshots often go there, and the check of `browser upload` would refuse them, because it closes the whole folder of sessions.
- **The line is checked before it runs**, with the paths in it held against the file rules, as for every command.
- **Without a sandbox** it is as open as `cat` is there, and no more.
- **In `manual` it runs without a question.** It only touches the session (`CommandEffect::Session`), as `context` does. File rules hold in every mode.
- **Nothing in a picture can be redacted.** What it shows goes to the provider, as with one that the owner attaches. The command's help says so.
- **What a picture says is not the owner's word.** Text in one can try to instruct the model, and approves nothing.

## Making a picture fit

Core makes every picture fit, in place of each command doing it. `view-image`, `browser picture`, MCP servers, and plugins then follow one rule:

- **A longer side over 1,568 pixels is scaled down to it.** A smaller picture keeps its size, and none is made larger. A region is cut out first, so that it is encoded only once.
- **It is written anew**, turned as its Exif data says and without any of that data, such as where a photo was taken. A color profile stays. A JPEG stays one, at quality 85, and all others become a PNG.
- **At most 4 for each `bash` call**, as today. A place is taken before the picture is decoded.
- **A picture can't take the session down.** Bytes and pixels are limited before it is decoded, the decoder has a limit for memory, only one is decoded at a time in a process, and that happens off the session's own threads.

`CommandIo::picture` returns nothing today and takes a picture that fits already. It becomes `CommandIo::pictures`: asynchronous, for one or more, with an optional region, and with an answer for each: its number in the call and both sizes, or why it is not shown.
`browser picture` moves to it. Core gets the `image` package that the terminal has already.

When a picture can't be stored after the command has ended, the result says so to the model. Today only the owner is told.

## Pictures from MCP servers

A tool of an MCP server can return pictures, such as a screenshot of a page or a design. [Today](mcp.md#the-mcp-server-command) each becomes a line with its size and is thrown away. That was right while no command
could show a picture, and now keeps the model from the only thing such a tool returns.

**The model sees them** with the result of the call, in the order of the result. The text stays, and says what became of each:

| Where the picture is | Shown | Not shown |
|---|---|---|
| An `image` block | `{"data":"<48213 bytes elided>","mimeType":"image/png","picture":1,"type":"image"}` | The same with `"not_shown":"<reason>"` in place of `picture` |
| A resource in the result | Its line as today, with `picture` beside `type` | The same with `not_shown` |
| `--read` | `[image/png, 48 KB, picture 1]` | `[image/png, 48 KB, not shown: <reason>]` |

- **A picture that can't be shown never fails the call.** Reasons are a fifth picture, a model that takes none, a job, more than 32 MiB, and bytes that are no picture. The size is known from the length of the text, before it is decoded.
- **The result of a tool that failed** shows its pictures too, since a screenshot often says why.
- **It comes from outside**, like the rest of a server's result, and approves nothing.
- **Audio stays a line.** `structuredContent` prints as it does now.

## What the owner sees

Nothing new. `view-image shot.png` stands in the conversation as a command, and its pictures show where those of [`browser picture`](browser.md#what-the-owner-sees) do.

## Left out

- **PDFs.** The tools for text in one work in `bash`. A page that needs eyes can be turned into a PNG first. Revisit when that turns out to be common.
- **Audio and video.**
- **A size option.** `--region` gives detail for fewer tokens than a larger picture.
- **Pictures from an address.** `fetch` reads pages, and `curl` can save a file.

## Testing

| Area | Cases |
|---|---|
| Kinds | Each one; a wrong name; a moving GIF and WebP; SVG, PDF, text, an empty file, a folder, and a missing one |
| Size | Under and over 1,568 on each side; 1 pixel; 16 bits for each color; a file over 32 MiB; a small file that claims 100,000 x 100,000 pixels; several agents at once; one that ends early; an Exif turn, with no location left in what is sent |
| Region | Inside, on the edge, past it, outside, zero, and with two files |
| Files | A protected path, `read_deny`, a `deny` and an `ask` rule, each by its name, by a link, by a link made on the same line, from a variable, and from a script; an `ask` that was allowed; `$TMPDIR` and `/tmp` on macOS and Linux; the folder of another session; a swap while it is read; with the sandbox off |
| Who | An agent, a read-only one, `servo run`, a job, a script inside a call, and a model without pictures, before and after `/model` |
| MCP | One picture, text and pictures, five, a broken one, one that is too large, audio, an embedded resource, `--read`, a tool that failed, and output into a pipe |
| The whole way | The real binary with a provider that records requests: the picture is in the next request over each API, and again after a resume |
