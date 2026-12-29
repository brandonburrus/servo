---
type: Log Entry
---

- A session that an app opens [searches its project once](../tech/config.md), not twice: `servo rpc` tells the host where the files are, as the terminal does.
- A session that an app opens in a trusted project no longer waits for [the search of the whole project](../tech/config.md), which follows once it is open, as for the
  first session of a terminal ([ADR-0151](../adr/0151-sessions-of-apps-check-the-files-they-know-first.md)), by owner decision. Before, the search was made twice.
