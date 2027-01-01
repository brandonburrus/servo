# Contributing to Servo

Servo is a personal, hobbyist project with one maintainer,
[Brandon Burrus](https://github.com/brandonburrus). Read
[GOVERNANCE.md](GOVERNANCE.md) for how decisions are made and the project's
licensing intent.

## Public pull requests are paused until version 1.0

**Servo is not accepting public pull requests until version 1.0 is released.**
Do not open a pull request. Unsolicited pull requests will be closed without
review, including small fixes, documentation changes, and dependency updates.

Before version 1.0, the public way to participate is through GitHub issues:

- report a reproducible bug
- ask a usage question
- suggest an improvement or new feature

If the maintainer wants a code contribution, they will ask for it in the
relevant issue. Do not start implementation work in a fork and expect it to be
merged. You may still fork and experiment under the project's license, but the
project is not accepting public code contributions yet.

The policy for public pull requests after version 1.0 will be published here
before any are accepted.

## Opening an issue

Search existing issues first and use the issue templates. Keep each issue
focused on one problem.

For a bug report:

- include the output of `servo --version`
- describe the steps to reproduce it, the expected behavior, and what happened
- include `servo doctor -d` output or relevant logs when useful
- remove API keys, tokens, credentials, and private project contents before
  posting

For a feature request, describe the problem and use case before proposing a
solution. Opening an issue does not mean it will be accepted, fixed, or
scheduled.

For a security vulnerability, do not open a public issue. Use GitHub's
[private vulnerability reporting](https://github.com/brandonburrus/servo/security/advisories/new).
Include the affected version, reproduction details if available, and the impact
you expect; a weaponized exploit is not required.

## Building and running locally

You do not need to build from source to report a bug, but it helps when testing
a workaround or collecting diagnostics. The repository pins its Rust toolchain
in `rust-toolchain.toml`.

```sh
cargo build --workspace --locked
cargo run -p servo-agent --bin servo -- --version
```

The repository checks are driven by the `Taskfile.yml`. `task setup` installs
the pinned tools, `task test` runs the test suite, and `task verify` runs the
full local gate. The [documentation site](https://getservo.dev) and
[specification](spec/index.md) describe how Servo behaves and how it is built.

## License

`servo-agent-sdk`, `servo-agent-plugin-sdk`, and `servo-agent-protocol` are licensed under [MIT](LICENSE-MIT). Everything else is
licensed under [FSL-1.1-MIT](LICENSE.md). See [GOVERNANCE.md](GOVERNANCE.md) for
why.
