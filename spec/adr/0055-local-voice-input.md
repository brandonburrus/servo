---
type: Architecture Decision Record
title: "ADR-0055: Voice input is a plugin that transcribes locally with Nemotron and never sends"
description: "Speech becomes editable text in the prompt field through a local NVIDIA Nemotron model, English by default and multilingual by config; NVIDIA's NeMo-Speech.cpp runs it, chosen by a measured trial."
tags: [spec, adr, voice, plugins]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-22T00:00:00Z" }
---

# ADR-0055: Voice input is a plugin that transcribes locally with Nemotron and never sends

**Status**: Accepted
**Date**: 2026-12-22
**Deciders**: @brandonburrus

## Context

The PRD names voice among the features the owner uses in other tools. The roadmap planned it
for the desktop app only (`S189`). The owner chose NVIDIA's Nemotron speech models, with English as
the default and multilingual as a choice.

| | English | Multilingual |
|---|---|---|
| Model | `nemotron-speech-streaming-en-0.6b` | `nemotron-3.5-asr-streaming-0.6b` |
| Languages | English | 32 locales that transcribe, or detected |
| License | NVIDIA Open Model License | OpenMDW-1.1 |
| Commercial use | Yes, per its card | Yes, per its card |
| NVIDIA's 8-bit GGUF file | 700 MB | 742 MB |
| Full-precision ONNX files `parakeet-rs` loads | about 2.5 GB | about 2.6 GB |

Both stream, and both write punctuation and capitals.

## Decision

1. **Transcription is local.** Audio never leaves the machine and is never written to
   disk, the session log, or the diagnostic log.
2. **The transcript goes into the prompt field and is never sent by itself.** The owner
   edits it and presses Enter.
3. **It is a removable plugin, `voice`**, behind its own Cargo feature. The feature joins
   the default build only when the static Linux build passes with it.
4. **Config names a language, not a model.** `en` is the default and uses the English
   model. A locale such as `de-DE`, or `auto`, uses the multilingual one. A model can then
   be replaced without breaking a config.
5. **The model is downloaded on first use, after the owner agrees.** Servo shows the size,
   the source, and the license, checks the file against a hash fixed in the build, and
   keeps it under the servo home.
6. **It runs where the owner is.** The microphone belongs to the surface, so the plugin works
   in the terminal and not in the [session's host](../tech/detached-sessions.md). The terminal
   comes first, and the desktop app can use the same parts.
7. **Recording and recognition run in a helper process**, started when it is needed and ended when it
   sits idle. A model of this size takes about as much memory as its file, and ending the
   process is the only sure way to give all of it back. A crash in native code then costs one
   recording and not the terminal. It sends only text, so audio never leaves it.
8. **The agent is not given it.** Its commands are hidden from the agent and refused under
   `SERVO_BASH`, because a microphone is sensitive. What runs outside the sandbox may still be able to
   record, since macOS gives access to the whole terminal app, and Servo says so.
9. **NVIDIA's NeMo-Speech.cpp runs the model**, at the size and speed the trial below measured.

<a id="the-trial"></a>

### NeMo-Speech.cpp runs the model

There were two candidates:

| | [`parakeet-rs`](https://crates.io/crates/parakeet-rs) | NVIDIA's `NeMo-Speech.cpp` |
|---|---|---|
| Form | Rust crate, on ONNX Runtime or `burn` | C++ program |
| Model files | Converted by the crate's author | Published by NVIDIA |
| Download | about 2.5 GB | about 0.7 GB |
| Fit | Links in, so the helper is `servo` itself; needs a native library with the default backend | A second program to ship |

`parakeet-rs` is out. Its author publishes these models at full precision only, which is over the
download limit, and the smaller conversions are other people's uploads.

NeMo-Speech.cpp is a second program, and Servo does not ship it. The first use downloads NVIDIA's release
archive beside the model, checked against a hash fixed in the build, which the owner approved on
2026-12-25. Its C library is not linked, because the workspace forbids `unsafe`, and the static Linux build
passes without it.

The trial ran on the owner's Mac, on 50 dictated coding prompts, which are full of names and
symbols. The limits set before it were:

| Measure | Limit |
|---|---|
| From the end of a word to its text | p95 at most 1 s |
| Memory of the helper | At most 1 GB |
| Download | At most 1 GB |
| Words wrong, names and symbols left out | At most 10% |

Measured on 2026-12-25 on an M1 Pro with 16 GB, with the English model on the GPU and the 50 prompts read
by two of macOS's voices:

| Measure | Result |
|---|---|
| From the end of a word to its text | p95 0.56 s |
| Memory while running | about 1.6 GB, over the limit |
| Download | 707 MB |
| Words wrong, names and symbols left out | 1.9%, and 8.2% with them |

It takes about 11 seconds to load. On the CPU of the same Mac, which was busy, p95 was 6.5 s, so a machine
without an Apple GPU may not keep up. The owner's own voice and the multilingual model are not measured yet.

The owner accepted the 1.6 GB on 2026-12-25, because the memory is taken only around dictation and no
approved alternative does better. If the multilingual model proves as good at English, one model can serve
every language.

## Alternatives Considered

### A hosted transcription API
- **Pros**: no download; small binary.
- **Cons**: sends the owner's voice to a third party and needs another key.
- **Why rejected**: local models are good enough to try first.

### Send the audio to the session's model
- **Pros**: nothing to install where the model takes audio.
- **Cons**: most models do not; the owner cannot fix a misheard word before it is acted on.
- **Why rejected**: it breaks rule 2. `servo run --attach` already sends a recording.

### Leave it to the operating system's dictation
- **Pros**: nothing to build.
- **Why rejected**: the owner wants the same feature on every platform and a choice of
  model. It remains a good answer for anyone who does not want the download.

## Consequences

- **Easier**: long prompts can be spoken in any supported language, offline.
- **Harder**: a large download, about 1.6 GB of memory while it is in use, a native audio
  dependency, and a new kind of contribution, since a plugin cannot put text in the prompt field
  today.
- On macOS the microphone permission belongs to the terminal app, not to Servo, so the
  first use can fail until the owner grants it there.

## Revisit When

- The trial shows neither runtime keeps up with speech on the owner's machine.
- NVIDIA changes a model's license.

## Related

[Tech spec: Voice input](../tech/voice.md) · [ADR-0002](0002-compile-time-plugins-then-jsonrpc.md) · [Roadmap: F128](../ROADMAP.md)

Sources: [English model](https://huggingface.co/nvidia/nemotron-speech-streaming-en-0.6b) · [multilingual model](https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b) · [`parakeet-rs` model files](https://huggingface.co/altunenes/parakeet-rs)
