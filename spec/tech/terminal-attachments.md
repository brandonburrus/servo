---
type: Technical Spec
title: Terminal attachments
description: "The ways to attach an image, a PDF, or a recording in the terminal: a clipboard key, a pasted path, and an @path mention, with a placeholder that shows what the next message carries."
tags: [spec, tech, tui, attachments]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# Terminal attachments

**Status**: Approved by the owner on 2026-12-24 and built. Not checked yet: `Ctrl+V` against a real clipboard, on a Mac and on Linux · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F26`: `S229`, `S841`) · **Decisions**: [ADR-0007](../adr/0007-sandbox-as-pluggable-executor.md), [ADR-0062](../adr/0062-a-session-has-its-own-host.md)

A session stores and sends files (`F14`), and `--attach` on `servo` or `servo run` gives it some at the start.
These are the three ways to attach one while writing a prompt, and the placeholder in the field that shows
what the next message carries. In a terminal that can, a sent image is also drawn in the transcript.

The owner approved the key, the path rule, the placeholders, and the SDK and connection additions below.

## What can be attached

The kinds are the ones `Attachment::kind()` accepts, read from the file's first bytes and never from
its name. Each file is at most 32 MiB, and the files of one line are at most 128 MiB together.

| Kind | Placeholder in the field | Row in the transcript |
|---|---|---|
| PNG, JPEG, GIF, WebP | `[Image: shot.png]` | `Image · shot.png` |
| PDF | `[PDF: spec.pdf]` | `PDF · spec.pdf` |
| WAV, MP3 | `[Audio: memo.wav]` | `Audio · memo.wav` |

## Three ways in

### `Ctrl+V` reads the clipboard

A terminal sends nothing usable for a pasted image, so Servo fetches it. `prompt.attach_clipboard`
(`Attach clipboard image`, default `Ctrl+V`) is its [keymap](surfaces.md#tui-keymap) row.

- **The operating system's own tools read it**, chosen as `/copy` chooses its tool: `osascript` on
  macOS, `wl-paste` where `WAYLAND_DISPLAY` is set, `xclip` where `DISPLAY` is set, each found on
  `PATH`. No config key names a program, so no project or user config can change which one runs.
- **On macOS every image arrives as PNG.** One `osascript` call reads the clipboard's image through
  AppKit and prints it as PNG, so a TIFF from Preview or a browser is converted there. No second
  program runs and no file is written. On Linux the clipboard is asked for its types, and the first
  of `image/png`, `image/jpeg`, `image/gif`, and `image/webp` it offers is read. Others are refused.
- **A tool has 5 seconds**, then it is killed and the key is refused. The read runs off the thread
  that draws. A placeholder, `[Reading the clipboard]`, takes the cursor's place at once and becomes
  the file's, or goes away with the refusal. Typing continues, `Enter` waits for it, and removing
  it, clearing the line, or switching sessions stops the read. A second press while one is running
  does nothing. Over SSH (`SSH_CONNECTION` or `SSH_TTY`, as for `/copy`) the key is refused: it
  would read the wrong machine.
- **A clipboard image is named `pasted-N.png`**, with the extension of its kind. `N` starts at 1
  when the terminal starts. Only image data is read: a file copied in a file manager is not.

### A pasted path

Dragging a file onto a terminal pastes its path. A paste attaches when the whole paste is paths and
every path is a file that can be attached. The paste is read in this order:

1. The ends are trimmed. Each line is first tried whole, as it stands, so a name with spaces that
   nothing escaped is found.
2. If any line is not a file that way, the paste is split into words as a POSIX shell splits them:
   at blanks and line breaks, with single quotes, double quotes, and backslashes read as a shell
   reads them and nothing expanded. An unmatched quote makes the paste text.
3. A `file://` URL with no host or with `localhost` becomes its percent-decoded path, and a leading
   `~/` is the home folder. More than 10 items is text.
