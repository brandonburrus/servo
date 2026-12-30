---
type: Log Entry
---

- The model can [read a web page](../tech/web-pages.md) with `fetch` (`S152`, [ADR-0152](../adr/0152-an-address-the-owner-gave-is-opened-without-a-check.md)). An address that the owner typed or a search
  found opens without a permission check, and one that needs a browser comes through the owner's search service. The `user_message` hook now has what the owner typed by itself.
