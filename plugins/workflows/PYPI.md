# servo-workflow

The Python helper for workflow scripts of [Servo](https://getservo.dev/), a coding agent for the
terminal.

A script that a workflow names under `next` decides what a group of steps does next. This module gives
it how the group stands, and writes its answer:

```python
from servo_workflow import run

best = run.lowest("Experiment", by="score", count=3)
if run.steps_left == 0:
    run.finish(commit=best[0].commit)
else:
    starts = [step.commit for step in best] or [run.inputs.start]
    run.keep_running("Experiment", 8, each=[{"start_from": commit} for commit in starts])
```

Servo carries the module itself, and a run always uses that copy. Install the package where you write
the script, so that your editor can complete it and you can try it by hand:

```sh
pip install servo-workflow
```

## Try a script

A script reads the state of its group as JSON from standard input. Give it one to see its answer:

```sh
echo '{
  "inputs": {"start": "main"},
  "steps_left": 20,
  "steps": ["Experiment"],
  "finished": [
    {"step": "Experiment", "inputs": {"start_from": "main"}, "outputs": {"score": 4, "commit": "91b0e2d"}}
  ],
  "running": [], "failed": [], "skipped": []
}' | python3 next.py
```

The package has the version of the Servo that carries the same module. The
[reference](https://getservo.dev/reference/built-in-plugins/workflows/) lists everything it can do.
