---
type: Architecture Decision Record
title: "ADR-0095: A link in an endpoint's error keeps only its site"
description: What a model endpoint sends back in an error shows each link's scheme, host, and port, where it used to hide the whole link, and logs and traces still hide links whole.
tags: [spec, adr, providers, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-24T00:00:00Z" }
---

# ADR-0095: A link in an endpoint's error keeps only its site

**Status**: Accepted
**Date**: 2026-12-24
**Deciders**: @brandonburrus

## Context

The provider cleaned an endpoint's error text with the redactor made for diagnostic logs and traces, which hides every
link. A refusal that said where to raise a limit read `turn on Use balance at [redacted]`, and the person could not tell
where to go. The link in that case names their workspace in its path. A connection failure lost its own URL the same way,
against [Providers](../tech/providers.md).

## Decision

- In what an endpoint sent back (the message, and the error's `type`, `code`, and `param`), remove configured secrets and
  credential patterns, then cut each `http` or `https` link to its scheme, host, and port.
- A request that gets no answer names the URL Servo sent it to, path included, as a status failure does, without its
  userinfo, query, or fragment. A reply that fails part way through shows that URL's site at most.
- Diagnostic logs and traces still hide links whole, the same text included.

## Alternatives Considered

- **Keep the host and path.** The link would open the right page. A path can name an account or carry a signed token, and
  the message is shown, saved in the session log, and printed by `--json`.
- **Keep the whole link, less its secrets.** A token in a query that matches no known secret would be saved.
- **Keep hiding the whole link.** Nothing can leak, and the person cannot tell which site to visit.

## Consequences

- A person learns the site and finds the page there.
- A host that is itself private, such as an upstream a gateway names, is now shown and saved.
- A link written with escaped slashes, possible only in a body that is not the usual error envelope, is not recognized and
  stays whole, as before.

## Revisit When

- Endpoints send help pages that cannot be found from the site alone.

## Related

[Providers](../tech/providers.md) · [Quality](../tech/quality.md)
