---
type: Technical Spec
title: Pictures
description: "The image command and pictures from MCP servers: which files the model may look at or show the owner, how a picture is made small enough, what the model reads beside it, and what happens where a picture can't go."
tags: [spec, tech, attachments, mcp, permissions]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-31T00:00:00Z" }
---

# Pictures

**Status**: Built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F232`, `F238`)

The model makes a chart, takes a screenshot in a test, or gets a mock, and looks at it with `image view`. With `image show` it puts one in the conversation for the owner. It also sees the pictures that MCP servers return, and those of
[`browser picture`](browser.md#pictures-for-the-model). What the model sees goes one way: `CommandIo::pictures`, their record in `tool.finished`, and [every provider API](provider-apis.md#rules-for-every-encoder).

## The `image` command

```text
image view <path>...                           look at up to 4 picture files
image view --region X,Y,WIDTH,HEIGHT <path>    look at a part of one, in its own pixels
image show <path> [-c <caption>]...            show up to 4 to the owner
image show --compare <before> [-c <caption>] <after> [-c <caption>]
```

Alone it asks for whom the picture is, and fails. What `show` does is [below](#showing-the-owner-a-picture).

`view` prints one line for each file, and the pictures come with the result:

```text
shot.png: 2880 x 1800, shown at 1568 x 980
shot.png: 2880 x 1800, region 1200,40,600,300
spec.pdf: not shown: it is a PDF, so convert it to a PNG first
```

The size at which it is shown is left out when nothing was made smaller.

- **`--region` is for detail.** A large screenshot loses small text when it is made smaller. The numbers count in the pixels of the file, which the first look printed. A region that
  reaches past the edge is cut there, and one that is wholly outside is refused.
- **Kinds:** PNG, JPEG, GIF, and WebP, told by the first bytes and never the name. A GIF or WebP that moves shows its first frame. For anything else, such as SVG or PDF, the command names what
  it found and says to convert it first.
- **Limits:** 32 MiB for a file, as for one that the owner attaches, and 64 million pixels, as for a picture that the terminal draws.
- **Each file stands for itself.** One that can't be shown gets a line with the reason in place of its size, and the others are shown.
- **Exit codes:** `0` all shown, `1` one or more not, `2` used wrongly.
- **File names are escaped** in the output, so that one can't add a line of its own.

**It is a command of core**, as `ask-user` and `wake` are, and [the model hears of it](#how-the-model-learns-of-it) once there is a picture. The name is one word for both, since a model that looks at a picture often shows it next. It is not `view`, which is Vim on most machines.

### How the model learns of it

The owner chose on 2026-12-31 that the prompt doesn't list the command, because most sessions have no picture. The first time that a picture file is named, a short message of Servo's tells the model, after what named it:

```text
A picture file was named above. `image view <path>` shows you a PNG, JPEG, GIF, or WebP file, `image show <path>` shows it to the user, and `image --help` says more.
```

A model that takes no pictures hears only of `show`, and an agent only of `view`. An agent whose model takes none hears nothing.

- **What counts** is a name that ends in `.png`, `.jpg`, `.jpeg`, `.gif`, or `.webp` in a message, a command, or its output. An address on the web and a pattern such as `*.png` don't.
- **It is said once**, and again only when a compaction took it out and another file is named. A model that ran `image view` or `image show` knows it.
- **The prompt stays as it is**, so nothing that the provider has cached is lost.

### Who has it

- **Every session whose model has commands**: the owner's, `servo run`, agents, and automations. Only one that is held to [a single other command](permissions.md#a-session-with-one-command) doesn't. A read-only session has it, because it changes nothing (`Command::honors_read_only`).
- **`show` is for a session that the owner talks to.** An agent gets an error that says to name the file in its answer. In `servo run` the pictures are kept and are in `--json`, and print nothing.
- **A model that takes no pictures** gets an error from `view` that says so. It can still `show` one.
- **Only a `bash` call of the model's own** can do either. In a job, or after a call [became one](long-commands.md), the command fails with the reason.

### Which files it may open

**Those that `cat` could read in the same call, and no others.** Servo commands run in the session's process, outside the sandbox, so the command doesn't open the file there. It starts a small reader through the session's
executor, `cat`, and takes the bytes from its output. `CommandIo::read_file` does that for any command, in a `bash` call of the model's own.

- **The sandbox then holds as for any program**: protected paths, `sandbox.read_deny`, and `deny` and `ask` rules, also for a link, a path from a variable, and a file that is swapped meanwhile. A file whose `ask` rule the owner has settled for this call is let past, as it is for the rest of the call. One that
  only the sandbox finds, because a variable or a script named it, is refused and not asked about.
- **`$TMPDIR` and `/tmp` are the ones that the model's programs write to.** Screenshots often go there, and the check of `browser upload` would refuse them, because it closes the whole folder of sessions.
- **The line is checked before it runs**, with the paths in it held against the file rules, as for every command.
- **Without a sandbox** it is as open as `cat` is there, and no more. The `cat` that reads is one that no command of the session could have put on `PATH`.
- **In `manual` it runs without a question.** It only touches the session (`CommandEffect::Session`), as `context` does. File rules hold in every mode.
- **Nothing in a picture can be redacted.** What `view` opens goes to the provider, as with one that the owner attaches. What `show` opens goes nowhere but the session. The command's help says so.
- **What a picture says is not the owner's word.** Text in one can try to instruct the model, and approves nothing.

## Showing the owner a picture

`image show` puts pictures in the conversation, between the work before it and the words after it. The model does not see them, and nothing of them goes to a provider.

```text
before.png: shown to the user, 2360 x 1280
spec.pdf: not shown: it is a PDF, so convert it to a PNG first
```

- **The file is kept as it is**, unscaled, among the session's own files. It stays when the model's file changes or is deleted, and goes with the session. A fork has it, and an export names it.
- **The same rules hold as for `view`**: which files it may open, kinds, 32 MiB, 64 million pixels, 4 for each `bash` call, and the exit codes. The four of `show` are counted apart from those of `view`.
- **A caption** goes after its picture with `-c`. It is plain text on one line, redacted as output is.
- **`--compare` takes two**, the one before and the one after. Both need the same proportions, to within the rounding of one pixel. Otherwise they stand side by side, and the command says so.
- **Once the call is over**, the event `pictures.shown` holds the pictures of one command, with their names, captions, and sizes. A picture that can't be stored then is left out, and a note ahead of the result tells the model.
- **For plugins** it is `CommandIo::show`, with `CommandIo::show_refusal` beforehand. [`browser picture --show`](browser.md#pictures-for-the-model) uses it.

### In the Mac app

The owner approved the screens and the slider on 2027-01-02.

- **They stand in the conversation**, not in the folded work. Several share a row, each as wide as its proportions ask, at most 360 points high and never larger than the picture is. Under each is its caption, or its name. Their room is kept before they are read, so nothing moves.
- **A click opens one large**, with the arrows for the others.
- **Two that are compared lie over each other**, with a line between them that is dragged, or moved with `←`, `→`, `Home`, and `End`. A double click puts it back in the middle. The captions stand under the two sides. Over the pictures are, on hover, a switch to side by side and a larger view, which also has the line.

### In the terminal

- **Where the terminal [draws pictures](terminal-attachments.md#an-image-in-the-transcript)**, several stand side by side when each gets 28 columns, and one under the other when not. Each has `Image · before.png` and its caption over it. Two that are compared stand the same way, since nothing can be dragged there.
- **Everywhere else** a row names each, with its caption beside it.
- **A click on a name or a picture opens it** in the machine's own program for pictures. What a session keeps has no ending that such a program knows, so a copy with one is put beside it, and goes with the session. In a session on [another machine](rpc.md#over-ssh) it says that it can't be opened here.

## Making a picture fit

Core makes every picture fit, in place of each command doing it. `image view`, `browser picture`, MCP servers, and plugins then follow one rule:

- **A longer side over 1,568 pixels is scaled down to it.** A smaller picture keeps its size, and none is made larger. A region is cut out first, so that it is encoded only once.
- **It is written anew**, turned as its Exif data says and without any of that data, such as where a photo was taken. A color profile stays when it is about the colors that are sent and has at most 256 KiB. A JPEG stays one, at quality 85, and all others become a PNG.
- **A PNG over 3.75 MB becomes a JPEG**, on white where it was see-through, and a JPEG that is still larger gets a lower quality. Some providers refuse a picture of more than 5 MB in base64, and the session would then send it again with each request.
- **At most 4 for each `bash` call**, as today, and at most 16 are tried. A place is taken before the picture is decoded.
- **A picture can't take the session down.** Bytes and pixels are limited before it is decoded, the decoder has a limit for memory, only one is decoded at a time in a process, and that happens off the session's own threads.

`CommandIo::pictures` takes one or more, each with an optional region, and has an answer for each: its number in the call and both sizes, or why it is not shown.
`CommandIo::picture_refusal` says beforehand that none would be taken. Core uses the `image` package for it, as the terminal does.

When a picture can't be stored after the command has ended, a note ahead of the result says so to the model, and a warning to the owner.

## Pictures from MCP servers

A tool of an MCP server can return pictures, such as a screenshot of a page or a design.

**The model sees them** with the result of the call, in the order of the result. The text stays, and says what became of each:

| Where the picture is | Shown | Not shown |
|---|---|---|
| An `image` block | `{"data":"<48213 bytes elided>","mimeType":"image/png","picture":1,"type":"image"}` | The same with `"not_shown":"<reason>"` in place of `picture` |
| A resource in the result whose kind is `image/…` | Its [line](mcp.md#the-mcp-server-command), with `picture` beside `type` | The same with `not_shown` |
| `--read` | `[image/png, 48 KB, picture 1]` | `[image/png, 48 KB, not shown: <reason>]` |

- **A picture that can't be shown never fails the call.** Reasons are a fifth picture, a model that takes none, a job, more than 32 MiB, and bytes that are no picture. The size is known from the length of the text, before it is decoded.
- **The result of a tool that failed** shows its pictures too, since a screenshot often says why.
- **It comes from outside**, like the rest of a server's result, and approves nothing.
- **Audio stays a line**, and so does any other data.

## What the owner sees of what the model looks at

`image view shot.png` stands in the conversation as a command, and its pictures show where those of [`browser picture`](browser.md#what-the-owner-sees) do.

## Left out

- **PDFs.** The tools for text in one work in `bash`. A page that needs eyes can be turned into a PNG first. Revisit when that turns out to be common.
- **Audio and video.**
- **A slider in the terminal**, and comparing more than two.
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
| Shown | One, four, and five; a caption without a picture; two that can't be compared; an agent, a job, and a model without pictures; the file deleted afterwards; a fork and a resume; the line of the slider with the pointer and the keys; a terminal that draws pictures, narrow and wide, and one that doesn't |
| MCP | One picture, text and pictures, five, a broken one, one that is too large, audio, an embedded resource, `--read`, a tool that failed, and output into a pipe |
| The whole way | The real binary with a provider that records requests: the picture is in the next request over each API, and again after a resume |
