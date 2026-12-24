---
type: Open Questions
title: Open product questions
description: Product questions that are unresolved and shape what gets built next.
tags: [spec, product, questions]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:59:23Z" }
---

# Open product questions

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [PRD](../PRD.md) · **Delivery**: [Roadmap](../ROADMAP.md)

Open, not forgotten: each item below changes scope if answered the other way. Answered questions move into the PRD rather than being deleted.

Only items the owner explicitly deferred or the interview left as assumptions to test.

- **Canvas and extension interfaces** (`F68`): deferred to their own design, after the [Mac app](../tech/mac-app.md) and the web interface. The owner chose three kinds: pages the model makes, a browser the model drives, and panels from plugins.
- **The browser in a canvas** (`F68`): decided on 2026-12-24, and open only in how it works out. It is Chromium in the form made for embedding (CEF), shown as a real view in the app's window and driven by the model with Chromium's own developer tools. The app downloads it, about 106 MB, when a browser canvas is first opened, and keeps it current apart from itself. macOS loads only code that the same team signed into a signed app, so the release workflow signs each CEF build and publishes it. CEF follows Chrome's security releases with a delay: on that day its newest stable build was 10 days old, and Chrome had shipped fixes 7 and 3 days before. The canvas has to say when its browser is out of date. A prototype has to show that a build that was downloaded later loads in the signed app, and how it feels. The web interface cannot hold a browser and needs another answer. The owner declined a Firefox that runs unseen and is shown as pictures.
- **WASM plugins**: deferred; reconsider only if out-of-process plugins prove too slow or too hard to distribute.
- **Programmatic tool calling** (`F132`): deferred, at the priority of cross-session memory. The model would write code, in Python or JavaScript, that calls Servo's commands and works on their results. It may mean a second tool, which would change [ADR-0001](../adr/0001-single-bash-tool-progressive-disclosure.md), and it needs an answer for sandboxing. A script the model runs in `bash` can already call any hosted command through its shim on `PATH`, so the design starts from what that lacks, such as typed results.
- **Cross-session memory** (`F131`): deferred until after the plugin RPC work. `AGENTS.md`, skills, and MCP servers cover it until then.
- **Assumption to test: parity fits in plugins.** Subagents, `/btw`, canvases, and workflows are assumed buildable on the extension points. Cheapest test: write the subagent and `/btw` plugins and count any loop changes they need. Evidence so far: `/btw` (`F55`) needed none to the loop's control flow; core gained a constructor for an in-memory fork and a flag that refuses a model's calls, and the SDK two defaulted methods ([ADR-0032](../adr/0032-btw-plugin-and-ephemeral-forks.md)). Subagents and workflows are still untested.
- **Assumption to test: the owner will switch.** Cheapest test: the habitual-use metric.
