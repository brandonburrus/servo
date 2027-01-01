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
GitHub Pages at `getservo.dev`. It serves the current release at `/docs/` and
`/reference/`, release notes at `/changelog/`, and every older release as an
immutable archive that mirrors those paths under `/v/<version>/...`, with one
Pagefind search index covering both. Section roots (`/docs/`, `/reference/`, and
archived `/v/<version>/<section>/`) redirect to the first page in navigation
order rather than rendering an index.

## Content model

Content is Markdown/MDX in three collections, defined in `docs/src/content.config.ts`:

| Collection | Source | Routes |
|---|---|---|
| `latest` | `docs/content/latest/` | `/docs/<slug>/` for `start/`, `/docs/<group>/<slug>/` for `use/`, `customize/`, `understand/`, and archived `concepts/` and `architecture/`, and `/reference/<slug>/`; `/docs/` and `/reference/` redirect to the first page |
| `versioned` | `docs/content/versions/<version>/` | `/v/<version>/<section>/...` mirroring the current routes, with section roots redirecting to the first archived page and the edition overview at `/v/<version>/` |
| `changelog` | `docs/content/changelog/` | `/changelog/`, `/changelog/#<anchor>`, and `/changelog/<version>/` |

The topbar has five tabs: Get Started, Guides, Customize, Reference, and Changelog. The
first three split the documentation pages, and each shows only its own sidebar:

- **Documentation** (`start/`, `use/`, `customize/`, `understand/`): gradual
  guides served at `/docs/<slug>/` for `start/` and `/docs/<folder>/<slug>/`
  for the other folders. `DOC_TABS` in `docs/src/lib/versioning.ts` assigns each
  page to a tab and a sidebar group, and sets their order. A page that it does
  not list fails the build. An address follows the folder, never the tab.
  - **Get Started** has the `start/` pages, starting with `start/what-is-servo`,
    then prompting, steering, models, and the two session pages from `use/`. Its
    sidebar ends with links to the first pages of Guides and Customize.
  - **Guides** has the other `use/` pages, starting with
    `use/context-management`, then `understand/` as How Servo Works.
  - **Customize** has the `customize/` pages.

  The links to the previous and next page run through all three tabs. Archived
  editions keep one sidebar, grouped by folder and ordered by frontmatter, with
  the older `concepts/` and `architecture/` labels where they have them.
- **Reference** (`reference/`): manual pages served at
  `/reference/<slug>/`, with nested pages under `reference/architecture/` and
  `reference/configuration/`. The first page in order is
  `reference/architecture`. `REFERENCE_GROUPS` gives pages a heading of their own
  below the others in the current edition: Programmatic Use has
  `reference/programmatic-agents` and `reference/plugin-sdk`.
- **Changelog** (`/changelog/`): release notes. The landing page has cards for
  Guides, Reference, and Changelog, and its button opens Get Started.

