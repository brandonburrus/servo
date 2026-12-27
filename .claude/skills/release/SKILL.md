---
name: release
description: Cuts a Servo release from the changes since the previous version tag. It writes the changelog, archives docs, bumps the workspace version, and opens one release PR; after that PR merges it publishes the crates locally, tags the release commit, and creates the GitHub Release that deploys the docs. Use when asked to release, cut a release, publish crates, or ship the next version.
---

# Release

Cut a Servo release in two phases. Phase 1 prepares one release commit and opens a PR. Phase 2 runs only after that PR is merged into `main`: it publishes the crates locally, pushes the release tag, and creates the GitHub Release that deploys the docs.

Both phases run from any clean checkout whose `HEAD` equals `origin/main`: the main checkout or a linked worktree.

## Rules

- **Clean and synced:** start only when `git status --porcelain` is empty and, after `git fetch origin`, `HEAD` equals `origin/main`. The branch name does not matter, because the commit decides what is released and Git lets only one checkout hold `main`. In a clean linked worktree that is on another commit, run `git switch --detach origin/main` first. In the main checkout, stop and report instead. Never stash, reset, or work around a dirty tree.
- **One release commit:** put the changelog, archived docs, `docs/versions.json`, workspace version bump, and `Cargo.lock` in one `chore: release v<version>` commit on a `release/v<version>` branch, opened as a pull request to `main`.
- **Strictly user-facing changelog:** write `CHANGELOG.md` and `docs/content/changelog/$SLUG.md` for end users: new capabilities, configuration, commands, behavior changes, and observable fixes. Omit internal refactors, implementation details, test/build/CI/dependency churn, and developer API or SDK symbol inventories. Describe what a user can do or observe, not the APIs or internals added to implement it.
- **Choose the version from the changes:** inspect commits since the previous final `v<major>.<minor>.<patch>` tag, review what changed, and choose between a minor and a patch bump. Use a minor bump for new features or capabilities and a patch bump for fixes, docs, tests, refactors, build, CI, or chores. A breaking change (`!` or `BREAKING CHANGE:`) does not require a major bump before 1.0: classify it by what changed, like any other commit. Before 1.0, use a major bump only when the owner explicitly asks for major; never prompt for one on your own. From 1.0, a breaking change needs a major bump: name the change and wait for the owner to confirm it.
- **Explicit input overrides:** an explicit version or tag from the owner wins. Never take a major bump without the owner's word, and never choose a version that is already tagged or published.
- **Prereleases:** support `v<version>-rc.<n>` only when the owner explicitly asks for a prerelease. Pass `true` as the second argument to `set-release-version.py`, create the GitHub Release with `--prerelease`, and never reuse a published version. If an rc tag already exists for the computed base version and the owner did not specify final or another rc, stop and ask.
- **Never publish from the release branch.** Do not publish crates, push a tag, or create a GitHub Release until the release PR is merged into `main`.
- **Never reuse a version.** crates.io versions are immutable. Check tags and the crates.io sparse index before writing anything; stop if the computed version already exists.
- **Never run a release as a test.** Do not execute this workflow while changing the skill or release tooling.
- **Local credentials only:** publishing uses the owner's local cargo credentials (cargo credential store or `CARGO_REGISTRY_TOKEN`) and `gh auth` for the PR and GitHub Release. Do not print, request, or store tokens. If authentication fails, stop and tell the owner to authenticate with `cargo login` or `gh auth login`.

## Phase 1: prepare the release PR

