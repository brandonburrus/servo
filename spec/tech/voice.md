---
type: Technical Spec
title: Voice input
description: "The planned voice plugin: how speech becomes editable prompt text, its configuration, model download, privacy rules, and failure behavior."
tags: [spec, tech, plugins, voice]
status: draft
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Voice input

**Status**: Planned, nothing is built · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F128`) · **Decisions**: [ADR-0055](../adr/0055-local-voice-input.md)

The `voice` plugin turns speech into text in the prompt field. It runs on the owner's
machine and never sends a message. The names below are proposals: the config keys, the key
binding, and the SDK contribution need the owner's review before they are built.

## Using it

1. The owner presses the voice key or types `/voice`.
2. The status row shows that the microphone is on, for as long as it is on.
3. Text appears at the cursor as it is recognized. Words still being recognized are drawn
   apart from settled ones, and only settled text stays.
4. The same key stops recording and keeps the text. `Esc` stops and removes what this
   recording added. Text that was already in the field is never touched.
5. The owner edits and sends as usual.

Recording also stops when the surface loses its session, opens the editor, or reaches the
time limit. It works while a turn runs, since it only fills the prompt field.

## Configuration

```jsonc
"voice": {
  // "en" (default): the English model. A locale such as "de-DE", or "auto" to detect
  // the language: the multilingual model.
  "language": "en",
  // The longest one recording runs, in seconds.
  "max_recording_s": 300
}
```

The entry is user-only. A project cannot turn on a microphone or choose its language. A
locale the model does not transcribe is a config error that lists the ones it does. The key
is changed in the keybinds file like any other.

## The model

- Nothing is downloaded until the first use. Servo then names the model, its size, its
  source, and its license, and asks. Declining leaves voice off and asks again next time.
- The file goes to `<servo home>/models/voice/`, is written to a temporary name, checked
  against a SHA-256 fixed in the build, and only then renamed. A failed check deletes it.
- An interrupted download resumes or restarts and never leaves a file that looks complete.
- The model loads on first use and is unloaded after it sits idle.

## Privacy

- Audio is held in memory while it is being recognized and then dropped. It is never
  written to disk, logged, traced, or sent.
- The transcript is ordinary prompt text. It reaches the session log only when the owner
  sends it, through the same redaction as typed text.
- The microphone opens only on the owner's key or command. A model, a hook, and a command
  the agent runs cannot open it, and `/voice` is hidden from the agent.

## When it cannot work

Each case says what happened and what to do, and leaves the prompt field as it was:

| Case | What the owner is told |
|---|---|
| No microphone, as over SSH | Voice needs a microphone on the machine Servo runs on |
| macOS refused access | Which terminal app needs the permission, and where to grant it |
| No network for the first download | The model is not installed, and how to retry |
| Recognition falls behind speech | A warning; recording continues and the text catches up |
| Recognition fails | The settled text is kept and recording stops |

`servo run` has no voice input.

## What the SDK needs

A plugin cannot write into the prompt field today. The plugin needs a contribution that
offers a frontend a source of text: start, partial text, settled text, stop, and error. The
frontend owns the field, the key, and the drawing, so the desktop app can use the same
source. Capture and recognition run off the session and drawing tasks.

## Tests

- **Unit**: partial and settled text, `Esc`, the time limit, locale checks, and the
  download's hash and resume behavior, with a fake source of audio and a fake recognizer.
- **End to end**: a recorded clip in place of the microphone produces text in the prompt
  field, nothing is sent until Enter, and no audio is left on disk.
- **By hand**: a real microphone on macOS, including the first refusal of permission.
