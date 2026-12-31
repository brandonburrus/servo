---
type: Log Entry
---

- `agents.models` is the owner's to set, like `agents.critic_model`: a short model name decides which provider is sent a session's material.
- The budgeting hooks get 120 seconds, and the `pre_compaction` hook is held to the deadline of an automatic compaction.
- [Plugin system](../tech/plugin-system.md) now says that an agent's session compacts automatically, which it already did.
- [`/branch`](../tech/surfaces.md) refuses while any session in the checkout runs a turn, as the RPC that switches a branch does, and holds them until it is done.
