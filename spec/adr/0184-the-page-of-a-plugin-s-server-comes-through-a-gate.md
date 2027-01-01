---
type: Architecture Decision Record
title: "ADR-0184: The page of a plugin's server comes through a gate"
description: A plugin may serve the page of its canvas itself. Servo passes it on from an address of its own, which gives it a policy and answers nobody else.
tags: [spec, adr, plugin, desktop, web, security]
status: stable
generated: { by: "claude-code/1.0", at: "2027-01-01T00:00:00Z" }
---

# ADR-0184: The page of a plugin's server comes through a gate

**Status**: Accepted
**Date**: 2027-01-01
**Deciders**: @brandonburrus
**Amends**: [ADR-0182](0182-a-plugin-s-canvas-is-a-page-with-actions.md)

## Context

[ADR-0182](0182-a-plugin-s-canvas-is-a-page-with-actions.md) has a canvas be a page from the plugin's folder that gets data from `open` and
`canvas.update`, and left a page from the plugin's own server for later. The owner expects most canvases to be powered by data, and wants
existing ones for Copilot, which all start a server, to run with few changes. A frame that goes to such a server directly could load
from and send to any site, tells the app nothing of itself, and breaks each time that the server is started again on another port.

## Decision

1. **A canvas has a page or a server.** Without `page`, `open` answers with an address on this computer.
2. **The app shows it from a gate**: an address on loopback that Servo listens on, one for each such canvas, which passes requests on to that
   server and to no other. The gate adds a policy that allows only its own address, and a small script that tells the app of errors,
   text, and links.
3. **The gate answers only its own page**, by `Host`, `Origin`, and `Sec-Fetch-Site`. It holds no secret, because the server behind it is open
   to every program of this computer as well.
4. **The frame has its own origin there**, unlike that of other pages, so that `fetch`, event streams, and storage work as in a browser. It is
   inside of a frame of Servo's whose policy names the port of the gate. The app's own policy cannot, because it is there before any
   port is known, and allowing all of this computer would let every other page leave for it.
5. **An extension for Copilot is a plugin** when its folder is given to Servo. The SDK has what it imports, and says what it lacks.

## Alternatives Considered

- **The frame goes to the plugin's server itself.** No code. Nothing would hold the page to that server, as only the server could send the
  policy, and the model could not read the page or hear of its errors.
- **Passing requests through the app's connection**, with `fetch` replaced in a locked page. It would work on another computer too. Event streams, web sockets,
  modules, and relative addresses would each need to be built again, and pages that exist would not run as they are.
- **No way to other sites is closed**, as the plugin itself reaches all of them. The page shows text from anywhere, and a script in such a text would
  then have a way out.

## Consequences

- A page that loads a library from a CDN has to get it from its own server instead. Allowing single sites (`S741`) can lift that later.
- Each request makes two connections on loopback, which takes well under a millisecond.
- In the web interface a canvas like this is there only on the computer where Servo runs.

## Related

[Canvases](../tech/canvases.md#a-page-from-the-plugins-own-server) · `F165` · `S1143` · `S1145`
