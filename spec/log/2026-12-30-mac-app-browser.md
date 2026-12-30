---
type: Log Entry
---

- The Mac app has the [browser](../tech/browser.md) that the model drives with `browser` and that the owner can take over (`F164`, `S744`). Pictures for the
  model, downloads, and a few more [are left](../tech/browser.md#not-built-yet).
- The owner can [annotate a page](../tech/canvases.md#notes): an element, an area, or a drawing, each with a note. The shortcut is `⇧⌘M`,
  because `⇧⌘N` starts a project. What the page says about them goes beside the message, never as the owner's words. An
  element has no picture, as planned for all of them.
- A page of the session's own server that goes to another site by itself stays where it is. The plan was to ask the owner.
- What an app and a session say to each other about it is [simpler than planned](../tech/browser.md#how-it-is-held-to-this): what the app has to know comes with the `state`.
- One crate of the app [may use `unsafe`](../adr/0157-the-mac-app-has-one-crate-with-unsafe-code.md).
- The event log is version 14, for the questions about sites, scripts, and files.
- A running session has `browser` as soon as the app opens it, [without a reload](../adr/0161-a-command-can-come-to-a-running-session.md).
- The page [no longer flickers](../tech/browser.md#what-lies-over-the-page) under a menu, tabs show
  [the site's icon](../tech/browser.md#the-icon-of-a-site), and the key of the cookies has a name of its own in the keychain.
- [Browser](../tech/browser.md): `Share with Servo` is at the left of the row under the page, and `Annotate` has moved there from beside the address, after it.
