---
name: release
description: Prepares a Servo release from the changes since the previous version tag. It chooses the version, writes the changelog, runs the script that archives docs and bumps versions, and opens one release PR. Merging that PR starts the workflows that tag, build, publish the crates after the owner's approval, publish the GitHub Release, and deploy the docs. Use when asked to release, cut a release, publish crates, or ship the next version, and when a release stopped partway.
---

# Release

You prepare one pull request. GitHub Actions does everything after its merge:

1. You open the release PR from `release/v<version>`. Its checks also build the four binaries and compile every crate from its package.
2. The owner reads the notes and merges.
3. `.github/workflows/tag-release.yml` creates the draft GitHub Release and the tag, and starts `release.yml` on the tag.
4. `.github/workflows/release.yml` builds the binaries into the draft and checks them. Then it waits for the owner to approve the environment `release`.
5. After the approval it publishes the crates, the Python packages `servo-workflow` and `servo-agent-sdk`, and the npm package `servo-agent-sdk`, then the GitHub Release, then starts the docs deployment, and comments the outcome on the PR.

This works from any clean checkout, in the cloud or on the owner's machine. Commands use `gh api`, because `gh pr` and `gh release` do not work in a cloud session.

## Rules

- **Clean and synced:** start only when `git status --porcelain` is empty and, after `git fetch origin --tags`, `HEAD` equals `origin/main`. The branch name does not matter. In a clean linked worktree or a cloud checkout on another commit, run `git switch --detach origin/main` first. In the owner's main checkout, stop and report instead. Never stash, reset, or work around a dirty tree.
- **The owner merges and approves.** Never merge the release PR, turn on auto-merge, or approve the environment `release`. Approving publishes the crates, which cannot be taken back.
- **Never do a workflow's step by hand:** no tag, no GitHub Release, no `cargo publish`, and no `scripts/publish-crates.sh` without `--preflight` or `--list`. [Recovery](#recovery) names the exceptions.
- **Strictly user-facing changelog:** write `CHANGELOG.md` and `docs/content/changelog/$SLUG.md` for end users: new capabilities, configuration, commands, behavior changes, and observable fixes. Omit internal refactors, implementation details, test/build/CI/dependency churn, and developer API or SDK symbol inventories. Describe what a user can do or observe, not the APIs or internals added to implement it. Leave out what `servo --help` leaves out (`UNLISTED` in `cli/src/verbs.rs`), such as the web interface, and the Mac app, until the owner makes them public.
- **Choose the version from the changes:** inspect commits since the previous final `v<major>.<minor>.<patch>` tag, review what changed, and choose between a minor and a patch bump. Use a minor bump for new features or capabilities and a patch bump for fixes, docs, tests, refactors, build, CI, or chores. A breaking change (`!` or `BREAKING CHANGE:`) does not require a major bump before 1.0: classify it by what changed, like any other commit. Before 1.0, use a major bump only when the owner explicitly asks for major; never prompt for one on your own. From 1.0, a breaking change needs a major bump: name the change and wait for the owner to confirm it.
- **Explicit input overrides:** an explicit version or tag from the owner wins. Never take a major bump without the owner's word, and never choose a version that is already tagged or published.
- **Release candidates only when asked:** prepare `<version>-rc.<n>` only when the owner explicitly asks for one. Most releases have none. If an rc tag already exists for the computed base version and the owner did not specify final or another rc, stop and ask.
- **Never reuse a version.** crates.io versions are immutable. Check tags and the crates.io sparse index before writing anything; stop if the computed version already exists.
- **Never run a release as a test.** Do not execute this workflow while changing the skill or release tooling.

## Prepare the release PR

