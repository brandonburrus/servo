---
type: Log Entry
---

- A plugin that [tells the model something once](../tech/plugin-system.md) forgets it when the model was told, and not when it answers the hook. A message that is refused in between keeps it.
- What Servo itself says in a [turn that ends before it is read](../tech/agent-loop.md) stays for the next turn.
- A yes that [could not be saved](../tech/permissions.md#asking-the-owner) gives the call of an agent a result, where it had none.
- A command that reads a slow pipe [connects to the session after it](../tech/plugin-system.md), so the session no longer closes its connection first.
