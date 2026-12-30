---
type: Log Entry
---

- [Chromium goes into the Mac app](../tech/browser.md#delivering-chromium). A prototype (`S743`) showed that it works in a Tauri app and
  cannot be kept beside it, because its sandbox lets its processes read only the app.
- The browser [sends nothing to Google by itself](../tech/browser.md#what-chromium-asks-for-by-itself), by owner decision, and one proxy knows each profile by its password.
