---
type: Architecture Decision Record
title: "ADR-0077: The config JSON Schema is generated from the key tree and from each plugin's own settings"
description: One JSON Schema for config.json and .servo.json is published at getservo.dev, written from core's key tree and from the schema each plugin derives from the structs it reads.
tags: [spec, adr, config, plugin]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-23T00:00:00Z" }
---

# ADR-0077: The config JSON Schema is generated from the key tree and from each plugin's own settings

**Status**: Accepted
**Date**: 2026-12-23
**Deciders**: @brandonburrus

## Context

Servo refuses a key it does not read, but a person only learns that when the next
session starts. An editor can say it while they type, given a JSON Schema. A
schema written by hand would drift from the code with the first new key.

Core's keys already live in one tree that drives validation and the reference
tables. Each plugin owns and checks its own block, and core links no plugin.

## Decision

**One schema, at `https://getservo.dev/config.json`, for `config.json` and
`.servo.json`.** It is committed as `docs/public/config.json`, so it deploys with
the docs site.

**It is generated.** Core's keys come from the key tree. A plugin's block comes
from `Plugin::config_schema`, which returns JSON and nothing by default. A built-in
derives it from the structs that read its settings.

**No release binary carries `schemars`.** A built-in with settings derives behind a
`schema` cargo feature of its own, which turns on the SDK's. Only the CLI's tests
enable those features, so the generator is a test.

```rust
// servo-agent-sdk
trait Plugin {
    fn config_schema(&self) -> Option<serde_json::Value> { None }
}
// behind the `schema` feature
pub fn settings_schema<T: schemars::JsonSchema>() -> serde_json::Value;

// servo-agent-core
pub fn config_json_schema(plugins: &[Arc<dyn Plugin>]) -> serde_json::Value;
```

A test in the CLI, which links every built-in, fails while the committed file
differs from what the code gives, or while a built-in states no schema.
`task docs:config` rewrites the file.

**It is looser than the loader.** A file is one layer of the configuration, so the
schema flags a misspelled key inside a known block, a wrong type, and a value that
is not one of a key's tokens. A top-level key it does not know is a plugin's block.
A key is required only where no other layer could give it.

**Servo writes `$schema` into a config file it creates.** It never adds it to a
file that exists.

## Alternatives Considered

### Write the schema by hand
- **Why rejected:** nothing would fail when a key is added.

### Derive core's keys from Rust types too
- **Why rejected:** core reads a merged JSON value key by key, so no type holds the
  shape. The key tree already is the single list.

### Derive in every build, so a released `servo` can print the schema
- **Why rejected:** owner decision. The docs site already publishes the file, and
  the binary would carry a schema library for it.

### Return `schemars::Schema` from the trait
- **Why rejected:** it would tie the SDK's public contract to one schema library's
  major version, for plugins that may write their schema another way.

## Consequences

- **Easier:** an editor flags a typo and describes each key, and a new core key
  needs no work beyond the tree.
- **Harder:** a released `servo` cannot produce the schema itself. A new plugin has
  to state one, and one with settings needs the feature. A newer published schema
  can accept a key an older Servo refuses.
- Themes and keybindings have no schema yet.

## Related

[ADR-0011](0011-config-shape-and-trust.md) · [ADR-0047](0047-feature-gated-sdk-crate.md)
