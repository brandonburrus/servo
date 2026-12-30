---
type: Log Entry
---

- The macOS files of a release are [compiled on Linux](../tech/distribution.md#where-each-is-built), and a Mac only links them.
  One of its builds came within 3 seconds of the 15 minute limit in 0.27.0.
- Three jobs [check the packaged crates](../tech/distribution.md#how-a-release-is-made) side by side, where one built them in 11 to 14 minutes.