Every entry carries `title` and `description` frontmatter and may set `order`
(default `100`) and `hidden` (default `false`). In `latest`, `order` sets the
order of Reference and, once an edition is archived, of its guides. `DOC_TABS` decides
for the current guides: Get Started moves from what Servo is through
installation, provider setup, and a first session, then prompting,
steering, and models; Guides covers sessions, worktrees, checkpoints, context management,
background jobs, budgets, and the sandbox, then turns, session memory, sandboxing and trust, and plugins; Customize covers choosing an
approach, skills, custom agents, MCP servers, instructions, hooks, secrets,
themes, keybinds, the TUI, Harness Built-ins, and configuration and trust. Reference orders Architecture, Configuration,
Harness Built-ins, CLI Commands, Slash Commands, Help, Session
Files, Servo Protocol, and Servo Events, then Programmatic Agents and Servo SDK. Frozen editions under
`docs/content/versions/` are never edited after archiving. Changelog entries carry the release
version and date. The inventory is whatever `docs/content/` holds, and the
changelog has one entry per release. The repository root
`CHANGELOG.md` mirrors release notes in
[Keep a Changelog](https://keepachangelog.com/en/1.0.0/) form for GitHub and
crates.io readers; each changelog entry here uses the same categories behind
its frontmatter. An entry begins with a short headline in bold, which
[`/changelog`](surfaces.md) lists it by; entries before headlines have none.

`/changelog/` shows the five latest stable releases in full and lists the older ones
with their date and description. Every release has a page of its own, and
`#v0-9-0` still leads to the release on `/changelog/`. The build lists the
entries of a release whose headline begins with `Breaking:` above its first
category, under "Before you upgrade", each linked to its entry.

The reference pages (`architecture`, `configuration`, `built-in-plugins`,
`commands`, `slash-commands`, `plugin-sdk`, `help`, `session-files`,
`servo-protocol`, `servo-events`, and the nested command, configuration, and
slash-command pages) are manual truth and must move in the same change as the
code they describe, the same rule the spec bundle follows. Documentation pages
teach behavior without internals, while Reference pages keep exact commands,
defaults, limits, and fields.

`docs/PROSE.md` records the prose profile for both registers, and
`.claude/skills/docs-prose/` packages it as a skill with a copy of the
`humanize` reference. Moving a page keeps old routes working through the
redirects in `docs/astro.config.mjs`. The site has no backend: search, the
footer version menu, and the theme toggle are static client scripts.

Internal links are root-relative and point at `/docs/...` or `/reference/...`. A remark plugin in `docs/src/lib/markdown.ts` rewrites those
prefixes to `/v/<version>/...` inside a frozen archive, so an archived page
never cross-links into a newer release. Authoring an archived page still writes
the current root-relative path.

## Markdown pages

Each current page is also published as Markdown beside its address
(`/docs/use/sessions.md`, `/reference/commands/run.md`). `/llms.txt`, following
<https://llmstxt.org>, does not list them all, because a model that fetches it
would spend its context on pages it does not need. It lists the parts of the
manual, and each part has an index at `/llms/<part>.txt` with the title, address,
and description of its pages: one for each guide tab, and one for each reference
page that has pages below it (`docs/src/lib/llms.ts`). The few other reference
pages are in `/llms.txt` itself. Archived editions have none of this. The site is static, so there is no content negotiation.

MDX components are written as what they show by
`docs/src/lib/plain-markdown.ts`. The CLI embeds the same pages for `servo docs`
and converts them with `cli/src/docs/markdown.rs`
([ADR-0075](../adr/0075-the-manual-is-built-in.md)). The case in
`testing/docs-markdown/` holds the two to one output, and both test suites fail
when a current page keeps a component tag, so a new component needs both.

## Videos

A page can show a short video with `<Video>`. The site serves the files itself, so a page
loads nothing from another host, and a video loads only when a visitor presses play. A
skeleton holds its place while the poster or the video loads. The
Markdown of a page links to it. The posters and captions are in `docs/public/videos/`.
Both have a folder for each docs section, and a video has its page's path, such as
`start/install`.

The captions join a video only once its metadata is there, and leave it before the theme
changes its file. Browsers on iPhones with iOS 27 fail with `MEDIA_ERR_SRC_NOT_SUPPORTED`
when a video that starts to load has an English `<track>`.

The videos are on the `doc-videos` branch, which shares no history with `main`, so that a
checkout does not hold them. `docs/videos.json` names one commit of that branch and the
SHA-256 of each file. `docs/scripts/videos.mjs` downloads what is missing from that commit
before `npm run dev` and before each build, so a deployment of an older release gets the
videos that release was made with. An archived page in a newer build shows the current
file of the same name. `npm run videos:pin` moves the pin to the newest commit and refuses
a file over 2 MB.

| Situation | What happens |
|---|---|
| A download has another checksum, or the commit lacks the file | Every build fails |
| GitHub cannot be reached | `npm run dev` and pull request checks go on without the video, and the page says that it did not load |
| The same in the `Deploy docs` workflow (`SERVO_DOCS_VIDEOS=required`) | The build fails, so nothing is deployed |

Each video has a note in `docs/videos/` that says what it shows and lists its scenes,
so that a change can be checked against the videos without playing them.
The owner reviews every video before it goes on a page, and a new edition of one too.

`doc-videos` is never rewritten or deleted, because releases name its commits. GitHub
Release assets were the alternative: publishing a release starts a docs deployment.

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

- `current` is the version served at `/docs/` and `/reference/`.
  `archived: true` records that a frozen snapshot exists under
  `docs/content/versions/<version>/`; the current release may carry it while its
  successor is being prepared without leaving `/docs/`. Every archived release
  older than `current` is served under `/v/<version>/` with the same section and
  group layout as the current release.
- Versions are semver; release order is newest first and prereleases sort below
  their matching release (`compareVersions`).
- `current` must appear in `releases`, versions must be unique, and `current` is
  never a release candidate.
- A release candidate is upcoming until its release is out: `/changelog/` shows it
  as a chip above the releases. After that the chip sits on the release it led to.
  Its notes are `noindex`, and version menus and the search filter leave it out.
- The root for a version is `/docs/` when it is current (a redirect to the first
  documentation page), or `/v/<version>/` for an archived older release (the
  edition overview); an unknown or unarchived non-current version is a build
  error.
- The footer version menu maps the current page's doc key into the target
  edition when that page exists there and otherwise lands on the target's home.
  Archived pages whose target is current point at the current section path.
- Section roots are static redirect pages, so `/docs/`, `/reference/`, and
  archived `/v/<version>/<section>/` all resolve to real HTML files in `dist/`.
- Search engines index the current edition only. Every archived page is `noindex`
  and absent from the sitemap, because near-copies would compete with the current
  page. Site search still covers the archives.
- A sitemap entry's `lastmod` is the date of the last commit that changed the
  page's source. The build reads it from git, so the deploy workflow checks out
  full history; a shallow clone leaves the dates out.
- Every current page the navigation lists, and the changelog, carries
  `BreadcrumbList` structured data.
- Each release records whether its Rust crates are published; only a release
  with `cratesPublished: true` links to the version-pinned docs.rs API docs.

The archive is immutable once written. The `release` skill at
`.claude/skills/release/SKILL.md` runs this flow as part of its release PR, then
publishes the crates and creates the GitHub Release after the PR merges. New
releases follow the two-step flow documented in `docs/README.md`:
`task docs:archive -- <outgoing>` writes
`content/latest/` as it was at the `v<outgoing>` tag, not the working tree, into
`content/versions/<outgoing>/` and marks the release archived; `task docs:release -- <new> [--date ...] [--crates-published]`
advances `current` after verifying the previous release is archived and a
changelog entry exists. After `docs:archive`, the manifest remains valid and the
current docs stay in place; the snapshot starts routing under `/v/<outgoing>/`
only once `docs:release` names the successor. `task docs:archive` refuses to
overwrite an existing archive, to archive a version other than `current`, or to
archive without that tag's docs, and
`task docs:release` refuses to reuse a version or to advance while the previous
release lacks archived pages. For a release candidate `docs:release` only adds the
entry: it needs no archive and leaves `current` alone.

`docs/scripts/verify-site.mjs` runs after the build and fails on:

- root-relative links or asset paths that do not resolve in `dist/`, and any
  relative link;
- a missing `/docs/index.html` (the section redirect) for the current release or
  `/v/<version>/index.html` for an archived older release;
- `dist/CNAME` not equal to `getservo.dev`, or a missing sitemap or Pagefind
  index;
- a missing `llms.txt`, a link in it or in the index of a part to a page that was
  not built, a current page that no index lists, or an index over 10 KiB;
- an archived page that is not `noindex`, or one listed in the sitemap;
- two indexable pages with the same `<title>`. A nested page's `<title>` carries
  its parent's title, which tells the Hooks plugin page from the SDK's, and a
  top-level reference page's carries `Reference`, which tells it from a guide of
  the same name.

`docs/scripts/*.test.mjs` cover the pure versioning rules and the archive,
release, and verification tools under Node's test runner.

## Search and visual system

Pagefind indexes the built HTML after `astro build` and emits `dist/pagefind/`.
Templates mark the main content with `data-pagefind-body` and tag each page with
its version as a filter and meta value, so results stay within the site and
show which release a hit belongs to.

The visual direction is recorded in `.impeccable/surfaces/docs.md` and
`docs/DESIGN.md`: minimal elegant glassmorphism with Geist for headings, body,
and controls and Geist Mono for code and metadata, and glass strengths for
chrome, reading, and floating layers. Glass covers the header, sidebar rail,
footer, reading pane, and floating panels. Lucide outline icons are used
throughout, with icon tiles using the cyan accent on an accent-soft wash. Area
cards take a fixed cyan accent outline and a cyan title on hover.
The site icon and favicon are the Servo mark, a cog with three spokes and nine
teeth whose master SVGs are in `docs/brand/`. The dark accent is `#31b6a7` so it
reads deeper on dark glass. The header nav is flat across Get Started,
Guides, Customize, Reference, and Changelog, each with its icon. Compact viewports hide the
sidebar and the header row, leaving one hamburger menu in the navbar that
contains the area links and the current section's page index. Secrets pages use
the Lucide `key-round` icon. The landing page is a clean
full-height cover without a header or footer, with a quiet flat `--dim`
topographic contour backdrop drawn from a fresh random height map on each page
load, three area cards with cyan accent icon tiles, and a quiet `v<version>`
label under the cards. The footer carries a `Servo` wordmark with a credit line below it and, on the
right, a theme toggle and a bottom-anchored version menu with an in-menu search
field, defaulting to the latest release. Hover changes alter fill, border, and
wash only; nothing shifts, glows, or gains an inset edge.
Light and dark themes follow system preference with a persistent override. The
site is plain static HTML, CSS, and small scripts; there is no client framework.

## Delivery

`task docs:dev`, `task docs:build`, and `task docs:check` wrap the npm scripts.
`task docs:check` is the local gate: `astro check`, the Node tooling tests, a
production build with Pagefind, and `verify-site.mjs`.

CI runs the current edition's checks (`npm run check:current`, the same steps
without the archived editions) in a `Docs` job on every pull request and push to
`main`. The ruleset on `main` requires it, so a failure blocks a merge. The full
check, archives included, runs weekly and before a deployment. The separate
`Deploy docs` workflow checks and deploys the site when a GitHub release is
published, checking out the release tag, or on manual dispatch with a chosen
ref. For a release candidate it checks out the tag of the current stable release
instead and takes only `docs/versions.json` and `docs/content/changelog/` from the
candidate, so the pages keep describing what `cargo install` and the install script give. It builds `docs/dist` and publishes it with GitHub Pages actions to the
`github-pages` environment. The custom domain comes from `docs/public/CNAME`;
repository Pages settings must keep `getservo.dev` as the custom domain.

The site also serves `install.sh` from `docs/public/` (`F75`, [distribution and updates](distribution.md#the-install-script)).

## Out of scope

- Auto-generated Rust API docs in the site; the SDK reference is hand-curated
  and links to version-pinned docs.rs pages when published.
- Versioned archives of the internal spec bundle; the site publishes the public
  product docs only.
- A CMS, comments, analytics, or server-side rendering.
