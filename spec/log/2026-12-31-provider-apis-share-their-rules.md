---
type: Log Entry
---

- Every built-in API reads [a failure](../tech/provider-apis.md#errors) by the same rules (a 402 is no credit, and an error that names nothing is retried) and sends its [key](../tech/providers.md) the same way.
- Replay keeps a frozen encoder for [every released version](../tech/providers.md) of `chat_completions`, which no longer includes 1, 2, or 5.