1. **Preflight.** Run from the repository root and stop unless every check passes:
   - `git status --porcelain` is empty.
   - `git fetch origin` succeeds and `git rev-parse HEAD` equals `git rev-parse origin/main`.
   - `gh auth status >/dev/null` succeeds.
   - Check whether a release commit has already merged for the workspace version (`[workspace.package] version` in `Cargo.toml`):

     ```sh
     WORKSPACE_VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
     RELEASE_COMMIT="$(git log --format='%H%x09%s' | awk -F '\t' -v prefix="chore: release v$WORKSPACE_VERSION" '$2 == prefix || (substr($2, 1, length(prefix)) == prefix && substr($2, length(prefix) + 1) ~ /^ \(#[0-9]+\)$/) { print $1; exit }')"
     ```

     The optional ` (#<PR>)` suffix covers squash merges. If `$RELEASE_COMMIT` is non-empty and `v$WORKSPACE_VERSION` is absent both locally and from `git ls-remote --tags origin "refs/tags/v$WORKSPACE_VERSION"`, Phase 1 is already complete: continue with Phase 2. If both the release commit and tag exist, the current release is already complete; stay in Phase 1 to prepare the next version.
   - Find the previous final tag:

     ```sh
     PREV_TAG="$(git tag --list 'v*' --sort=-v:refname | grep -Ev -- '-rc\.' | head -1)"
     ```

     Verify `$PREV_TAG` is an ancestor of `HEAD` with `git merge-base --is-ancestor "$PREV_TAG" HEAD`. If there is no final tag, stop and ask for the baseline version.
   - Read `docs/versions.json`. Its `current` version must match either `$PREV_TAG` without the leading `v` or the latest tag's version when an rc release is current; otherwise stop and report the drift.

