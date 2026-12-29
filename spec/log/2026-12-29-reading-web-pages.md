---
type: Log Entry
---

- The model can [read a web page](../tech/web-pages.md) with `fetch` (`S152`, [ADR-0152](../adr/0152-an-address-the-owner-gave-is-opened-without-a-check.md)). An address that the owner typed or a search
  found opens without a permission check, and one that needs a browser comes through the owner's search service. The `user_message` hook now has what the owner typed by itself.
- The model can [search the web](../tech/web-search.md) through Tavily, Firecrawl, Exa, or the owner's own SearXNG server (`S1010`, `S151`, `S951`, `S952`). The first search asks for a
  service and its key. The keyless trial and its halt wait for Exa's answer (`S953`), so the first box has no trial yet. The settings are under `experimental` until release.
- `CommandIo::ask_question` says how a question ended, in place of one error for every end but an answer, and a plugin's command can
  [ask for a secret](../tech/plugin-system.md). **Breaking** for the SDK. The protocol of a session's socket is `4`.
