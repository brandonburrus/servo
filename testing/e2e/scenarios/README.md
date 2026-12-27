# End-to-end scenarios

Each file here describes one behavior the suite must prove about a *real*
`servo` process: what the model is scripted to say, what the user types, and
what the resulting session log must contain. The Rust driver lives in
`../tests/common/` (the mock provider server, the process runner, and the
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
      body_not: 'cache_control'   # regex the whole request body must not match
      extends_previous: true      # the tool schema and every earlier message
                                  # are exactly what the previous request sent
      min_gap_ms: 1900            # this request arrived at least this long after
                                  # the endpoint sent its previous reply: what
                                  # shows a `Retry-After` was waited out
    text: "the answer"            # a prose reply...
    tool_calls:                   # ...or the commands it asks for
      - name: bash
        arguments: { command: "echo hi", description: "Print a line" }
    status: 500                   # ...or a failure, with an optional
    retry_after_s: 0              # `Retry-After` in seconds
    disconnect: true              # ...or no answer: the connection is dropped
    error_body:                   # the whole body of a `status` reply, in place
      error: { code: insufficient_quota }   # of `{"error":{"message":"scenario failure"}}`
    headers:                      # extra response headers, on `status` replies and
      retry-after-ms: "1500"      # on normal ones; a value may hold `{now+3s}` or
      Retry-After: "{now+3s}"     # `{now-3s}`, which becomes the HTTP date that far
                                  # from the moment the reply is sent
    reasoning_content: "weighed"  # the thought, sent as `message.reasoning_content`
    reasoning: "weighed"          # or under `reasoning`, the other spelling
                                  # (`delta.*` in pieces, when streamed)
    refusal: "I can't help"       # sent as `message.refusal` (`delta.refusal` when
                                  # streamed) with no content, in place of `text`
    finish_reason: content_filter # the ending, in place of `stop` (`tool_calls`
                                  # when the reply asks for commands)
    served:                       # who answered, put at the top level of the body
      model: other-model          # (of every chunk, when streamed); each key is
      system_fingerprint: fp_1    # sent only when named
      service_tier: default
    usage:                        # the `usage` object, spelled as the endpoint does,
      prompt_tokens: 10           # in place of one token each way; nested counts
      completion_tokens: 4        # like `completion_tokens_details` go here
      completion_tokens_details: { reasoning_tokens: 3 }
    delay_ms: 2000                # hold the reply, so a signal has a target
    usage:                        # the tokens the endpoint reports for the
      prompt_tokens: 190000       # reply, for a scenario about what a spend
      completion_tokens: 1000     # adds up to; a token each way when absent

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
                                  # `{child}` is the one a spawn made, `{grandchild}`
                                  # the one it spawned, and `{fork}` the one
                                  # `session fork` made; each also works in `run`,
                                  # as in `--resume={fork}`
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

Two placeholders are replaced in the whole file before it is parsed: `{version}`
is this build's version, and `{mcp_fixture}` is the absolute path of the MCP
plugin's stdio test server (`mcp_fixture`, an example of `servo-agent-plugin-mcp`,
or whatever `SERVO_MCP_FIXTURE_BIN` names), for a config that defines it as a
server. `task test:e2e` builds it beside the two binaries; a scenario that never
names it never needs it built.

Four more placeholders name a session, which is the binary's to choose:
`{session}` is one nothing spawned and nothing copied, `{child}` is one spawned
from it, `{grandchild}` one spawned from that, and `{fork}` one `session fork`
made. Each names exactly one session, or the scenario fails. They work in `run`,
in `write` and `replace`, and in the text an expectation looks for, which is how a
scenario pins which session a line is about.

Only write a scenario when the thing under test is process behavior: signals,
kill and resume, sandboxing, the dispatcher socket, HTTP retry on the wire, or a
surface's rendering. Anything expressible against an in-process fake belongs in a
unit test.

Scenarios land with the features they cover; the list of required coverage is in
[`spec/tech/quality.md`](../../../spec/tech/quality.md) under Testing Strategy.
