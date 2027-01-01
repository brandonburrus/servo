---
type: Log Entry
---

- Release binaries are built with [one codegen unit](../tech/distribution.md), not 4. The archives of 0.34.0 for x86_64 came out at 35.2 and
  35.8 MiB, over the limit of 35, and the owner chose smaller binaries over a higher limit. One unit made the archive 11% smaller in a
  build on Linux, which took 17% longer.
