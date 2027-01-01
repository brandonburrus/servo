---
type: Log Entry
---

- The CI job `Mac app window` is now `App E2E Tests`. It failed at random in 11 of 123 runs, mostly because each test copied the 360 MB test
  build of Servo into its own home, and turns waited for that on a slow disk. The [app's tests](../tech/mac-app.md#testing) now share one
  copy. With a disk limited to 100 MB/s, 8 of 42 tests failed before and none after. The pointer of the tests' screen also rests over
  the browser's toolbar now, since the page heard of it while a test dragged something.