1. **Preflight.** Run from the repository root and stop unless every check passes:
   - The checkout is clean and synced, as above.
   - `python3 scripts/release-assets.py immutable` passes. It fails while the repository's immutable releases are off: ask the owner to turn them on in the repository settings. The workflows cannot read this setting, so this is the only check before the release is public.
   - No release is underway. Take the workspace version (`[workspace.package] version` in `Cargo.toml`) and look for its release, drafts included:

     ```sh
     gh api "repos/brandonburrus/servo/releases?per_page=20" --jq '.[] | [.tag_name, .draft, .html_url] | @tsv'
     ```

     When that version is public, go on. When it is a draft, or has no release although a commit named `chore: release v<workspace version>` is on `main`, the last release has not finished: see [Follow a release](#follow-a-release).
   - Find the tag of the previous final release. It is asked of GitHub, since a version whose build failed leaves a tag that was never released:

     ```sh
     PREV_TAG="$(gh api repos/brandonburrus/servo/releases/latest --jq .tag_name)"
     ```

     Verify `$PREV_TAG` is an ancestor of `HEAD` with `git merge-base --is-ancestor "$PREV_TAG" HEAD`. If there is no final tag, stop and ask for the baseline version. The tag of a [patch of an older commit](#patch-an-older-commit) is no ancestor: go on when `CHANGELOG.md` has its entry, and leave its fixes, which are on `main` as commits of their own, out of the new notes.
   - Read `docs/versions.json`. Its `current` version must match `$PREV_TAG` without the leading `v`; an rc release never becomes `current`. Otherwise stop and report the drift.

2. **Choose the version.** Inspect the changes with `git log --no-merges --format='%h %s%n%b' "$PREV_TAG..HEAD"` and `git diff --stat "$PREV_TAG..HEAD"`. Review what changed and choose minor or patch per the rules above, and state the chosen version plus the commits that drove it. If there are no changes, stop.
   - Check local and remote tags: both `git tag --list "v$VERSION"` and `git ls-remote --tags origin "refs/tags/v$VERSION"` must be empty. A tag left by a version that was given up takes its number with it: use the next patch number.
   - Check for an open release PR with `gh api "repos/brandonburrus/servo/pulls?head=brandonburrus:release/v$VERSION" --jq '.[].html_url'`. If one exists, report it and stop instead of creating another.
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

     If any crate already has `$VERSION`, stop and tell the owner to choose an explicit new version. If a crate answers with a 404, stop: it is new, and the workflow cannot create it. See "New crate" under [Recovery](#recovery).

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
     level-two category headings (`## Added`, `## Changed`, and so on). Link to
     the notes of a candidate as `/changelog/<version>/`. The notes of a candidate
     may link only to pages that the stable docs already have.

4. **Run the script for the rest.**

   ```sh
   python3 scripts/prepare-release.py "$VERSION"
   ```

   It archives the outgoing docs from their tag, makes `$VERSION` current in `docs/versions.json`, sets it in the manifests and `Cargo.lock`, builds Servo, records the golden log and what a person reads of it (`core/tests/fixtures/said/`), runs its test, and stages the files of the release. For an rc release it only adds the candidate to `docs/versions.json`: the docs stay on the latest stable release, and its changelog lists the candidate as upcoming. Run it again after an error or a change to the notes. Never edit frozen archives or an earlier release's log.

   Then run `task docs:check`, which needs `npm ci` in `docs/` once per checkout.

5. **Open the PR.**
   - Create the branch with `git switch -c "release/v$VERSION"`. Keep that name: the workflows look for it.
   - Review `git diff --cached --stat`; do not include unrelated files.
   - Commit with `git commit -m "chore: release v$VERSION" -m "Refs: ADR-0121"` and push with `git push -u origin "release/v$VERSION"`.
   - Open a ready PR to `main`, titled exactly `chore: release v$VERSION`. The workflow finds the release by that title, so it must not change at the merge.

     ```sh
     gh api repos/brandonburrus/servo/pulls -f base=main -f head="release/v$VERSION" \
       -f title="chore: release v$VERSION" -F body=@"$BODY_FILE" --jq .html_url
     ```

     The body holds the full notes, from `python3 scripts/release-steps.py notes "$VERSION"`, because the archived docs hide them in the diff. Above them say in a few lines why this bump was chosen, and that merging starts the release and that nothing is public until the owner approves the environment `release`.
   - The push also starts `release.yml` on the branch, which builds the binaries and compiles the crates without publishing. These are no required checks, so confirm that the run passed before you tell the owner that the PR is ready:

     ```sh
     gh api "repos/brandonburrus/servo/actions/workflows/release.yml/runs?branch=release/v$VERSION&per_page=1" \
       --jq '.workflow_runs[0] | [.status, .conclusion, .html_url] | @tsv'
     ```

     A fault found here costs nothing; after the tag it costs the version.

6. **Keep it current until the merge.**
   - When the owner asks for a change to the notes, edit both changelog files, run the script again, commit, push, and update the PR body.
   - When `main` moves, merge it into the branch, read the new commits, and add what a user notices to the notes. Delete `core/tests/fixtures/logs/$VERSION.jsonl` so that the script records it again, then do the same.
   - If the version changes, close the PR, delete the branch, and start again.

## Patch an older commit

Only when the owner wants a fix released without what `main` has gained since. The fix is merged into `main` first.

1. Create `stable/<major>.<minor>` at the tag, `git cherry-pick` the fix onto it, and push it.
2. Prepare the release PR as above from that branch, with that branch as its base instead of `main`.
3. After the merge nothing starts by itself, because `tag-release.yml` runs only on `main`. With the owner's word, run `python3 scripts/release-steps.py start "$RELEASE_COMMIT"` once, on their machine, from a clean worktree of that commit. A cloud session cannot create the draft.
4. A tag pushed by a person starts `release.yml` by itself, so there are two runs on the tag. Cancel the one with the event `workflow_dispatch`.
5. Bring the release commit to `main` in a PR with another title than `chore: release v…`, which would release it again.

## Follow a release

After the merge there is nothing to run. When asked how it stands, look at the runs of `tag-release.yml` on `main` and of `release.yml` on the tag, with the command above and `branch=v$VERSION`. A run that is `waiting` needs the owner: give them its link and say that approving publishes the crates, which cannot be taken back. A release that is public with its crates and a green `docs-pages.yml` run is complete.

## Recovery

Running failed jobs again is safe at every step: each skips what is done.

```sh
gh api -X POST "repos/brandonburrus/servo/actions/runs/$RUN_ID/rerun-failed-jobs"
```

- **`tag-release.yml` failed:** run it again. It makes only what is missing.
- **It passed but found no release commit:** the title was changed at the merge. Ask the owner whether to go on, then run `python3 scripts/release-steps.py start "$RELEASE_COMMIT"` from a checkout of that commit.
- **A build failed by accident** (a runner, the network, or a job that reached its time limit): run the failed jobs again, on the same tag.
- **A build failed because of the code or the workflow:** the version is lost, because a tag is never moved. Nothing is public yet. Tell the owner, and once they agree delete the draft with `gh api -X DELETE "repos/brandonburrus/servo/releases/$RELEASE_ID"`, leaving the tag. Revert the release commit in a normal PR together with the fix, so the changelog, docs manifest, and workspace version name the last published release again, then start over. It takes the next number that has no tag.
- **Nobody approved within 30 days:** GitHub ended the run. Start it again on the tag with `gh workflow run release.yml --ref "v$VERSION"`.
- **Publishing the crates failed partway:** run the failed jobs again. The job goes on at the first missing crate. When crates.io refuses the sign-in or an upload, the crate's trusted publishing on crates.io does not name this repository, `release.yml`, and the environment `release`: ask the owner to correct it, then run it again.
- **Publishing the npm package failed:** the same holds for `servo-agent-sdk`, whose trusted publisher is set on npmjs.com. What npm has already is skipped.
- **Publishing a Python package failed:** the release goes on without it. Run the failed jobs again, which needs the owner's approval again. When PyPI refuses the sign-in, the trusted publisher of that package on PyPI does not name this repository, `release.yml`, and the environment `release`: ask the owner to correct it first.
- **Publishing the release or the docs failed:** run the failed jobs again. To deploy only the docs, start `docs-pages.yml` with `ref` set to the tag.
- **The release is public but not immutable:** the setting was turned off after the preflight. Tell the owner; the files of this release can be changed until they act.
- **New crate:** trusted publishing cannot create a crate, and a new one needs the owner's explicit approval. Ask for it, then ask the owner to publish a placeholder by hand, before the release PR merges: an empty library with the crate's name, a license, a description, and version `0.0.1`, from a folder outside the workspace. Then they add trusted publishing in its settings on crates.io (owner `brandonburrus`, repository `servo`, workflow `release.yml`, environment `release`). The workflow publishes the real version.
- **Mistake after publish:** crates.io versions and published releases are immutable. Stop, do not reuse the version, and cut a new version with the normal flow.

## Related

`spec/adr/0121-merging-the-release-pull-request-releases.md` · `spec/adr/0114-crates-are-published-by-the-release-workflow.md` · `spec/adr/0081-release-binaries-built-in-ci.md` · `spec/adr/0042-published-set-from-manifests.md` · `spec/adr/0014-local-releases-with-the-release-skill.md` · `spec/tech/distribution.md` · `spec/tech/quality.md` · `docs/README.md`
