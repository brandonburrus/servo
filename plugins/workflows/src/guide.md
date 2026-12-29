# How to write a workflow

A workflow is a folder with a `WORKFLOW.md`. Each heading in the file is a step, the list
right under it holds the step's settings, and the text below that is what an agent is told.
Headings below a heading make a group.

Write a new one in the temporary folder of this session, `$TMPDIR/<name>/WORKFLOW.md`. Check it
with `workflow check $TMPDIR/<name>`, and run it with `workflow start $TMPDIR/<name>`.

```markdown
---
name: evaluate-optimize
description: Improve a file until it scores high enough
inputs:
  file (file): The file to improve
  score (number, default 8): The score to reach, from 1 to 10
limits: { cost: 10 }
---

# Improve
- repeat: up to 5 times, until Evaluate.score >= {{score}}

## Evaluate
- read only
- outputs: score (number), findings (list)

Score {{file}} from 1 to 10 and list what to fix.

## Optimize

Fix these problems in {{file}}: {{Evaluate.findings}}

# Test
- run: cargo test
```

## Front matter

- `name`: the name of the folder. Lowercase letters, digits, and `-`, up to 32.
- `description`: what it does, in one line.
- `inputs`: what a run is given, one line each: `name (type): what it is`. After the type,
  `optional` or `default <value>` lets it be left out.
- `limits`: what the run may use: `cost` in US dollars, `tokens`, `requests`, `time` as `2h`.
- `uses`: agent definitions and skills from outside the folder: `{ agents: [a], skills: [b] }`.

Types: `text`, `file`, `number`, `yes/no`, `one of bug, feature`, `list`, and
`list of title, risk (one of low, high)`, whose entries have fields. `file` is only for inputs.

## Kinds of step

- An agent, unless something else is said. It gives its `outputs`, or without any its last
  message as `answer`.
- A command: `run: npm test`. It gives `passed`, `output`, and `lines`, the lines that it
  printed. It exits with an error code, and the step has failed, unless something reads `passed`.
  With `outputs`, it prints one JSON object with a value for each.
- A question to the user: `ask: go ahead, change it` with 2 to 20 choices, and the question as its
  text, which can have values in it. It gives `answer`, one of the choices, and `comment`, what the
  user typed beside it. Its only other setting is `if`. The steps after it wait for the answer.
- A group: headings below it. It gives the results of its steps.

## Settings

- `outputs: score (number), findings (list)`: the results of the step.
- `agent: reviewer`, `model: provider/model`, `effort: high`, `skills: a, b`, `read only`: how
  its agent is set up.
- `for each: task in Plan.tasks`: once for each entry, all at the same time. `{{task}}` is the
  entry, and `{{task.title}}` one of its fields. A list can be written out: `angle in security, speed`.
- `repeat: 3 times`, `repeat: 3 times, in parallel`, or on a group
  `repeat: up to 5 times, until Evaluate.score >= 8`. A loop whose rounds run out has failed.
  `, 2 times in a row` at the end asks for the condition to hold in that many rounds.
  A step has `for each` or `repeat`. For both, put one of them on a group around it.
- `at once: 4`: how many entries work together.
- `steps: in parallel`: the steps directly in a group start together.
- `if: Sort.kind = bug`: skip the step unless this holds.
- `keep if: most of Judge.real = yes`, with `for each`: the step gives only the entries for which
  it holds. `{{Verify.kept}}` is the list of them.
- `stop when: any of Test.passed = yes`: end a group early.
- `retry: 2`, `2 or stop`, `2 or skip`, or `0 or skip`: what happens when it fails. Without it,
  the run waits for you to repair it.
- `time limit: 10 minutes`: stop it after that.

## Values

`{{file}}` is an input and `{{Evaluate.findings}}` a result. In a loop a result is the latest
one, and `{{all Search.found}}` is every round so far. From outside a `for each`, a result is
the list of all entries.

In a command, a value has to be an argument by itself and stands without quotes, because Servo
quotes it: `run: npm test -- {{file}}`.

## Conditions

`=`, `!=`, `<`, `<=`, `>`, and `>=` compare a result with a word, a number, or an input. Join
several with `and` or with `or`, never both. A result with many entries needs `any of`, `all of`,
`none of`, `most of`, or `at least 2 of`. `Build.failed = yes` asks whether a step with
`retry: 0 or skip` failed.

## Other files

- `scripts/check.py` is run by `run: check.py --fast`, with `python3`.
- `agents/<name>.md` and `skills/<name>/SKILL.md` are only for this workflow.
- A link to a file in `references/` or `assets/`, as `[the rules](references/rules.md)`, becomes its
  path in the task.
