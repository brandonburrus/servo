---
type: Log Entry
---

- In the [Mac app](../tech/mac-app.md), the main window opens as large as the screen lets it be, or as the owner left it. Every window appears with what is in it, and the settings show the shape of their page while they load.
- A window waits a moment for its content, so that it does not open empty: the main one for the sessions and the conversation, for 0.7 s at most, and the settings for 0.4 s at most.
- The shell now lets the page say that it is drawn. Before, that was refused without a word, so every window opened only after its 2 s of waiting. A test holds that the page may use each command of the shell.
- WebKit paints nothing in a hidden window, so a window that opened showed an old picture of its page for a moment. It is now on the screen but too faint to see until the page is painted.
