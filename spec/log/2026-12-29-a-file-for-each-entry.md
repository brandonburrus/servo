---
type: Log Entry
---

- Each change writes its log entry [in a file of its own](index.md), because every open pull request edited the top of
  [log.md](../log.md) and conflicted after each merge: in 192 of the 223 conflicting merges since 2026-12-26.
- The tables of the [roadmap](../ROADMAP.md) and the list of [decision records](../adr/index.md) are printed by `task spec:roadmap`
  and `task spec:adrs`, and no longer kept in a file. `task spec:check` refuses two records with one number.
