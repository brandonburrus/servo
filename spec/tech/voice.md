---
type: Technical Spec
title: Voice input
description: "The voice plugin: how speech becomes editable prompt text, its configuration, model download, privacy rules, and failure behavior."
tags: [spec, tech, plugins, voice]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# Voice input

**Status**: Approved by the owner on 2026-12-22. Delivered · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md) (`F128`) · **Decisions**: [ADR-0055](../adr/0055-local-voice-input.md)

The `voice` plugin turns speech into text in the prompt field. It runs on the owner's
machine and never sends a message.

The owner approved the config keys, the key binding, the commands, the SDK contribution below, and the size
and speed the [trial](../adr/0055-local-voice-input.md#the-trial) measured.

## Using it

1. The owner presses `Ctrl+T` or types `/voice`. Without the plugin the key does nothing.
2. The prompt field's top edge shows at its right end that the microphone is on, for as long as it is on.
3. Text appears at the cursor as it is recognized. Words still being recognized are drawn
   apart from settled ones, and only settled text stays.
4. The same key stops recording. Words still being recognized settle first, and the text stays. `Esc`
   stops and removes what this recording added, and does not interrupt a running turn. Text that was
   already in the field is never touched. `Enter` stops and settles too, and does not send, so the last
   words can be read first. Typing also stops it.
5. The owner edits and sends as usual.

Recording also stops when the surface leaves its session, opens the editor, shows a question, or
reaches the time limit. It works while a turn runs, since it only fills the prompt field.

### Toggle or hold

`"record": "toggle"` is the default: one press starts, the next stops. With `"hold"`, recording lasts for
as long as the key is held, and letting go stops it as a second press would.

- **Holding needs a terminal that reports when a key is let go.** kitty, Ghostty, WezTerm, iTerm2,
  Alacritty, foot, Rio, and Warp do, and Servo already asks them to. In others, such as Apple's
  Terminal and inside tmux, Servo says so once and the key toggles.
- **Nothing said is lost at the start.** Recording begins with the press, also while the model is still
  loading, and that audio is recognized once it has. A status says that the model loads.
- A press shorter than 0.3 seconds records nothing and shows `Hold to record`.
- When the terminal loses focus while the key is down, recording stops, because letting go may not be
  reported.
- `/voice` always toggles, since there is no key to hold.

## Configuration

```jsonc
"voice": {
  // "en" (default): the English model. A locale such as "de-DE", or "auto" to detect
  // the language: the multilingual model, which transcribes 32 locales.
  "language": "en",
  // "toggle" (default): press to start, press again to stop. "hold": record while the
  // key is held.
  "record": "toggle",
  // The longest one recording runs, in seconds.
  "max_recording_s": 300
}
```

The entry is user-only. A project cannot turn on a microphone or choose its language. A
locale the model does not transcribe is a config error that lists the ones it does. The key
is changed in the keybinds file like any other.

## The model

- **NVIDIA's own program runs it**, `nemo-speech` from NeMo-Speech.cpp 0.4.0. Servo downloads the
  release archive for the machine, 7 to 9 MB, beside the model, 700 or 742 MB. It takes
  about 1.6 GB of memory while it runs, and about 11 seconds to load on an M1 Pro
  ([trial](../adr/0055-local-voice-input.md#the-trial)).
- Nothing is downloaded until the first use. Servo then names both files, their sizes, their
  sources, and their licenses, and asks. Declining leaves voice off and asks again next time. The
  download runs beside the session, and a status shows how far it is.
- The files go to `<servo home>/models/voice/`. Each comes from a revision fixed in the build, is
  written under a temporary name, checked against a SHA-256 also fixed in the build, and only then
  renamed. A failed check deletes it. One terminal downloads at a time, and another waits for it.
- An interrupted download resumes or restarts and never leaves a file that looks complete.
- **Recording and recognition run in a helper process**, which sends the terminal only text, and an app also how loud it is. The helper is
  `servo` itself, started under the name `servo-voice`. It starts `nemo-speech serve` on a free loopback
  port with an empty environment and a random key for that start, and streams audio to it over a
  WebSocket. Before it sends the key or any audio, it checks that what listens on that port is
  the program it started, or a process of that program's (`/proc` on Linux, `lsof` on macOS), and
  gives up with a message when it is not. The two end together, in one process group. The helper ends
  after 5 minutes without a recording, which gives all of its memory back, and at once when the
  terminal goes away. One that stops answering for 5 seconds is killed. One runs at a time on a
  machine, and a second terminal is told that voice is in use.
- The planned `servo storage` lists the files, and [trimming](storage.md) never removes them.
  `servo voice rm` does, unless a download runs or a helper has the files in use, which it says.
  It is built into the CLI, since plugins do not add verbs
  ([ADR-0051](../adr/0051-stop-kind-and-plugin-cli-verbs.md)). It and the helper are refused from a `bash`
  call.
- **The microphone** is opened through CoreAudio on macOS. On Linux the helper runs `parecord`, or `arecord`
  without it, because linking ALSA would break the static build.

## Privacy

- Audio is held in memory while it is being recognized and then dropped. It is never
  written to disk, logged, traced, or sent.
- The transcript is ordinary prompt text. It reaches the session log only when the owner
  sends it, through the same redaction as typed text.
- Servo opens the microphone only on the owner's key or command. `/voice` is hidden from the agent.
- **The terminal listens, not the session's host.** `/voice` is a command of the
  [surface](plugin-system.md#core-traits), so the program that records, the download, and its
  status belong to the terminal the owner speaks into, and other terminals of the session show nothing.
  After a reload the terminal drops or adds them when the plugin was turned off or on. Its settings
  are read only when the terminal starts, so a download that runs goes on.
- **On macOS, access is given to the terminal app, or to Servo.app where its helper records**, and so to everything that runs in it. The sandbox
  gives commands no way to audio, but a command that runs without it, a hook, or an MCP server could
  probably record as well. Servo says this before the first recording.

## When it cannot work

Each case says what happened and what to do, and leaves the prompt field as it was:

| Case | What the owner is told |
|---|---|
| No microphone, as in a terminal over SSH | Voice needs a microphone on the machine the terminal runs on |
| Neither `parecord` nor `arecord` on Linux | Which packages have them |
| macOS refused access, which records only silence | After 3 seconds of complete silence: which terminal app may need the permission, and where to grant it |
| No network for the first download | The model is not installed, and how to retry |
| The microphone stops during a recording | A warning; the words heard settle and stay |
| Another program answers on the speech program's port | Recognition could not go on; nothing was sent to it |
| Recognition falls behind speech | A warning; recording continues and the text catches up |
| Recognition fails, or its process ends | The settled text is kept and recording stops |

`servo run` has no voice input.

**With [detached sessions](detached-sessions.md)** the plugin is loaded by the terminal, not by the
session's host. The host sees only text the owner sent. A terminal that attaches to a session on another
machine later keeps its own microphone.

## What the SDK needs

A `Dictation` source ([contribution](plugin-system.md#other-contribution-traits)) offers a frontend
start, partial text, settled text, stop, and error. The frontend owns the field, the key, and the
drawing, so the desktop app can use the same source. In `auto`, a language tag that the model adds after a sentence is removed.

## Tests

- **Unit**: partial and settled text, `Esc`, both `record` values, with a short press, a lost
  focus, a terminal that does not report releases, and speech before the model has loaded, the
  time limit, locale checks, and the download's hash and resume behavior, with a fake source of
  audio and a fake recognizer.
- **End to end**: a recorded clip in place of the microphone produces text in the prompt
  field, nothing is sent until Enter, and no audio is left on disk. The helper ends when it is
  idle and when its terminal is killed, and one that hangs or crashes leaves the settled text. `Enter`
  while recording sends nothing.
- **By hand**: a real microphone on macOS, including the first refusal of permission.
