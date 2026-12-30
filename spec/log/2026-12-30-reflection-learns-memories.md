---
type: Log Entry
---

- [Reflection](../tech/reflection.md#what-is-built) reads finished sessions and changes memories by them (`F194`: `S926`, `S927`, `S930`), off by default. The rest of the feature is planned.
- It [runs only by itself](../adr/0159-reflection-runs-by-itself-and-is-set-up-on-a-page.md): picking a session on `/reflect` and `/reflect auto` are gone, and `/reflect setup` sets it up.
- `memory.approve` takes [`reflection` and `both`](../tech/memory.md#configuration), and messages say which parts [the owner typed](../tech/protocols.md#event-schema).
