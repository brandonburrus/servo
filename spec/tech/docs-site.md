---
type: Technical Spec
title: Documentation site
description: "The public documentation site at getservo.dev: content model, versioned archives, search, validation, and GitHub Pages deployment."
tags: [spec, tech, docs, release]
status: draft
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-15T19:28:54Z" }
---

# Documentation site

**Status**: Draft for review · **Owner**: @brandonburrus
**Part of**: [Architecture](../ARCHITECTURE.md) · **Delivery**: [Roadmap](../ROADMAP.md)

The public documentation for Servo lives in `docs/` as an Astro site deployed to
GitHub Pages at `getservo.dev`. It serves the current release at `/docs/...` and
every older release as an immutable archive at `/v/<version>/...`, with one
Pagefind search index covering both.

## Content model

Content is Markdown/MDX in three collections, defined in `docs/src/content.config.ts`:

| Collection | Source | Routes |
|---|---|---|
| `latest` | `docs/content/latest/` | `/docs/<slug>/`, with `home.mdx` at `/docs/` |
| `versioned` | `docs/content/versions/<version>/` | `/v/<version>/<slug>/`, with `home.mdx` at `/v/<version>/` |
| `changelog` | `docs/content/changelog/` | `/changelog/` and `/changelog/#<anchor>` |

Latest entries are organized into areas — `start`, `concepts`, `builders`,
`guides`, `recipes`, and `reference` — which drive sidebar grouping, landing
cards, and previous/next ordering. Every entry carries `title`,
`description`, `area`, and `order` frontmatter; changelog entries carry the
release version and date.

The four reference pages (`cli`, `config`, `session-protocol`, `sdk`) are manual
truth and must move in the same change as the code they describe, the same rule
the spec bundle follows. The site has no backend: search, the version switcher,
and the theme toggle are static client scripts.

Internal links are root-relative and point at `/docs/...`. A remark plugin in
`docs/src/lib/markdown.ts` rewrites `/docs/...` links to `/v/<version>/...`
inside a frozen archive, so an archived page never cross-links into a newer
release. Authoring an archived page still writes `/docs/...`.

## Versioning contract

`docs/versions.json` is the single manifest:

```json
{
  "current": "0.1.0",
  "releases": [
    { "version": "0.1.0", "released": "2026-12-15", "archived": false, "cratesPublished": false }
  ]
}
```

`docs/src/lib/versioning.ts` owns every rule over that manifest:

- `current` is the version served at `/docs/`. `archived: true` records that a
  frozen snapshot exists under `docs/content/versions/<version>/`; the current
  release may carry it while its successor is being prepared without leaving
  `/docs/`. Every archived release older than `current` is served at
  `/v/<version>/`.
- Versions are semver; release order is newest first and prereleases sort below
  their matching release (`compareVersions`).
- `current` must appear in `releases`, and versions must be unique.
- Route base for a version is `/docs/` when it is current, or `/v/<version>/`
  for an archived older release; an unknown or unarchived non-current version is
  a build error.
- The version switcher maps the current page's slug into the target edition when
  that page exists there and otherwise lands on the target's home. Archived
  pages whose target is current point at `/docs/`.
- Each release records whether its Rust crates are published; only a release
  with `cratesPublished: true` links to the version-pinned docs.rs API docs.

The archive is immutable once written. New releases follow the two-step flow
documented in `docs/README.md`: `task docs:archive -- <outgoing>` copies the
current `content/latest/` tree into `content/versions/<outgoing>/` and marks the
release archived; `task docs:release -- <new> [--date ...] [--crates-published]`
advances `current` after verifying the previous release is archived and a
changelog entry exists. After `docs:archive`, the manifest remains valid and the
current docs stay at `/docs/`; the snapshot starts routing at `/v/<outgoing>/`
only once `docs:release` names the successor. `task docs:archive` refuses to
overwrite an existing archive or to archive a version other than `current`, and
`task docs:release` refuses to reuse a version or to advance while the previous
release lacks archived pages.

`docs/scripts/verify-site.mjs` runs after the build and fails on:

- root-relative links or asset paths that do not resolve in `dist/`, and any
  relative link;
- a missing `/docs/index.html` for the current release or
  `/v/<version>/index.html` for an archived older release;
- `dist/CNAME` not equal to `getservo.dev`, or a missing sitemap or Pagefind
  index.

`docs/scripts/*.test.mjs` cover the pure versioning rules and the archive,
release, and verification tools under Node's test runner.

## Search and visual system

Pagefind indexes the built HTML after `astro build` and emits `dist/pagefind/`.
Templates mark the article body with `data-pagefind-body` and tag each page with
its version as a filter and meta value, so results stay within the site and
show which release a hit belongs to.

The visual direction is recorded in `.impeccable/surfaces/docs.md` and
`docs/DESIGN.md`: a minimal glass system with Instrument Sans for reading and
IBM Plex Mono for code and metadata as the current default, a live font-pair
review in `/design-preview/`, and glass strengths for chrome, reading, and
floating layers. Lucide outline icons are used throughout, and the Lucide `cog`
mark is the site icon and favicon. The dark accent is `#31b6a7` so it reads
deeper on dark glass. The header nav is docs-first, the landing page is a clean
intro with a rendered transcript, and the version switcher sits in the footer,
defaulting to the latest release. Light and dark themes follow system preference
with a persistent override. The site is plain static HTML, CSS, and small
scripts; there is no client framework.

## Delivery

`task docs:dev`, `task docs:build`, and `task docs:check` wrap the npm scripts.
`task docs:check` is the local gate: `astro check`, the Node tooling tests, a
production build with Pagefind, and `verify-site.mjs`.

CI runs the same checks in a `Docs` job on every pull request and push, and the
`Verification gate` requires it beside the Rust jobs. On pushes to `main`, the
`Deploy docs` job builds `docs/dist` and publishes it with GitHub Pages actions
to the `github-pages` environment. The custom domain comes from
`docs/public/CNAME`; repository Pages settings must keep `getservo.dev` as the
custom domain.

## Out of scope

- Auto-generated Rust API docs in the site; the SDK reference is hand-curated
  and links to version-pinned docs.rs pages when published.
- Versioned archives of the internal spec bundle; the site publishes the public
  product docs only.
- A CMS, comments, analytics, or server-side rendering.
