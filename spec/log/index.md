# Log entries

What changed in the spec, one file for each change, so that two branches never edit the
same one. `task spec:log` prints every entry, newest first, with the older ones that are
in [log.md](../log.md).

To add an entry, write `<date>-<what-changed>.md` in this folder, such as
`2026-12-30-git-over-ssh.md`:

```markdown
---
type: Log Entry
---

- An Agent Plugin can be added [over `ssh`](../tech/agent-plugins.md#installing).
```

The date is the day you write it, and links start from this folder. Two or three lines are
enough. For several changes, write several list items in one file. `task spec:check` reads
the name, the front matter, and the links.

If your branch still adds an entry to `log.md`, `task spec:log:move -- <what-changed>`
moves it to a file here and gives `log.md` back the text that it has on `main`. It also
settles a merge conflict in that file.
