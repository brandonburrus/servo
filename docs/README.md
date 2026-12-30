# Servo documentation site

The public documentation at [getservo.dev](https://getservo.dev), built with
Astro and Pagefind and deployed to GitHub Pages.

## Commands

Run from `docs/` (or use the matching `task docs:*` task from the repository root):

```sh
npm install
npm run dev        # local dev server
npm run check      # astro check, script tests, full build, link verification
npm run check:current # the same checks with only the current docs edition
npm run build      # astro build + Pagefind index for every edition
npm run build:current # build only content/latest under /docs/ and /reference/
npm run preview    # serve dist/
npm run videos:pin # take the newest videos from the doc-videos branch
npm run archive    # node scripts/archive.mjs (see Versioning)
npm run release    # node scripts/release.mjs (see Versioning)
```

`task docs:check` runs the full check; `task docs:check-current` runs the current-only check CI runs on pull requests.

## Structure

| Path | Role |
|---|---|
| `content/latest/` | Current docs rendered under `/docs/` and `/reference/` |
| `content/versions/<version>/` | Frozen archives rendered under `/v/<version>/...` |
| `content/changelog/` | Release notes rendered at `/changelog/`, mirroring the repository root `CHANGELOG.md` |
| `videos.json` | The commit of the `doc-videos` branch to take the videos from, and their checksums |
| `versions.json` | Single release manifest: current version, archived releases, crate publication state |
| `src/lib/versioning.ts` | Pure version-routing, manifest validation, and version-switcher helpers |
| `DESIGN.md` | Docs design system: palette, glass material, type, motion, components |
| `PROSE.md` | Docs prose profile: guide and reference registers, readability rules, checklists |
| `src/pages/` | `/`, `/docs/`, `/reference/`, `/v/[version]/...`, `/changelog/`, 404 |
| `scripts/` | Archive/release tooling, site verification, and Node tests |
| `brand/` | Master SVGs of the Servo mark and icon, a filled PNG, and the Mac app's `servo.icon`; `DESIGN.md` says which one to use where |
| `public/` | `CNAME`, favicons, OG image, robots, small static scripts |

Content lives in two sections under `content/latest/`, with release notes kept
separately:

- `start/`, `use/`, `customize/`, and `understand/` serve Documentation at
  `/docs/<slug>/` for Getting Started and `/docs/<group>/<slug>/` for the other
  groups. `DOC_TABS` in `src/lib/versioning.ts` puts each page in a topbar tab and
  a sidebar group, so add a new page there. Older editions keep their archived `concepts/` and `architecture/`
  groups in place.
- `reference/` serves Reference at `/reference/<slug>/`.
- `content/changelog/` serves release notes at `/changelog/`.

Every entry needs `title` and `description` frontmatter and may set `order`
(default `100`), which orders Reference and archived editions.

## Authoring

- Follow `PROSE.md` (the `docs-prose` skill in `.claude/skills/docs-prose/`).
  Pages under `start/`, `use/`, `customize/`, and `understand/` are gradual
  guides that stay out of internals; `reference/` pages are manual-like and
  keep exact commands, defaults, limits, and fields.
- Show an example the reader types into Servo with `<Prompt>` instead of a
  fenced `text` block. Use fenced `text` blocks for output and command results.
- Inline code and `<Prompt>` text color slash commands, file mentions, `!`
  shell prefixes, and `[Pasted N lines]` placeholders automatically. A bare path
  colors blue only when the whole code span is that path; paths inside output
  examples, error strings, and JSON stay plain. Explicit `@` mentions color
  anywhere. Exact shortcuts such as `` `Ctrl+C` `` and `` `Esc` `` render as
  keycaps automatically. Use `<Kbd>↑</Kbd>` (or `<Kbd>Ctrl+C</Kbd>`) when a
  shortcut or key symbol is not written as exact plain inline code. A `<Prompt>`
  that starts with `!` also renders its field outline and send arrow in shell
  mode colors. Write tokens as plain inline code or prompt text rather than
  hand-written token spans.
- Show a video with `<Video name="start/install" title="Installing Servo" length="0:38" />`.
  The name is the folder and name of its page in `content/latest/`. Its posters and
  captions are in `public/videos/`, in the same folder. The videos are on the
  [`doc-videos`](https://github.com/brandonburrus/servo/tree/doc-videos) branch, whose
  README says how to add one. `videos.json` names the commit and a checksum for each
  file, and `npm run dev` and every build download the ones that are missing. Without a
  network they go on without the videos. A deployment stops instead.
- Each video has a note in [`videos/`](videos/README.md) that says what it shows. When a
  change makes a video wrong, tell the owner, and ask before you replace or remake it:
  they review every video before it goes on a page.
- Internal links are root-relative and point at `/docs/...` or
  `/reference/...`. The build rewrites those prefixes to `/v/<version>/...`
  inside archived editions so a frozen page stays within its own version tree.
- Reference docs must match the code. Update the corresponding page in the same
  change that moves a command, config key, event field, or SDK signature.
- Current docs (`content/latest/`) describe only what ships. Never document
  planned, future, or unimplemented features; cover only behavior implemented in
  the current build.
- `npm run check` fails on broken local links, missing deployment artifacts
  (`CNAME`, sitemap, Pagefind index), or missing archive entry pages.

## Versioning and releases

`versions.json` is the only manifest. `current` is the version served at
`/docs/`, and `archived: true` means its frozen snapshot exists under
`content/versions/<version>/`. Every archived release older than `current` is
served at `/v/<version>/`. Archived directories are immutable.

A release candidate is listed in `releases` and never becomes `current`.
`task docs:release -- <version>-rc.<n>` adds it without an archive. The changelog
shows it as upcoming until its release is out, and then as a chip on that release.

Releases run through the repository `release` skill at
`.claude/skills/release/SKILL.md`: its release PR performs the archive,
changelog, metadata, and manifest steps below. After that PR merges, workflows tag the
release commit, build the binaries into a draft GitHub Release, publish the crates
once the owner approves, publish the release, and deploy the docs. The manual
commands below remain valid for recovery.

When starting the next release cycle:

1. Freeze the outgoing docs into `content/versions/<outgoing>/` and mark that
   release archived. The pages come from `content/latest/` as it was at the
   `v<outgoing>` tag, not from the working tree, which by now documents the next
   release:

   ```sh
   task docs:archive -- <outgoing-version>
   ```

   The command needs the `v<outgoing>` tag in the local clone and refuses to
   overwrite an existing archive. Archiving the current
   release is a valid, shippable state: until the next step names its successor,
   the current docs stay at `/docs/` and the snapshot is not yet routed.

2. Author `content/changelog/<version-with-dashes>.md` for the new release and add the matching section to the repository root `CHANGELOG.md`, following [Keep a Changelog](https://keepachangelog.com/en/1.0.0/). Write strictly user-facing notes: capabilities, configuration, commands, behavior changes, and observable fixes, omitting internal refactors, implementation details, and developer API or SDK symbol inventories.
3. Declare the new current version and its release metadata:

   ```sh
   task docs:release -- <new-version> --date YYYY-MM-DD
   ```

   This verifies the previous release is archived, checks the changelog file
   exists, and makes `<new-version>` current. The first release after 0.1.0 is
   prompted to archive `0.1.0`; at launch there is no earlier edition to
   archive.

4. Update `content/latest/` for the new release. Links from archived pages stay
   fixed; the version menu maps the current path to the same path in the
   target edition and falls back to that edition's home when the page is
   missing.

`scripts/prepare-release.py` passes `--crates-published` in the release PR because the
GitHub Release that deploys the docs is created only after the crates are
published. To expose the pinned docs.rs link after a recovery publish, run:

```sh
task docs:release -- <version> --crates-published
```

## Deployment

`.github/workflows/ci.yml` builds and verifies the current edition in the `Docs`
job on every PR and push. `.github/workflows/docs-pages.yml` runs the full check
and publishes `docs/dist` to GitHub Pages on the custom domain `getservo.dev`
(configured by `public/CNAME`) when the release workflow starts it for a new tag, or
when someone starts it with a chosen ref. A weekly scheduled run verifies
every frozen archive without deploying.
