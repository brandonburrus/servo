# Servo

Agentic AI harness designed for simplicity, transparency, and extensibility ⚡️

Design inspired by the [Microsoft FreeHand](https://github.com/microsoft/FreeHand) project, exposes only a single `bash` tool to the model, and uses a plugin-based extensible architecture.

## Docs

| Doc | What it answers |
|---|---|
| [`spec/ARCHITECTURE.md`](spec/ARCHITECTURE.md) | Constraints, system context, crate map, and the decision register |
| [`spec/PRD.md`](spec/PRD.md) | What Servo is for, who it is for, and what it must do |
| [`spec/ROADMAP.md`](spec/ROADMAP.md) | Component deliverables, implementation status, and milestone gates |
| [`spec/product/`](spec/product/index.md) | Journeys, acceptance requirements, open questions |
| [`spec/tech/`](spec/tech/index.md) | Loop, providers, executors, sessions, config, surfaces, quality |
| [`spec/adr/`](spec/adr/index.md) | Decisions and why they were made |

## Install

Once a release is published on crates.io:

```sh
cargo install servo-agent
```

This installs the `servo` binary with the default-on terminal UI. A build without
it uses `cargo install servo-agent --no-default-features`.

## Publishing

Only the four crates in [ADR-0010](spec/adr/0010-publishable-crates.md) are
published. Release publishing is recorded in
[ADR-0011](spec/adr/0011-publish-releases-with-oidc.md).

The `0.1.0` bootstrap is manual because crates.io Trusted Publishing requires
each crate to already exist:

1. Publish in order with a temporary crates.io token. The script waits for each
   version to appear in the sparse index before the next:

   ```sh
   CARGO_REGISTRY_TOKEN=<temporary-token> scripts/publish-crates.sh
   ```

2. Create a GitHub environment named `release` and add the required protection
   rules for it.
3. On crates.io, add a Trusted Publisher to each of `servo-agent-sdk`,
   `servo-agent-core`, `servo-agent-tui`, and `servo-agent` with repository
   owner `brandonburrus`, repository `servo`, workflow filename `release.yml`,
   and environment `release`.
4. Revoke the temporary crates.io token.

Publishing the `v0.1.0` GitHub Release afterwards runs the workflow and skips the
versions that are already present. For later releases, tag `vX.Y.Z` and publish
a final GitHub Release, or tag `vX.Y.Z-rc.N` and publish a prerelease; the
workflow takes the crate version from the tag, rewrites the workspace manifests
and lockfile, and publishes any missing crates through OIDC. No workspace
version bump is required.

## License

`servo-agent-sdk` is [MIT](LICENSE-MIT) so plugins and external tools can depend on it freely.
Everything else is [FSL-1.1-MIT](LICENSE.md).
