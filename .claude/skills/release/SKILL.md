---
name: release
description: Cuts a Servo release from the changes since the previous version tag. It writes the changelog, archives docs, bumps the workspace version, and opens one release PR; after that PR merges it creates a draft GitHub Release, tags the release commit so CI builds and checks the binaries and publishes the crates, and publishes the release, which deploys the docs. Use when asked to release, cut a release, publish crates, or ship the next version.
---

# Release

Cut a Servo release in two phases. Phase 1 prepares one release commit and opens a PR. Phase 2 runs only after that PR is merged into `main`: it creates a draft GitHub Release and pushes the release tag, waits for CI to build the binaries into the draft, check them, and publish the crates, and publishes the release, which deploys the docs.

Both phases run from any clean checkout whose `HEAD` equals `origin/main`: the main checkout or a linked worktree.

## Rules

- **Clean and synced:** start only when `git status --porcelain` is empty and, after `git fetch origin`, `HEAD` equals `origin/main`. The branch name does not matter, because the commit decides what is released and Git lets only one checkout hold `main`. In a clean linked worktree that is on another commit, run `git switch --detach origin/main` first. In the main checkout, stop and report instead. Never stash, reset, or work around a dirty tree.
- **One release commit:** put the changelog, archived docs, `docs/versions.json`, workspace version bump, and `Cargo.lock` in one `chore: release v<version>` commit on a `release/v<version>` branch, opened as a pull request to `main`.
- **Strictly user-facing changelog:** write `CHANGELOG.md` and `docs/content/changelog/$SLUG.md` for end users: new capabilities, configuration, commands, behavior changes, and observable fixes. Omit internal refactors, implementation details, test/build/CI/dependency churn, and developer API or SDK symbol inventories. Describe what a user can do or observe, not the APIs or internals added to implement it.
- **Choose the version from the changes:** inspect commits since the previous final `v<major>.<minor>.<patch>` tag, review what changed, and choose between a minor and a patch bump. Use a minor bump for new features or capabilities and a patch bump for fixes, docs, tests, refactors, build, CI, or chores. A breaking change (`!` or `BREAKING CHANGE:`) does not require a major bump before 1.0: classify it by what changed, like any other commit. Before 1.0, use a major bump only when the owner explicitly asks for major; never prompt for one on your own. From 1.0, a breaking change needs a major bump: name the change and wait for the owner to confirm it.
- **Explicit input overrides:** an explicit version or tag from the owner wins. Never take a major bump without the owner's word, and never choose a version that is already tagged or published.
- **Prereleases:** support `v<version>-rc.<n>` only when the owner explicitly asks for a prerelease. Pass `true` as the second argument to `set-release-version.py`, create the draft with `--prerelease`, and never reuse a published version. If an rc tag already exists for the computed base version and the owner did not specify final or another rc, stop and ask.
- **Never publish from the release branch.** Do not publish crates, push a tag, or create a GitHub Release until the release PR is merged into `main`.
- **Nothing final before the binaries.** crates.io versions cannot be taken back, so no crate is published until the draft holds every checked file, and the release is published last.
- **Never reuse a version.** crates.io versions are immutable. Check tags and the crates.io sparse index before writing anything; stop if the computed version already exists.
- **Never run a release as a test.** Do not execute this workflow while changing the skill or release tooling.
- **The workflow publishes the crates, you do not:** `.github/workflows/release.yml` signs in to crates.io through trusted publishing. Never run `scripts/publish-crates.sh` without `--preflight` or `--list`, and never ask for a crates.io token. The PR, the tag, and the GitHub Release use `gh auth`. If it fails, stop and tell the owner to run `gh auth login`.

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

     The optional ` (#<PR>)` suffix covers squash merges. If `$RELEASE_COMMIT` is non-empty and `v$WORKSPACE_VERSION` is absent both locally and from `git ls-remote --tags origin "refs/tags/v$WORKSPACE_VERSION"`, Phase 1 is already complete: continue with Phase 2. If the tag exists too, ask `gh release view "v$WORKSPACE_VERSION" --json isDraft --jq .isDraft`: `false` means the current release is complete, so stay in Phase 1 to prepare the next version; `true` means it stopped partway, so continue with Phase 2; no release at all is covered under [Recovery](#recovery).
   - Find the tag of the previous final release. It is asked of GitHub, since a version whose build failed leaves a tag that was never released:

     ```sh
     PREV_TAG="$(gh release view --json tagName --jq .tagName)"
     ```

     Verify `$PREV_TAG` is an ancestor of `HEAD` with `git merge-base --is-ancestor "$PREV_TAG" HEAD`. If there is no final tag, stop and ask for the baseline version.
   - Read `docs/versions.json`. Its `current` version must match `$PREV_TAG` without the leading `v`; an rc release never becomes `current`. Otherwise stop and report the drift.

2. **Choose the version.** Inspect the changes with `git log --no-merges --format='%h %s%n%b' "$PREV_TAG..HEAD"` and `git diff --stat "$PREV_TAG..HEAD"`. Review what changed and choose minor or patch per the rules above, and state the chosen version plus the commits that drove it. If there are no changes, stop.
   - Check local and remote tags: both `git tag --list "v$VERSION"` and `git ls-remote --tags origin "refs/tags/v$VERSION"` must be empty. A tag left by a version that was given up takes its number with it: use the next patch number.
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

     Never name a shell variable `path`: zsh ties it to `PATH`, so the loop silently stops finding `curl` and every crate reads as `missing`. A 404 for a crate means it has never been published, not a fetch error.

     If any crate already has `$VERSION`, stop and tell the owner to choose an explicit new version. Never overwrite or reuse a published version.

     If a crate answers with a 404, stop: it is new, and the workflow cannot create it. See "New crate" under [Recovery](#recovery).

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
   - For an rc release, skip the archive: the site stays on the latest stable release and only lists the candidate as upcoming in its changelog. The notes of a candidate may link only to pages that the stable docs already have.
   - Otherwise read the outgoing version from `docs/versions.json` (`current`). If that release is not archived, run `task docs:archive -- "$OUTGOING"`. It snapshots `docs/content/latest` from the `v$OUTGOING` tag, not the working tree, which already documents the new release; if the tag is missing locally, fetch it, and never copy the pages by hand. If the release is already archived, skip; never edit frozen archives.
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
   - Open a ready PR with `gh pr create --base main --head "release/v$VERSION" --title "chore: release v$VERSION" --body "<body>"`. The body must state the bump rationale, link `CHANGELOG.md` and `docs/content/changelog/$SLUG.md`, name the archived outgoing version, and note that tagging, the binaries, publishing, and the GitHub Release happen after merge by rerunning `/release` from a clean checkout synced to `main`.
   - The push also builds the four release binaries, without uploading them (`.github/workflows/release.yml`). They are no required check, so before reporting, confirm with `gh run list --workflow release.yml --branch "release/v$VERSION"` that the run passed, or say that it has not finished. A fault found here costs nothing; after the tag it costs the version.
   - Stop and report the PR URL. Tell the owner to merge the PR and run `/release` again. Do not publish, tag, or create the GitHub Release in Phase 1.

## Phase 2: publish after the release PR merges

Run this only from a clean checkout synced to `main`, by the same rule as Phase 1. A worktree that prepared the PR is still on `release/v<version>`, so it needs `git switch --detach origin/main`.

1. **Confirm the merged release state.** Check that `git status --porcelain` is empty and `HEAD` equals `origin/main` after `git fetch origin`. Read the workspace version from `Cargo.toml` (`[workspace.package] version`) or `cargo metadata --locked --no-deps --format-version 1`. Set `VERSION` and `SLUG` for it, then verify:
   - `CHANGELOG.md` contains a `## [$VERSION]` section, and `docs/content/changelog/$SLUG.md` exists.
   - `docs/versions.json` names `$VERSION` as `current` with `cratesPublished: true`. An rc release is only listed there with `cratesPublished: true`.
   - Resolve `RELEASE_COMMIT` with the same subject lookup as Phase 1, using `VERSION`. It must be non-empty and an ancestor of `HEAD` (`git merge-base --is-ancestor "$RELEASE_COMMIT" HEAD`). If `main` advanced past the release commit, tag `$RELEASE_COMMIT`, not `HEAD`.
   - Check local and remote tags. If the remote tag exists and the local tag does not, fetch it with `git fetch origin "refs/tags/v$VERSION:refs/tags/v$VERSION"`. If `v$VERSION` exists, verify `git rev-list -n 1 "v$VERSION"` equals `$RELEASE_COMMIT`; stop if not. If the GitHub Release is public, report that the release is already complete and stop. If it is a draft, continue with the first step below that is not done.

2. **Check before anything leaves this machine.** Both must pass:

   ```sh
   python3 scripts/release-assets.py immutable
   scripts/publish-crates.sh --preflight
   ```

   The first fails while the repository's immutable releases are off. Ask the owner to turn them on in the repository settings; never go on without them. The second compiles every crate from its package, which takes some minutes and which the workflow does not repeat. It also stops when crates.io does not know a crate (see "New crate" under [Recovery](#recovery)).

3. **Create the draft, then push the tag.** Look at what is there first (`gh release view "v$VERSION" --json isDraft,assets`), and make only what is missing. The draft comes first, because the tag starts a workflow that uploads to it.
   - The tag publishes the crates once the binaries pass, so push it only when everything above has passed.
   - Create the draft from the changelog body with its frontmatter stripped, and links within the site made whole, since `/docs/` leads nowhere on GitHub. Link to the notes of a candidate as `/changelog/<version>/`:

     ```sh
     awk 'NR == 1 && $0 == "---" { fm = 1; next } fm && $0 == "---" { fm = 0; next } !fm' \
       "docs/content/changelog/$SLUG.md" \
       | sed 's#](/#](https://getservo.dev/#g' \
       | gh release create "v$VERSION" --draft --target "$RELEASE_COMMIT" --title "$VERSION" --notes-file -
     ```

     Add `--prerelease` when `$VERSION` contains `-rc.`. Do not pass `--latest`. Never create it without `--draft`: a published release cannot be given files.
   - Create the annotated tag on the release commit when it does not exist, then push it:

     ```sh
     if ! git rev-parse -q --verify "refs/tags/v$VERSION" >/dev/null; then
       git tag -a "v$VERSION" "$RELEASE_COMMIT" -m "Servo $VERSION"
     fi
     git push origin "refs/tags/v$VERSION"
     ```

4. **Wait for the binaries and the crates.** Find the run of `.github/workflows/release.yml` for the tag, which can take a few seconds to appear, and wait for it:

   ```sh
   RUN_ID="$(gh run list --workflow release.yml --branch "v$VERSION" --event push --limit 1 --json databaseId --jq '.[0].databaseId')"
   gh run watch "$RUN_ID" --exit-status --compact
   ```

   It builds the four archives, uploads them with `SHA256SUMS` to the draft, and checks the draft: exactly those files, each archive matching its checksum, each file attested for this tag and commit. Only then does the job `Publish the crates` start. When the environment `release` asks for an approval, the run waits there: give the owner the link of the run and say that approving publishes the crates, which cannot be taken back. Do not approve it for them. When the run fails, see [Recovery](#recovery).

5. **Publish the release.**

   ```sh
   python3 scripts/release-assets.py immutable \
     && python3 scripts/release-assets.py check "$VERSION" "$RELEASE_COMMIT" \
     && gh release edit "v$VERSION" --draft=false
   ```

   This locks the files and the tag, and triggers `.github/workflows/docs-pages.yml`, which for a prerelease deploys the stable docs again with the candidate's notes. Report the release URL and, when asked to verify deployment, check the resulting docs workflow run.

## Recovery

- **Release PR needs changes:** push updates to the release branch. Keep one release commit while the PR is open (`git commit --amend --no-edit` is fine); if the version changes, close the PR, delete the branch, and restart Phase 1 from a clean checkout synced to `main`.
- **Phase 2 stopped partway:** run it again. Each step skips what is done: a public release is complete, a draft waits for the workflow or runs its failed jobs again, and is published when the run has passed.
- **A build failed by accident** (a runner, the network, or a job that reached its time limit): `gh run rerun "$RUN_ID" --failed`, on the same tag, then step 4 again.
- **A build failed because of the code or the workflow:** the version is lost, because a tag is never moved. No crate has been published yet. Tell the owner, and once they agree delete the draft with `gh release delete "v$VERSION" --yes`, leaving the tag. Revert the release commit in a normal PR together with the fix, so the changelog, docs manifest, and workspace version name the last published release again, then start Phase 1. It takes the next number that has no tag.
- **Publishing the crates failed partway:** run the job again with `gh run rerun "$RUN_ID" --failed`. It skips versions already in the sparse index and goes on at the first missing crate. When crates.io refuses the sign-in or an upload, the crate's trusted publishing on crates.io does not name this repository, `release.yml`, and the environment `release`: ask the owner to correct it, then run the job again. Do not publish the release until every crate is out.
- **New crate:** trusted publishing cannot create a crate, and a new one needs the owner's explicit approval. Ask for it, then ask the owner to publish a placeholder by hand, before the tag: an empty library with the crate's name, a license, a description, and version `0.0.1`, from a folder outside the workspace. Then they add trusted publishing in its settings on crates.io (owner `brandonburrus`, repository `servo`, workflow `release.yml`, environment `release`). The workflow publishes the real version.
- **Tag pushed but no GitHub Release:** ask the owner whether the version was given up. If it was not, create the draft as in step 3, never a public release, and run the tag's workflow again.
- **Mistake after publish:** crates.io versions and published releases are immutable. Stop, do not reuse the version, and cut a new version with the normal flow.

## Related

`spec/adr/0014-local-releases-with-the-release-skill.md` · `spec/adr/0013-publish-the-secrets-plugin.md` · `spec/adr/0016-publish-the-sandbox-plugin.md` · `spec/adr/0020-publish-the-context-and-compaction-plugins.md` · `spec/adr/0022-publish-the-context-files-plugin.md` · `spec/adr/0024-publish-the-skills-plugin.md` · `spec/adr/0026-publish-the-mcp-plugin.md` · `spec/adr/0028-worktree-plugin.md` · `spec/adr/0029-publish-the-budgeting-plugin.md` · `spec/adr/0032-btw-plugin-and-ephemeral-forks.md` · `spec/adr/0034-checkpoints-plugin.md` · `spec/adr/0040-user-hooks-and-mcp-elicitation.md` · `spec/adr/0042-published-set-from-manifests.md` · `spec/adr/0081-release-binaries-built-in-ci.md` · `spec/adr/0114-crates-are-published-by-the-release-workflow.md` · `spec/tech/distribution.md` · `docs/README.md` · `spec/tech/quality.md`
