---
type: Open Questions
title: Open product questions
description: Product questions that are unresolved and shape what gets built next.
tags: [spec, product, questions]
status: draft
generated: { by: "copilot-cli/1.0.124-3", at: "2026-12-13T04:26:31Z" }
---

# Open product questions

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [PRD](../PRD.md) · **Delivery**: [Roadmap](../ROADMAP.md)

Open, not forgotten: each item below changes scope if answered the other way. Answered questions move into the PRD rather than being deleted.

Only items the owner explicitly deferred or the interview left as assumptions to test.

- **Desktop app details** (canvas and extension interfaces): deferred to desktop design, because they depend on how the plugin interface holds up.
- **WASM plugins**: deferred; reconsider only if out-of-process plugins prove too slow or too hard to distribute.
- **Response fidelity and redaction:** decide whether full response inspection needs original provider wire bytes; it must not weaken the prohibition on logging credentials.
- **Assumption to test: frontier minimalism transfers to servo.** FreeHand's results may depend on details of its prompt and context handling. Cheapest test: compare the eval baseline with FreeHand on the same 10 tasks and model.
- **Assumption to test: parity fits in plugins.** Subagents, `/btw`, canvases, and workflows are assumed buildable on the extension points. Cheapest test: write the subagent and `/btw` plugins and count any loop changes they need.
- **Assumption to test: the owner will switch.** Cheapest test: the habitual-use metric.
