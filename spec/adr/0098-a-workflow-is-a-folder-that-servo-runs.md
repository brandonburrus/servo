---
type: Architecture Decision Record
title: "ADR-0098: A workflow is a folder that Servo runs, and its steps are agents of the session"
description: A Markdown file says which agents, commands, and questions run and in what order, Servo carries it out, scripts can only add steps the file defines, and a trusted project's workflows are trusted by name.
tags: [spec, adr, plugins, agents, security]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-25T00:00:00Z" }
---

# ADR-0098: A workflow is a folder that Servo runs, and its steps are agents of the session

**Status**: Accepted
**Date**: 2026-12-25
**Deciders**: @brandonburrus
**Builds on**: [ADR-0056](0056-subagents-are-background-jobs.md) · [ADR-0131](0131-skills-are-trusted-by-name.md)
**Amends**: [ADR-0043](0043-content-bound-trust-and-host-enforced-narrowing.md) · [ADR-0054](0054-command-permissions.md)

## Context

A session can start agents, wait for them, and read their answers. Work with a known shape, such as an evaluator and an
optimizer that take turns or a search over many experiments, needs a model to carry out that shape by hand each time. It
forgets a round, stops early, or spends its context on bookkeeping, and nobody can see the plan or change it.

The owner wants one form that a person and a model both write and read, that people who do not program can follow, that is
visible and can be changed while it runs, and that can be saved and used again.

## Decision

**A workflow is a folder with a `WORKFLOW.md`**, in the shape of an Agent Skill. A heading names a step, the list under it holds its
settings, and the text below is what the agent is told.

**Servo carries it out, not a model.** The order, the conditions, and the limits are exact. A model judges only where a step
asks one to, and then hands back a typed result.

**A step that needs a model is an agent of the session that started the run.** It has the same queue, limits, permissions,
worktrees, and log as any other agent, so there is no second loop and no second scheduler for models.

**Only the owner and that session change a run.** A step hands back results and can do nothing else to the plan. The commands of a
workflow get no access to the session, because a step can write the code that they run.

**A session runs one workflow at a time**, until it has finished, failed, or been stopped. Two at once are one workflow that uses both.

**The model starts a workflow only with the owner's yes**, in every permission mode, until an `allow` entry in the user's config turns that off.
ADR-0054 lets a command that no entry names run in the mode `all`. This is the first that asks by itself, because one line can start hours of
paid work. It uses the permission rules and no setting of its own, so a project cannot turn it off and one workflow can be allowed alone.

**Workflows can be nested and never go in a circle.** One that leads back to itself is refused before anything runs. The rule
holds by itself, whatever the limit on levels is.

**A group can ask a command what to run next.** The command reads the state as JSON and answers with steps to add, which the
Markdown has to define. Tasks, models, and permissions are therefore always in the file that people read.

**A project's workflows are trusted by name**, as [its skills](0131-skills-are-trusted-by-name.md) are. Servo runs their scripts by itself, so a project has to be
trusted, and a name that is new there asks once. Changing a trusted one does not ask, because the owner tunes a workflow by editing it.

**While a run is going, each message of the owner brings the session its state**, in names, numbers, and states only. The session can then answer about the
run without a request of its own for it.

## Alternatives Considered

### A script that starts the agents
- **Pros**: any control flow, in a language that models write well.
- **Why rejected**: the plan cannot be seen before it runs or changed while it does, a restart loses the script's place, and it
  can only be read by people who program. Keeping scripts for the choice of the next step has their use without these costs.

### YAML, or a graph language such as DOT
- **Pros**: tools exist, and it needs no parser of its own.
- **Why rejected**: a workflow is mostly instructions to agents, which are long text. Both make that the hardest part to write and read.

### A Markdown file that a model carries out
- **Pros**: nothing to build but a prompt.
- **Why rejected**: loops, limits, and conditions would hold only as far as the model remembers them.

### Several runs in one session
- **Pros**: a second task need not wait for the first.
- **Why rejected**: one coordinator would repair and change several plans at once, and every command would have to name its run. One
  workflow can run two others together, and another session can run its own.

### Two agents that talk while both work
- **Why rejected**: neither could be run again or checked by itself. An exchange in rounds has the same use.

## Consequences

- **Easier**: a run can be shown as a graph, repaired in one place, and gone on with after a restart.
- **Easier**: a hostile text that reaches a step can spoil that step's result and not the plan.
- **Harder**: a plugin needs to hold work that outlives a command, which the SDK does not offer.
- **Harder**: Servo owns a small language, so each setting is a contract. A new one is added when a real workflow cannot be written without it.
- **Risk**: a pull can change the scripts of a trusted workflow without a question. The sandbox and the owner's rules hold what they do.

## Related

[Workflows](../tech/workflows.md) · [Subagents](../tech/subagents.md) · [Automations](../tech/automations.md)
