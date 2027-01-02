---
type: Log Entry
---

- The browser's first tab no longer waits for Chromium's files to come from the disk. The app [reads them in the background](../tech/browser.md#delivering-chromium) when the owner looks at the browser, and still starts nothing of Chromium before a tab opens. The [target of 2 seconds](../tech/browser.md#performance-targets) now also counts after the Mac started, where GitHub's Mac is at 1.5 to 2.4.
