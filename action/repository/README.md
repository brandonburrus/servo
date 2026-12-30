# Servo Agent for GitHub Actions

Runs a task with [Servo](https://getservo.dev), a coding agent, in a GitHub workflow, and hands back
its answer and the changes it made.

```yaml
on: workflow_dispatch

permissions:
  contents: read

jobs:
  servo:
    runs-on: ubuntu-latest
    cache-mode: none
    outputs:
      changed: ${{ steps.servo.outputs.changed }}
      artifact: ${{ steps.servo.outputs.artifact }}
    steps:
      - uses: actions/checkout@v7
        with:
          persist-credentials: false
      - id: servo
        uses: getservo/servo-action@v0
        with:
          task: Find the flaky test in this repository and fix it.
          model: anthropic/claude-sonnet-5-6
          api-key: ${{ secrets.ANTHROPIC_API_KEY }}
          max-cost: "2"

  publish:
    needs: servo
    if: ${{ needs.servo.outputs.changed == 'true' }}
    runs-on: ubuntu-latest
    permissions:
      contents: write
      pull-requests: write
    steps:
      - uses: actions/checkout@v7
        with:
          persist-credentials: false
      - uses: getservo/servo-action/publish@v0
        with:
          artifact: ${{ needs.servo.outputs.artifact }}
          as: pull-request
```

The first job has the model and can only read the repository. The second has no model, and opens a
draft pull request.

[The guide](https://getservo.dev/docs/use/github-action/) has every input and output, who can start
a run, and what Servo can reach on a runner.

The version of the action is the version of Servo that it installs. `v0` is the newest one. Until
Servo 1.0 a new version can break a workflow, so name one, such as `v0.28.0`, where that matters.

This repository is written by a workflow. The source, its tests, and the place for issues are in
[brandonburrus/servo](https://github.com/brandonburrus/servo/tree/main/action).
