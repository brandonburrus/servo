# End-to-end scenarios

Each file here describes one behavior the suite must prove about a *real*
`servo` process: what the model is scripted to say, what the user types, and
what the resulting session log must contain. The Rust driver lives in
`../tests/common/` (the mock Chat Completions server, the process runner, and the
scenario schema); `../tests/scenarios.rs` names one test per file here.

A scenario is YAML with three top-level keys, and every key is checked: a
misspelled one is an error, not something quietly ignored.

```yaml
# reply: what the fake model returns for the next request, in order.
reply:
  - assert:                       # checked BEFORE the reply is sent
      messages: 2                 # how many entries `messages[]` carries
      tools: true                 # whether the `bash` tool is offered
      last_tool_result: "exit=0"  # regex the newest `tool` message matches
      tool_schema: '"dir"'        # regex the serialized tool schema matches
      body: '"stream":\s*true'    # regex the whole request body matches
    text: "the answer"            # a prose reply...
    tool_calls:                   # ...or the commands it asks for
      - name: bash
        arguments: { command: "echo hi", description: "Print a line" }
    status: 500                   # ...or a failure, with an optional
    retry_after_s: 0              # `Retry-After` in seconds
    delay_ms: 2000                # hold the reply, so a signal has a target

# actions: what the frontend does, one process each.
actions:
  - run: ["run", "say hello"]     # arguments after `servo`
    stdin: "the task\n"           # written, then stdin is closed
    wait_ms: 10000                # killed, failing the scenario, after this
    env: { KEY: value }           # layered over the harness's environment
    write:                        # files to write before the process starts,
      .servo.json: "{ not json"   # relative to the shared scratch directory
    replace:                      # or to rewrite, for the state a crash leaves:
      .servo/sessions/{session}/meta.json:   # `{session}` is the one session,
        from: scenario-two                    # so a scenario can reach inside it
        to: scenario-one                      # `from` must be there, or it fails
    signals:
      - after: request            # `request` (a reply has been sent for) or
        after_ms: 100             # `start` (spawn); the countdown starts there
        signal: int               # int | term | kill
        requests: 2               # with `request`: the countdown starts once the
                                  # endpoint has received this many requests, not
                                  # the first. For a kill that has to land after a
                                  # session below this one has started

# expect: assertions once every process has exited.
expect:
  requests: 1                     # total requests the endpoint received
  quiet: beats.txt                # a file that must stop growing once every
                                  # process has exited, so nothing it wrote to
                                  # is still running
  processes:                      # one per action, in order
    - exit: 0                     # a signal death is reported as 128 + signal
      stdout_contains: ["the answer"]
      stderr_contains: ["- Print a line"]
      quiet: beats.txt            # the same, checked as soon as THIS process has
                                  # exited, before the next one starts: for a
                                  # command that a later process would stop, so
                                  # it shows this one stopped it
  events:                         # in order, in the `--json` stream
    - type: turn.started
    - type: turn.finished
      reason: completed
```

Every key inside a block is optional: use only the ones the scenario needs.

A session's id is the binary's to choose, so a scenario names one by how far below
a session someone started it is: `{session}` is one nothing spawned, `{child}` is one
spawned from it, and `{grandchild}` one spawned from that. Each names exactly one
session, or the scenario fails. They work in `run`, in `write` and `replace`, and in
the text an expectation looks for, which is how a scenario pins which session a
line is about.

Only write a scenario when the thing under test is process behavior: signals,
kill and resume, sandboxing, the dispatcher socket, HTTP retry on the wire, or a
surface's rendering. Anything expressible against an in-process fake belongs in a
unit test.

Scenarios land with the features they cover; the list of required coverage is in
[`spec/tech/quality.md`](../../../spec/tech/quality.md) under Testing Strategy.