2. **Choose the version.** Inspect the changes with `git log --no-merges --format='%h %s%n%b' "$PREV_TAG..HEAD"` and `git diff --stat "$PREV_TAG..HEAD"`. Review what changed and choose minor or patch per the rules above, and state the chosen version plus the commits that drove it. If there are no changes, stop.
   - Check local and remote tags: both `git tag --list "v$VERSION"` and `git ls-remote --tags origin "refs/tags/v$VERSION"` must be empty.
   - Check for an open release PR with `gh pr list --head "release/v$VERSION" --state open --json number,url`. If one exists, report it and stop instead of creating another.
   - Check the crates.io sparse index for every published crate derived from the manifests:

     ```sh
     scripts/publish-crates.sh --list | while IFS= read -r crate; do
       index_path="${crate:0:2}/${crate:2:2}/$crate"
       if curl -fsSL "https://index.crates.io/$index_path" | grep -Fq "\"vers\":\"$VERSION\""; then
         echo "published: $crate $VERSION"
       else
         echo "missing: $crate $VERSION"
       fi
     done
     ```

     The planner derives the published set and dependency order from each manifest (`publish` flags); never hardcode a crate list or count.

     Never name a shell variable `path`: zsh ties it to `PATH`, so the loop silently stops finding `curl` and every crate reads as `missing`. A 404 for a crate means it has never been published (expected for a crate's first release), not a fetch error.

     If any crate already has `$VERSION`, stop and tell the owner to choose an explicit new version. Never overwrite or reuse a published version.

3. **Write the changelog.** Read `CHANGELOG.md` and the previous entries in
   `docs/content/changelog/` for voice and structure. Both files carry the same
   release notes grouped under the [Keep a Changelog](https://keepachangelog.com/en/1.0.0/)
   categories (`Added`, `Changed`, `Deprecated`, `Removed`, `Fixed`, and
   `Security`), covering strictly user-facing changes: omit empty categories,
   internal refactors, implementation details, test/build/CI churn, and
   developer API or SDK symbol inventories. Do not invent changes.

   - Begin every entry, in both files, with a headline in bold: at most 50
     characters, ending in a period, that says what changed on its own. The full
     sentences follow it and do not repeat it. Begin the headline of a breaking
     change with `Breaking:`, inside the bold text. Leave entries of earlier
     releases as they are.

     ```markdown
     - **Sessions run on their own.** Closing the terminal or typing `/detach`
       leaves the turn, its agents, and its jobs running. Come back with `servo -r`.
     - **Breaking: a newer log format.** Older versions of Servo cannot open a
       session this one wrote.
     ```

   - Update the root `CHANGELOG.md`: add `## [<version>] - <YYYY-MM-DD>` directly
     below `## [Unreleased]`, then the category sections and bullets covering the
     actual changes since `$PREV_TAG`. The CLI embeds this file, and `/changelog`
     lists each entry by its headline. Update the link references at the bottom so
     `[Unreleased]` compares the new tag to `HEAD` and the new version compares
     the previous tag to the new tag
     (`https://github.com/brandonburrus/servo/compare/v<prev>...v<version>`).
   - Create `docs/content/changelog/$SLUG.md`, where `SLUG` is the version with
     every run of non-alphanumeric characters replaced by `-` and trailing `-`
     trimmed (`0.2.0` becomes `0-2-0`; `0.2.0-rc.1` becomes `0-2-0-rc-1`). Use
     this frontmatter:

     ```yaml
     ---
     title: Servo <version>
     description: <one-sentence summary of the release>
     version: <version>
     date: "<YYYY-MM-DD>"
     ---
     ```

     Follow it with a concise, user-facing intro and the same release notes under
     level-two category headings (`## Added`, `## Changed`, and so on).

4. **Advance the docs and manifests.**
   - Read the outgoing version from `docs/versions.json` (`current`). If that release is not archived, run `task docs:archive -- "$OUTGOING"`. It snapshots `docs/content/latest` from the `v$OUTGOING` tag, not the working tree, which already documents the new release; if the tag is missing locally, fetch it, and never copy the pages by hand. If the release is already archived, skip; never edit frozen archives.
   - Advance the manifest and mark crates published in the same release PR because the GitHub Release that deploys docs is created only after publishing:

     ```sh
     task docs:release -- "$VERSION" --date "$(date -u +%F)" --crates-published
     python3 scripts/set-release-version.py "v$VERSION" "$PRERELEASE"
     ```

     Set `PRERELEASE` to `true` only for an explicit rc release and `false` otherwise.
     The script fails if the `## [$VERSION]` section of `CHANGELOG.md` is missing
     or empty, so finish the root changelog first.
   - Confirm the workspace version is `$VERSION` and the lockfile is consistent:

     ```sh
     cargo metadata --locked --no-deps --format-version 1 >/dev/null
     ```

   - Add a golden log for `$VERSION`, so later builds keep reading what this
     release writes:

     ```sh
     cargo build -p servo-agent --locked
     python3 scripts/record-golden-log.py
     ```

     The script runs the bumped binary against a scripted local model and writes
     `core/tests/fixtures/logs/$VERSION.jsonl`. Add that file to `RECORDED_LOGS`
     in `core/src/store/tests.rs`, then run
     `cargo nextest run -p servo-agent-core --locked -E 'test(golden_log)'`.
     Never edit an earlier release's log.
   - Run `task docs:check`.

5. **Commit and open the PR.**
   - Create the branch with `git switch -c "release/v$VERSION"`.
   - Stage only the release files: `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock`, `docs/versions.json`, `docs/content/changelog/$SLUG.md`, the golden log and its test, and the archive directory when it exists:

     ```sh
     git add CHANGELOG.md Cargo.toml Cargo.lock \
       docs/versions.json "docs/content/changelog/$SLUG.md" \
       "core/tests/fixtures/logs/$VERSION.jsonl" core/src/store/tests.rs
     if [ -d "docs/content/versions/$OUTGOING" ]; then
       git add "docs/content/versions/$OUTGOING"
     fi
     ```

   - Review `git diff --cached --stat`; do not include unrelated files.
   - Commit with `git commit -m "chore: release v$VERSION" -m "Refs: ADR-0014"`.
   - Push the branch with `git push -u origin "release/v$VERSION"`.
   - Open a ready PR with `gh pr create --base main --head "release/v$VERSION" --title "chore: release v$VERSION" --body "<body>"`. The body must state the bump rationale, link `CHANGELOG.md` and `docs/content/changelog/$SLUG.md`, name the archived outgoing version, and note that publishing, tagging, and the GitHub Release happen after merge by rerunning `/release` from a clean checkout synced to `main`.
   - Stop and report the PR URL. Tell the owner to merge the PR and run `/release` again. Do not publish, tag, or create the GitHub Release in Phase 1.

## Phase 2: publish after the release PR merges

Run this only from a clean checkout synced to `main`, by the same rule as Phase 1. A worktree that prepared the PR is still on `release/v<version>`, so it needs `git switch --detach origin/main`.

1. **Confirm the merged release state.** Check that `git status --porcelain` is empty and `HEAD` equals `origin/main` after `git fetch origin`. Read the workspace version from `Cargo.toml` (`[workspace.package] version`) or `cargo metadata --locked --no-deps --format-version 1`. Set `VERSION` and `SLUG` for it, then verify:
   - `CHANGELOG.md` contains a `## [$VERSION]` section, and `docs/content/changelog/$SLUG.md` exists.
   - `docs/versions.json` names `$VERSION` as `current` with `cratesPublished: true`.
   - Resolve `RELEASE_COMMIT` with the same subject lookup as Phase 1, using `VERSION`. It must be non-empty and an ancestor of `HEAD` (`git merge-base --is-ancestor "$RELEASE_COMMIT" HEAD`). If `main` advanced past the release commit, tag `$RELEASE_COMMIT`, not `HEAD`.
   - Check local and remote tags. If the remote tag exists and the local tag does not, fetch it with `git fetch origin "refs/tags/v$VERSION:refs/tags/v$VERSION"`. If `v$VERSION` exists, verify `git rev-list -n 1 "v$VERSION"` equals `$RELEASE_COMMIT`; stop if not. If the tag and the GitHub Release both exist, report that the release is already complete and stop. If the tag exists but the GitHub Release does not, skip publishing and continue at step 3.

2. **Publish the manifest-defined crates locally.** From the clean tree run `scripts/publish-crates.sh` with no `--allow-dirty`. The script derives the ordered published set from the manifests, preflights with `cargo package --workspace --locked` (excluding unpublished crates), skips versions already in the sparse index, and waits for each new version before publishing its dependents. If it fails partway, fix the cause, return to a clean checkout synced to `main`, and rerun the same command; published versions are skipped. Never delete or move a tag to recover.

3. **Tag and create the GitHub Release.**
   - Create the annotated tag on the release commit when it does not exist, then push it:

     ```sh
     if ! git rev-parse -q --verify "refs/tags/v$VERSION" >/dev/null; then
       git tag -a "v$VERSION" "$RELEASE_COMMIT" -m "Servo $VERSION"
     fi
     git push origin "refs/tags/v$VERSION"
     ```

   - Create the GitHub Release from the changelog body with its frontmatter stripped:

     ```sh
     awk 'NR == 1 && $0 == "---" { fm = 1; next } fm && $0 == "---" { fm = 0; next } !fm' \
       "docs/content/changelog/$SLUG.md" \
       | gh release create "v$VERSION" --verify-tag --title "$VERSION" --notes-file -
     ```

     Add `--prerelease` when `$VERSION` contains `-rc.`. Do not pass `--latest`.
   - The published GitHub Release triggers `.github/workflows/docs-pages.yml`. Report the release URL and, when asked to verify deployment, check the resulting docs workflow run.

## Recovery

- **Release PR needs changes:** push updates to the release branch. Keep one release commit while the PR is open (`git commit --amend --no-edit` is fine); if the version changes, close the PR, delete the branch, and restart Phase 1 from a clean checkout synced to `main`.
- **Publish failed partway:** rerun `scripts/publish-crates.sh` from a clean checkout synced to `main`. It skips versions already in the sparse index and resumes at the first missing crate. Do not create the tag until all derived published crates are published.
- **Tag pushed but GitHub Release missing:** create the GitHub Release with `gh release create ... --verify-tag` from the changelog. Do not republish.
- **Mistake after publish:** crates.io versions are immutable. Stop, do not reuse the version, and cut a new version with the normal flow.

## Related

`spec/adr/0014-local-releases-with-the-release-skill.md` · `spec/adr/0013-publish-the-secrets-plugin.md` · `spec/adr/0016-publish-the-sandbox-plugin.md` · `spec/adr/0020-publish-the-context-and-compaction-plugins.md` · `spec/adr/0022-publish-the-context-files-plugin.md` · `spec/adr/0024-publish-the-skills-plugin.md` · `spec/adr/0026-publish-the-mcp-plugin.md` · `spec/adr/0028-worktree-plugin.md` · `spec/adr/0029-publish-the-budgeting-plugin.md` · `spec/adr/0032-btw-plugin-and-ephemeral-forks.md` · `spec/adr/0034-checkpoints-plugin.md` · `spec/adr/0040-user-hooks-and-mcp-elicitation.md` · `spec/adr/0042-published-set-from-manifests.md` · `docs/README.md` · `spec/tech/quality.md`
