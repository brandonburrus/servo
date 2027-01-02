---
type: Log Entry
---

- A page on a [canvas](../tech/canvases.md#how-a-page-looks) looks like the app by default, and keeps its own copy of those styles ([ADR-0187](../adr/0187-each-canvas-keeps-its-own-copy-of-the-styles.md), `S1155`).
  The app draws the Mermaid diagrams and charts of such a page, and the drawings stay with it (`S1156`).
- A canvas has an [icon](../tech/canvases.md#where-canvases-are) in the tab bar, from the model, its plugin, or the owner, who has the same icons to choose from as for a project (`S1157`).
