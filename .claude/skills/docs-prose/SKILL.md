---
name: docs-prose
description: Write, rewrite, or review Servo docs under docs/content/latest/ or apply docs/PROSE.md. Use for Docs guides, Reference pages, readability sweeps, information hierarchy edits, or checks for internal jargon, long paragraphs, and AI prose tells.
---

# Servo docs prose

Apply the profile in `docs/PROSE.md` to every page under `docs/content/latest/`. It is the source of truth for Servo-specific structure, the two registers, the internals boundary, the teaching arc, and conflict resolution.

`references/humanize/SKILL.md` and `references/humanize/references/ai-patterns.md` are vendored copies of the humanize skill and its catalog, so the pass works for anyone with the repository. Do not edit them here. If the original changes, copy it over again.

## Workflow

1. Classify the page as a Docs guide or a Reference manual. Read `docs/PROSE.md`.
2. Read the current page and its related pages. Note every factual claim, command, flag, default, limit, and file path so none is lost when content moves.
3. Run the structure pass. Check the reader outcome, opening, order, headings, paragraph lengths, examples, expected results, recap, Next links, and frontmatter `order`.
4. For Docs guides, run the teaching arc from `docs/PROSE.md`: orient the reader, build a mental model where needed, layer mechanics from familiar to new, use a realistic worked example with the why and expected result, name misconceptions, and add a concrete recap where it fits. Skip ceremony and skip any analogy that is not true to the product.
5. Move internals out of Docs. Keep reader-facing paths, commands, settings, and file names. Link to Reference or Understand when the explanation needs internals.
6. Run the curse-of-knowledge pass from `docs/PROSE.md` as its own check. Supply missing definitions, stakes, consequences, and examples only from real source material. Flag gaps instead of inventing details.
7. Run the humanize workflow from `references/humanize/SKILL.md`, loading the catalog at `references/humanize/references/ai-patterns.md`. Do not do a single pass: draft, self-audit, then final rewrite. Apply the cluster rule and preserve specific details and normal technical vocabulary.
8. If the page has a `<Video>`, compare the page with its note in `docs/videos/`. Tell the owner when the video no longer matches. Never replace or remake a video without their yes.
9. Run the final checks below before finishing.

## Final checks

Run the page checklist for the register and the final scan, all under "Checklists" in `docs/PROSE.md`. They are kept only there so the two files cannot disagree.
