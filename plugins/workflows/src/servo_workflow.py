"""Decide what a dynamic group of a Servo workflow does next.

Servo runs the script that a step names under `next` when the group starts and each time one of
its steps ends. It writes how the group stands to standard input and reads the answer from
standard output. This module does both:

    from servo_workflow import run

    best = run.lowest("Experiment", by="score", count=3)
    if run.steps_left == 0:
        run.finish(commit=best[0].commit)
    else:
        run.keep_running("Experiment", 8, each=[{"start_from": step.commit} for step in best])

Servo carries this file and puts it where a script finds it, so there is nothing to install.
"""

import atexit
import json
import os
import sys

__all__ = ["run"]


class WorkflowError(Exception):
    """A script asked for something that the group does not have."""


def _names(names):
    return ", ".join(sorted(names)) or "none"


class Values:
    """Values by name, as attributes: `step.score`."""

    def __init__(self, what, values):
        self.__dict__["_what"] = what
        self.__dict__["_values"] = values

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        try:
            return self._values[name]
        except KeyError:
            raise WorkflowError(
                "%s has no `%s`; there is %s" % (self._what, name, _names(self._values))
            ) from None

    def __setattr__(self, name, value):
        raise WorkflowError("%s cannot be changed" % self._what)

    __getitem__ = __getattr__

    def __contains__(self, name):
        return name in self._values

    def get(self, name, default=None):
        """The value of `name`, or `default` when there is none."""
        return self._values.get(name, default)

    def __repr__(self):
        return "%s(%s)" % (
            self._what,
            ", ".join("%s=%r" % value for value in self._values.items()),
        )


class Run:
    """How the group stands, and what it does next."""

    def __init__(self, state, answer_to):
        self._state = state
        self._answer_to = answer_to
        self._added = []
        self._finish = None
        self.inputs = Values("run.inputs", state["inputs"])

    @property
    def steps_left(self):
        """How many steps the group may still start."""
        return self._state["steps_left"] - len(self._added)

    def done(self, step):
        """The steps that finished, with their inputs and results as attributes."""
        return self._steps("finished", step)

    def running(self, step):
        """The steps that work now, with their inputs."""
        return self._steps("running", step)

    def failed(self, step):
        """The steps that failed, with their inputs."""
        return self._steps("failed", step)

    def skipped(self, step):
        """The steps whose `if` did not hold, with their inputs."""
        return self._steps("skipped", step)

    def lowest(self, step, by, count=1):
        """Up to `count` finished steps with the lowest value of `by`, the lowest first."""
        return self._ordered(step, by, count, False)

    def highest(self, step, by, count=1):
        """Up to `count` finished steps with the highest value of `by`, the highest first."""
        return self._ordered(step, by, count, True)

    def start(self, step, **inputs):
        """Start one step with these inputs."""
        self._known(step)
        if self._finish is not None:
            raise WorkflowError("run.start and run.finish cannot be in one answer")
        if self.steps_left <= 0:
            raise WorkflowError("no steps are left; look at run.steps_left before run.start")
        self._added.append({"step": step, "inputs": inputs})

    def keep_running(self, step, count, each=None):
        """Start as many steps as it takes to have `count` of them running.

        `each` is a list of inputs that it goes through in turn, over all calls.
        """
        self._known(step)
        if each is not None:
            each = list(each)
            if not each:
                raise WorkflowError("`each` has no inputs in it")
        begun = sum(
            1
            for state in ("finished", "running", "failed", "skipped")
            for one in self._state[state]
            if one["step"] == step
        )
        ours = sum(1 for one in self._added if one["step"] == step)
        missing = count - len(self.running(step)) - ours
        for number in range(min(missing, self.steps_left)):
            inputs = each[(begun + ours + number) % len(each)] if each else {}
            self.start(step, **inputs)

    def finish(self, **outputs):
        """End the group with these results."""
        if self._added:
            raise WorkflowError("run.start and run.finish cannot be in one answer")
        self._finish = outputs

    def _known(self, step):
        if step not in self._state["steps"]:
            raise WorkflowError(
                "the group has no step `%s`; there is %s" % (step, _names(self._state["steps"]))
            )

    def _steps(self, state, step):
        self._known(step)
        return [
            Values(step, dict(one["inputs"], **one.get("outputs", {})))
            for one in self._state[state]
            if one["step"] == step
        ]

    def _ordered(self, step, by, count, reverse):
        steps = [one for one in self.done(step) if one.get(by) is not None]
        return sorted(steps, key=lambda one: one[by], reverse=reverse)[:count]

    def _answer(self):
        if self._finish is not None:
            answer = {"finish": self._finish}
        else:
            answer = {"add": self._added}
        self._answer_to.write(json.dumps(answer) + "\n")
        self._answer_to.flush()


def _begin():
    # The answer has standard output for itself, so what the script or a program that it starts
    # prints goes to standard error.
    answer_to = os.fdopen(os.dup(1), "w", encoding="utf-8")
    os.set_inheritable(answer_to.fileno(), False)
    sys.stdout.flush()
    os.dup2(2, 1)
    begun = Run(json.loads(sys.stdin.buffer.read().decode("utf-8")), answer_to)

    # An exit code other than 0 fails the group, whatever was answered.
    atexit.register(begun._answer)
    return begun


if sys.stdin is None or sys.stdin.isatty():
    raise SystemExit("servo_workflow is for scripts that Servo runs for a workflow's `next`")

run = _begin()
