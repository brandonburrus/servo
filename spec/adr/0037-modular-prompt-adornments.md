---
type: Architecture Decision Record
title: "ADR-0037: Modular prompt adornments, with the session clock always last"
description: The SDK exposes a pure prompt-adornment contract in four slots around the prompt field, the terminal renders plugin and built-in adornments by order with the session clock visually last, and background job state is the first built-in adornment.
tags: [spec, adr, plugins, sdk, tui]
status: stable
generated: { by: "copilot-cli/1.0.126-4", at: "2026-12-21T05:28:56Z" }
---

# ADR-0037: Modular prompt adornments, with the session clock always last

**Status**: Accepted, builds on [ADR-0036](0036-session-owned-background-jobs.md)
**Date**: 2026-12-21
**Deciders**: @brandonburrus

## Context

Background jobs (`F33`, [ADR-0036](0036-session-owned-background-jobs.md)) need a live
indicator in the terminal while at least one job runs, including while the session is idle,
showing a spinner and how many jobs are running. The terminal already owns the prompt
input, its activity readout, and the total session work clock at the right edge.

Drawing a background-job indicator directly into the prompt readout would make one
feature reach into the TUI's rendering code and leave no room for other plugins to place
status or context on the prompt. The session total clock must also stay the last thing on
the readout line; an indicator placed after it would break that visual contract and could
push the clock off a narrow terminal before itself. The TUI is a plugin, so prompt
adornment support cannot live in core or require a frontend type.

## Decision

The SDK gains a **prompt-adornment contract**. A plugin registers an
`Arc<dyn PromptAdornment>` through `Registry::prompt_adornment`. An adornment declares:

- `id`: the contribution id shown in plugin listings;
- `slot`: one of four `PromptAdornmentSlot` values — `AboveLeft`, `AboveRight`,
  `BelowLeft`, and `BelowRight`;
- `order`: `i32`, default `0`, ordering adornments within a slot;
- `render(&PromptAdornmentEnv) -> Option<Vec<PromptAdornmentSpan>>`, a pure function of
  the per-frame environment: session `cwd`, `model`, `effort`, whether the model turn is
  `busy`, `turn_ms`, `background_jobs` count, and an animation `tick`.

A `PromptAdornmentSpan` carries `text` and a palette `Role`. Rendering the same
environment must produce the same spans and draw nothing by returning `None` or an empty
list; spans may not rely on hidden per-frame state. Core propagates the registered
adornments the same way it propagates slash commands: `Frontend::install_prompt_adornments`
installs the initial set once before `run`, `ReloadReport::prompt_adornments` carries the
rebuilt set for `/reload`, and `SessionManager::prompt_adornments` returns a session's set
for a frontend switching sessions. `FrontendServices::replace_prompt_adornments` replaces
a frontend's set on both paths and defaults to a no-op; `SessionManager::prompt_adornments`
defaults to `None`, leaving the frontend's set unchanged. Plugin listings expose each
adornment's `id`, `slot`, and `order` in table and JSON form.

The terminal renders every slot around the prompt field. Within one slot, lower `order`
draws first, to the left of higher orders, and ties keep registration order. Each
adornment's spans draw contiguously as one piece, with at least one cell between separate
pieces; left slots align to the left edge and right slots align to the right edge.
Control characters in span text flatten to spaces. `above-left` follows the activity
readout, `above-right` sits before the total session clock so the clock is always visually
last at the right edge, and `below-left` and `below-right` occupy the reserved blank row
under the prompt field, hidden while `/keybinds` is open.

The TUI owns the built-in `BackgroundJobs` adornment: id `background-jobs`, slot
`AboveRight`, order `0`. While `background_jobs > 0` it draws an accent wedge spinner and
dim `Background Job(s): N`, so it is visible with the spinner turning while the session is
idle and absent at zero jobs. The TUI merges built-in adornments before plugin adornments
regardless of whether the jobs plugin is loaded.

On a terminal too narrow for the whole readout, shedding preserves the field's left edge:
the non-durable session clock sheds first, then whole right-edge pieces from the front,
then trailing left-edge pieces while more than one remains. The final left piece clips to
the available cells rather than vanishing.

When a session is idle with background jobs running, `Esc` opens a centered confirmation
box asking `Stop background jobs?`. The modal consumes keys and pastes; `Enter`
force-stops every running job, `Esc`, `Ctrl+C`, or any other key cancels without stopping
them, and it closes on its own when no job is running.

## Alternatives Considered

### Hard-code the background-job indicator in the prompt readout
- **Pros**: no SDK contract or registry entry.
- **Cons**: every future status badge edits the TUI's private layout, plugins cannot add
  prompt chrome, and the indicator has no ordering relationship to other contributions.
- **Why rejected**: prompt chrome is a plugin-facing contribution surface; one modular
  contract covers jobs and later plugins.

### Put the indicator to the right of the session clock
- **Pros**: the newest piece sits at the outer edge.
- **Cons**: the session total time stops being visually last; narrow-terminal shedding can
  drop the clock before the background indicator.
- **Why rejected**: the total work clock is the stable right-edge anchor, so adornments
  sit before it and the clock sheds first.

### Keep background-job state in the jobs plugin's own frontend hook
- **Pros**: TUI stays unaware of jobs.
- **Cons**: the jobs plugin is not a frontend and must not own prompt rendering; core
  would need frontend-aware knowledge to show it without the plugin; idle spinner
  visibility still depends on the TUI loop.
- **Why rejected**: the TUI is the frontend that owns prompt rendering, and the built-in
  indicator is guaranteed whether or not the jobs plugin loads.

### Refuse duplicate prompt-adornment ids when the set is frozen
- **Pros**: listing ids are unique.
- **Cons**: rendering and lookup never key by id, ordering is already explicit by slot,
  order, and registration, and two plugins may reasonably choose the same local label.
- **Why rejected**: an adornment id labels a contribution in listings; it is not a
  cross-plugin lookup key.

## Consequences

- **Easier**: plugins gain a frontend-agnostic way to render live status around the prompt
  with explicit slots and order. The background-job indicator uses the same path it
  exposes to plugins, and the session clock retains its last position and shedding
  priority.
- **Harder**: the SDK adds contribution, listing, reload, and session-switch plumbing for
  prompt adornments in core and CLI. Existing frontends may ignore the set, and TUI
  layout must budget rows and cells across all four slots.
- **Compatibility**: `Frontend::install_prompt_adornments`,
  `FrontendServices::replace_prompt_adornments`, and `SessionManager::prompt_adornments`
  have no-op or `None` defaults, so existing frontends and session handles compile
  unchanged; additional contribution metadata appears in plugin listings.
- **Follow-ups**: mouse interaction, multi-line adornments, and adornment-click actions
  remain out of scope.

## Revisit When

- An adornment needs more than one line, alignment inside a slot, or pointer interaction.
- Another frontend needs a different slot model or cannot render adornments at all.
- Prompt-adornment ids need uniqueness for an external consumer such as configuration
  overrides.

## Related

[Tech spec: Plugin system](../tech/plugin-system.md) · [Tech spec: Surfaces](../tech/surfaces.md) ·
[Design](../DESIGN.md) · [ADR-0036](0036-session-owned-background-jobs.md)
