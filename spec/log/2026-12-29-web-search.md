---
type: Log Entry
---

- The model can [search the web](../tech/web-search.md) through Exa's free trial, or through Tavily, Firecrawl, Exa, or the owner's own SearXNG server (`S150`, `S151`, `S950` to `S952`, `S1018`). The first search asks
  which, and at the trial's limit the session waits until the owner sets a service up or goes on without. The owner decided to use the trial without asking Exa. The settings are under `experimental` until release.
- `CommandIo::ask_question` says how a question ended, in place of one error for every end but an answer, and a plugin's command can
  [ask for a secret](../tech/plugin-system.md). **Breaking** for the SDK. The protocol of a session's socket is `4`.
