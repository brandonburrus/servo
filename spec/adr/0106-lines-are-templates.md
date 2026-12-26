---
type: Architecture Decision Record
title: "ADR-0106: The title line and the status line are made of templates"
description: Config arranges both lines as lists of small templates with named values, or hands them to a program that reads environment variables.
tags: [spec, adr, tui, config]
status: stable
generated: { by: "claude-code/1.0", at: "2026-12-26T00:00:00Z" }
---

# ADR-0106: The title line and the status line are made of templates

**Status**: Accepted
**Date**: 2026-12-26
**Deciders**: @brandonburrus
**Builds on**: [ADR-0011](0011-config-shape-and-trust.md) · [ADR-0040](0040-user-hooks-and-mcp-elicitation.md)

## Context

The first and the last row of the terminal are to be arranged by config. An earlier design, approved and not built, made each
a list of component names such as `context`, and gave a program a JSON object on its input.

A name fixes the words around a value as well as the value. `Manual permissions` or `24% context` could only be reworded by a
new component or an option for each one, and the owner wanted exactly that kind of change to be simple.

## Decision

**An entry is a template**: text with values in braces, such as `{context.percent} context`. It has values, text, and a color for
a value, and nothing else: no conditions, no formats, no nesting. A template whose values are all empty is not drawn, which
is the one condition that the lines need.

**What a template cannot say, a program does.** It reads the same values from environment variables that start with
`SERVO_LINE_` and prints the line. Only user config names a program.

**Every template is checked when config is read**, so a misspelled value is an error with a hint and never an empty place.

## Alternatives Considered

### Named components
- **Pros**: nothing to parse, and each can lay itself out.
- **Why rejected**: each wording needs its own component or option. The owner chose templates.

### A template language with conditions and filters
- **Pros**: fewer programs.
- **Why rejected**: a second language to learn and to keep, for what a five-line script does.

### JSON on a program's input
- **Pros**: nested values and explicit nulls.
- **Why rejected**: a shell script needs a parser for it. The owner chose variables.

## Consequences

- A value's name is a contract, in templates and in the variables. New ones are additions.
- An unknown value and an empty one look alike to a program: both are an empty string.
- Values cannot hold structure, so a list, such as the running jobs by name, would need another way.

## Related

- [Title line and status line](../tech/title-and-status-rows.md) · `F155`
