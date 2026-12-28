# Security policy

## Reporting a vulnerability

Please report it privately, as a
[security advisory on GitHub](https://github.com/brandonburrus/servo/security/advisories/new).
Do not open a public issue.

Include the version (`servo --version`), your platform, how to reproduce it, and
the impact you expect. A working exploit is not needed.

## Supported versions

Until version 1.0, only the latest release gets security fixes. A fix goes into
the next release.

## Disclosure

Details stay private until a release has the fix. They are then disclosed in the
release notes or a security advisory.

## What counts as a vulnerability

[Servo security](spec/SECURITY.md) says what Servo promises on each platform, who
and what it trusts, and what is out of scope. In short:

- **A vulnerability** is a broken promise, such as a command of the model getting
  out of the sandbox, or a project's config loosening your limits.
- **Not a vulnerability** is what a command does where there is no sandbox, which
  is every platform but macOS today, or what a program that you approved does.
