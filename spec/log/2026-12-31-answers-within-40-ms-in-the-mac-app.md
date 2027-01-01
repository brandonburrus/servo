---
type: Log Entry
---

- Every click and key in the Mac app [shows something within 40 ms](../tech/mac-app.md#the-window), however slow Servo is, as the owner asked.
- The window of the settings is made before anybody opens it and stays when it is closed, and its `servo rpc` goes on from the first time on. That costs the memory of one more page.
- A skeleton shows after 20 ms instead of 250, and the main window appears with one instead of waiting up to 0.7 s.
