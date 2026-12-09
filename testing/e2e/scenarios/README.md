# End-to-end scenarios

Each file here describes one behavior the suite must prove about a *real*
`servo` process: what the model is scripted to say, what the user types, and
what the resulting session log must contain. The Rust driver for them lives in
this crate: `../src/` (mock Chat Completions server) and `../tests/` (assertions).

A scenario is YAML with three top-level keys:

```yaml
# reply: what the fake model returns for the next request, in order. Each entry
#   asserts something about the request it answers (message count, last tool
#   result matching a regex, tool schema) and then replies with text, tool
#   calls, or an HTTP error.
# actions: what the frontend does, as CLI invocations or keystrokes.
# expect: assertions over the session event log after the process exits.
reply: []
actions: []
expect: []
```

Only write a scenario when the thing under test is process behavior: signals,
kill and resume, sandboxing, the dispatcher socket, HTTP retry on the wire, or a
surface's rendering.
Anything expressible against an in-process fake belongs in a unit test.

Scenarios land with the features they cover; the list of required coverage is in
`spec/tech-spec.md` under Testing Strategy.