4. Each item must then be an absolute path of a regular file, links followed, that
   [may be read](#which-paths-may-be-read) and whose first bytes are an accepted kind.

**Anything else stays text**, exactly as today and without a warning: one item that fails any step
makes the whole paste text. So a pasted `/Users/me/src/main.rs`, a relative word, and a path inside
a sentence are still words for the model. When every item passes but a file is over a size limit,
the paste stays text and the refusal is shown. A paste into a question's answer box never attaches.

### An `@path` mention

- **A typed `@` that names an image, a PDF, or a recording attaches the file** when the line is sent.
  The path may be anywhere that may be read: relative to the session's folder, absolute, or under
  `~/`. `@"my shot.png"` names a path with spaces, and a pasted `@` names no file, as today.
- **Outside the session's folder, only an `@` typed in the field for this line counts.** In a line
  recalled from history or returned by the editor, an `@` reaches files inside the folder only, as
  a text mention does. Those lines keep no record of what was pasted, so a web page's text could
  otherwise name a file to send. A line put back after a refusal keeps its paste marks.
- **The words stay in the message as typed**, and no `<file>` block is added: the file rides as a
  part of the message. A text mention is unchanged: its text follows the line, at most 256 KiB, and
  it must stay inside the workspace.
- **The kind decides which it is.** A file whose first bytes are an accepted kind is attached. Any
  other file follows the text rules, so a text file outside the workspace is still refused.
- **One that cannot be attached does not stop the line**: it is sent as typed with a warning, as
  today.

## Lines of a file

Any surface can send lines of a text file or of a change that the owner selected, with the next message.
The [Mac app](mac-app.md) is to be the first. The terminal cannot select any, and shows a row such as
`File · src/limit.rs, lines 22-26` under a message that has them.

- **The surface sends what the owner saw**: `excerpts` [{`path`, `first`, `last`, `text`, `old?`, `part?`}] in `send`
  and `steer`. The host opens the file only to compare, so an edit that the agent makes in the meantime does not
  change what was asked about. `old` marks lines that a change removed.
- **The model gets a block after the text**, as for a text mention, with the line numbers:

  ```
  <file path="src/limit.rs" lines="22-26">
  ...
  </file>
  ```

  Removed lines have `version="old"` and are not compared. When the file no longer has the others where
  they were, or is gone, the block has `changed="true"`, so the model reads the file before it edits.
- **A part of the lines can be sent**: `part` marks a `text` that holds only some of the words, such as one name, and the block has `part="true"`.
  The numbers are those of the lines it is in. A formatted file shows its words without the marks between them, so they count as changed only when the lines no longer have
  the same words in that order.
- **It cannot pose as anything else.** `path` is checked as for a mention: inside the workspace,
  [readable](#which-paths-may-be-read), and without quotes, angle brackets, or line breaks. `<file` in the
  text is escaped as in a mentioned file. Nothing in it is read as a mention, and it is redacted like the
  rest of the message.
- **A text from outside the workspace** that the owner dropped on a surface goes the same way, as all of its lines under its
  absolute path. The host does not open the file, so it is never marked as changed. The path may not lead through a link or be protected.
- **What reads the blocks back learns the attributes** (`mention_block`, `split_mentions`). An older Servo
  shows them as part of the file's name.
- **The limits are those of text mentions**: 256 KiB for each and 1 MiB for a message, mentions included.
  At most 20 for one message.
- **A message to an agent carries none**, and neither does a command line.

## Which paths may be read

A pasted path and an `@path` attachment may name any file the owner can read, except a path under
one the sandbox always protects (`~/.ssh`, `~/.gnupg`, `~/Library/Keychains`, the user config file,
and Servo's own state, see [executors](executors.md#macos-containment)) or under an entry of
`sandbox.read_deny` ([configuration](config.md#configuration)). The rule holds whether or not the
sandbox is on. `servo run --attach` is unchanged and reads any path.

- **The opened file is what is checked.** A pasted path and an `@path` are both opened once, as a
  text mention is, and the bytes come from that open file. The file and each folder above it are
  compared with the denied ones by device and inode, so a link, a second spelling such as
  `/System/Volumes/Data/Users`, or a file swapped while it is read does not get past.
- **The session gives the surface the list** (`SessionRef::read_denied`), with the owner's own
  entries. When it cannot say, only files inside the session's folder are attached.

## The placeholder

- **One character in the pasted-text purple.** The cursor crosses `[Image: shot.png]` in one step, and
  `Backspace` or `Delete` removes it and drops the file. It goes in at the cursor, several pasted
  paths with one space between them. A name over 40 characters is cut with `…` in the label only.
- **No two labels of a line are the same.** A file whose label is already there gets a number, as in
  `[Image: shot.png 2]`, also when only the cut names are the same. The number stays with the file and is not given
  again on that line, so a label always means one file.
  The bytes are read then and held in memory, so a file that changes later is sent as it was read.
- **`Ctrl+E` writes each placeholder as its label.** When the editor returns, each held file is
  matched to the first occurrence of its label and becomes a placeholder there. A file
  whose label is gone is dropped, and a label typed by hand is text.
- **History keeps the text only.** A recalled line has no placeholder and no label.
- **The queue dock shows the line with its labels**, in the same purple. A queued message carries
  its files until it is sent. One that is [opened again](surfaces.md#messages-that-wait) has its
  files (`SessionDriver::take_queued`) as placeholders at the start of the line.
- **A command line carries no files.** On a line that starts with a typed `/` or `!`, an `@path` is
  not read, as today. With a placeholder in it, `Enter` leaves the line in the field and warns. A
  line that names a skill anywhere is the same, and an `@path` in it that would attach is sent as
  typed with a warning.
- **A message to an agent carries no files.** In a conversation opened from `/agents` a pasted path
  stays text and `Ctrl+V` is refused, because an agent is sent text only.
- **Files stay with their session**, as unsent text does, and are there again when it is shown. The
  [preview](sessions-screen.md#preview) of a session sends the files that its line already has. It attaches no
  new ones: a pasted path stays text, an `@path` is read as text, and `Ctrl+V` says to open the session.

## An image in the transcript

An image a message carried is drawn under its row in a terminal that shows images: kitty and
Ghostty, by the kitty graphics protocol. Everywhere else the row stands alone and nothing says that
an image could be shown (`S841`). The field and the queue keep the label.

- **It is text to the rest of the surface.** The protocol's Unicode placeholders put a character in
  each cell the image takes, with marks for the row and the column and the image's number as the
  colour. So an image scrolls, is cut off at the edge, and is covered by a list as any row is. Terminals
  that show images only at a cursor position (WezTerm, iTerm2, and those with Sixel) are not
  supported, because each scroll and box would have to move or erase the image.
- **The terminal is told by its name, never asked**, as for
  [notifications](visibility.md#notifications), because an answer would be read as typed keys. It
  must also have answered how it reports keys, which both do and a program in between, such as mosh,
  does not. tmux, screen, and Zellij show none, and neither does `NO_COLOR`, which takes the colour that
  names the image. Over SSH it works when `TERM` arrives, since the image goes through the
  connection and never as a path.
- **At most 60 columns and 16 rows, and half the window's rows**, in its own proportions and never larger than
  it is. A window with less than 8 columns for it shows the row alone.
- **The first bytes of the file give its size**, when its message is laid out, so no row moves when
  the image comes. The whole file is read, turned as its Exif says, and scaled on a thread of its own, one
  image at a time. Its rows are blank until the terminal has it. Of a GIF the first frame is shown.
- **A frame sends at most 256 KiB of an image**, so a slow connection does not hold up keys. The
  terminal holds 32 images; the one seen the longest ago is deleted for the next. All are sent again after a new window
  size or the editor, which clear the screen, and are deleted when Servo ends.
- **The image is read from the session's stored blobs**, so a resumed session, an older page, and the
  preview in `/sessions` show theirs. A blob that is gone, is damaged at its start, or has over 64
  million pixels leaves the row alone. One that fails later leaves its rows blank.

## Sending

- **Files go first.** The message holds the placeholder files in the order they stand in the line,
  then the `@path` files in the order first named, then the text, as
  [sessions](sessions.md#filesystem-layout) already commits. The text is the line with each
  placeholder and one space after it removed. A line of placeholders alone is a message of files, with no text part.
- **One message never carries the same bytes twice.** A second copy is dropped without a warning.
- **Steer and queue carry the files.** `SessionDriver::send` and `steer` take the same `Input`, and
  the terminal fills `Input::attachments`.
- **Whether the model takes a kind is known only at send.** The session checks `capabilities.parts`
  when it takes the message ([providers](providers.md#providers)), and the surface cannot ask
  earlier. A refused send puts the line and its files back in the field, in front of anything typed
  since, with its paste marks and the session's reason. A model with no declaration is sent every
  kind, as today.
- **Nothing leaves before the send.** The clipboard is read only on the key press: Servo never polls
  it and never reads it for a paste. Nothing is written to disk until the session stores a blob for
  each sent file. Redaction never reads a file, as today, so the placeholder is the warning.

## With a session in another process

**The client reads.** With [detached sessions](detached-sessions.md#the-connection) the terminal is
a client, and the clipboard, the path, and the denied check are all handled there. When the line is
sent the client uploads each file with the existing `attachment` call and names the ids in `send` or
`steer` ([protocols](protocols.md#session-connection)). The host checks each file again and holds at
most 128 MiB for a client. The host drops the files of a message once it is answered, taken or
refused, so the next send of a refused line uploads them again. A file removed from the line is let go with `attachment.release`. Text mentions stay the host's. The host reports the denied list in the `session` group of
`state`. The model gets no command for
any of this.

## SDK additions

```rust
pub trait SessionRef {
    /// Paths a person's attachment may not be read from: the protected paths and the
    /// resolved `sandbox.read_deny`, whatever the executor. `None` when it cannot say.
    fn read_denied(&self) -> Option<Vec<PathBuf>> { None }
}
```

On the connection, `attachment.release { attachment_id }` lets go of an uploaded file, and `StagedFile` and the
`files` a `queue.changed` lists have a `kind`, `bytes`, and `sha256`, so a client can draw, count, and compare
a file it did not read. `Attachment`, `AttachmentError`, `Input`, and the `attachment` call are as
built. Nothing in the log changes: a sent file is a part of its `user.message` and
`queue.changed` is not logged. A file removed from the field leaves no record.

## Failure modes

| What happens | What Servo does |
|---|---|
| `Ctrl+V` over SSH | `The clipboard here is not the one you copied on`. Hint: `copy the file to this machine and name it, as in @~/shot.png` |
| The clipboard holds no image, or on Linux one of another type | `The clipboard holds no image`, or `The clipboard image is <type>, which cannot be attached`. Hint: `copy an image as PNG, or name a file with @path` |
| No tool is on `PATH`, or the tool fails or takes over 5 seconds | `No clipboard tool was found` (hint: `install wl-clipboard or xclip, or name a file with @path`), `` `<tool>` could not read the clipboard: <its first line>``, or `` `<tool>` did not answer in 5 seconds`` (hint: `try again, or name a file with @path`) |
| A file is over 32 MiB, or the line would pass 128 MiB | `<name> is <N> MiB, over the 32 MiB limit for one attachment` (hint: `attach a smaller file, or cut the pages you need into one`), or `<name> would put this line over 128 MiB of files` (hint: `send what is attached first`) |
| An `@path` that is denied, empty, too large, or changed while read | `` `@x` was sent as typed: <reason>``. For a denied path the reason is `a protected path is never attached`, with the hint `copy the file elsewhere if it is meant to be sent` |
| A placeholder on a `/`, `!`, or skill line | `A command line cannot carry a file`. Hint: `remove the file, or send the line as a message` |
| `Ctrl+V` in a conversation with an agent | `A message to an agent cannot carry a file`. Hint: `name the file's path in the message` |
| An `@path` outside the folder in a recalled or edited line | `` `@x` was sent as typed: it is outside this folder, and this line was not typed here``. Hint: `type the @ again, or paste the path` |
| The model does not take the kind, the session cannot keep the file, or the host's 128 MiB is full | The line and files return to the field, with the session's reason. Hint: `remove the file, or change the model with /model` |

## Performance targets

| Metric | Target | Measured by |
|---|---|---|
| `Ctrl+V` to placeholder, 5 MiB image, not counting the tool's own time | p95 at most 50 ms | End-to-end test with a fake tool |
| Pasted path of a 32 MiB file to placeholder | p95 at most 150 ms | End-to-end test |
| A frame while a file or the clipboard is read | Never more than 16 ms late | End-to-end test with a tool that waits 4 seconds |

## Testing

[The end-to-end tests](../../testing/e2e/tests/tui/attachments.rs) cover every row. The unit tests
[beside the code](../../plugins/tui/src/attach.rs) cover what a test cannot time from outside: a file swapped while it
is read, and a place that is undone or taken over by another session while the clipboard is read.

| Area | Cases |
|---|---|
| Clipboard key | A fake tool for each platform gives a PNG; a JPEG on Linux; no image; another type; no tool; a tool that hangs; SSH; a second press; the key rebound; names count up; no read without the key; no file on disk before the send |
| Pasted path | A bare path; one with `\ `; quoted; a `file://` URL; `~/`; three paths; a relative word; a path in a sentence; a text file; a missing file; 11 paths; a denied path; a 33 MiB image; a paste in a question box; a name with spaces and no escapes; an unmatched quote; a denied file reached through a link and through a second spelling; a percent-encoded line break in a name |
| `@path` | An image in the workspace; one outside it; under `~/`; quoted; a text file outside; a denied path; a pasted `@`; the same file twice; a file swapped for a link while read; an outside path in a recalled line, an edited line, and a refused line, each with the `@` typed and pasted |
| Placeholder | The cursor crosses it; `Backspace` removes it; `Ctrl+E` keeps, moves, and deletes a label; two files of one name and two whose cut names are the same, with either label deleted and with both swapped; history recall; the queue dock; a `/`, a `!`, and a skill line; a conversation with an agent; the cursor moved, `Enter`, and a session switch while the clipboard is read |
| Sending | Files before text in the log; files alone; steer; queue; the same bytes twice; a model declared without `image`; the refused line returns with its files; resume shows the rows; a client in another process uploads, sends, and reuses the ids after a refusal |

| Image in the transcript | Each kind; an Exif turn; too large, too narrow, and missing; a file that ends early; a chunked image finished after it left the screen; a cleared screen; more than are held; sent and freed in a terminal like kitty, also after a resume; nothing sent in another terminal or in Zellij. A real kitty was tried by hand, Ghostty not yet |

## Decisions

| Decision | Why |
|---|---|
| Unicode placeholders only, so kitty and Ghostty | They follow the text, and the frame needs no second way to draw, scroll, and cover an image |
| No setting for images | A terminal that shows them does so without a question or a delay. A setting can follow if someone wants the rows back |
| Images are decoded and scaled here | The terminals take only PNG and raw pixels, and a screenshot of 5 MiB is a few hundred KiB at the size it is shown |
| A key reads the clipboard, not the paste | A terminal sends nothing for a pasted image, and an empty paste is not sent by all of them |
| The operating system's tools, no clipboard library | `/copy` already works this way, and a library would not link into the static Linux build |
| Refused over SSH | The tools would read the wrong machine, and few terminals let a program read an image from them |
| Any path except protected and read-denied ones, also with the sandbox off (the owner chose this over matching `--attach`) | Screenshots live outside the workspace, and a credential store is never what the owner means to send |
| A paste attaches only when all of it is absolute paths of acceptable files | Pasted text stays text in every other case, so a word such as `logo.png` or a path in a sentence is never read |
| `@path` leaves the words and adds no block, and a text mention stays inside the workspace | The model reads the name next to the image, and the guard on file text is unchanged |
| The model's kinds are checked only at send | The session owns that fact and already refuses there, so no second copy of the rule can drift |
| The client reads the file | The clipboard and the dragged file are on the machine the owner sits at |

## Out of scope

- **Images in the prompt field and in a reply.** Only what a message carried is drawn.
- **Images through tmux.** It passes them on only when `allow-passthrough` is on, which it is not by default.
- **Files on a line that loads a skill, and in a message to an agent.**
- **A client on another computer** (`F137`). Its denied list has to come from its own machine.
