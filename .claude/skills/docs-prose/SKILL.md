---
name: docs-prose
description: Write, rewrite, or review Servo docs under docs/content/latest/ or apply docs/PROSE.md. Use for Docs guides, Reference pages, readability sweeps, information hierarchy edits, or checks for internal jargon, long paragraphs, and AI prose tells.
---

# Servo docs prose

Apply the profile in `docs/PROSE.md` to every page under `docs/content/latest/`. It is the source of truth for Servo-specific structure, the two registers, the internals boundary, the teaching arc, and conflict resolution.

`references/humanize/SKILL.md` and `references/humanize/references/ai-patterns.md` are verbatim copies of the humanize skill and its catalog. Keep them unchanged. If the original skill changes, refresh the copies from the installed skill directory.

## Workflow

1. Classify the page as a Docs guide or a Reference manual. Read `docs/PROSE.md`.
2. Read the current page and its related pages. Note every factual claim, command, flag, default, limit, and file path so none is lost when content moves.
3. Run the structure pass. Check the reader outcome, opening, order, headings, paragraph lengths, examples, expected results, recap, Next links, and frontmatter `order`.
4. For Docs guides, run the teaching arc from `docs/PROSE.md`: orient the reader, build a mental model where needed, layer mechanics from familiar to new, use a realistic worked example with the why and expected result, name misconceptions, and add a concrete recap where it fits. Skip ceremony and skip any analogy that is not true to the product.
5. Move internals out of Docs. Keep reader-facing paths, commands, settings, and file names. Link to Reference or Understand when the explanation needs internals.
6. Run the curse-of-knowledge pass from `docs/PROSE.md` as its own check. Supply missing definitions, stakes, consequences, and examples only from real source material. Flag gaps instead of inventing details.
7. Run the humanize workflow from `references/humanize/SKILL.md`, loading the catalog at `references/humanize/references/ai-patterns.md`. Do not do a single pass: draft, self-audit, then final rewrite. Apply the cluster rule and preserve specific details and normal technical vocabulary.
8. Run the final checks below before finishing.

## Final checks

- No em dashes or en dashes.
- No emojis.
- No curly quotes.
- No mechanical boldface in running prose.
- No binary contrasts, filler openers, stock signposting, vague importance claims, or celebratory wrap-ups.
- No internal terms in Docs pages, including Rust crates, traits, registries, event names, JSONL layouts, protocol mechanics, broker internals, and source folders.
- No invented facts, commands, limits, examples, or analogies.
- No prose narrates visible labels, placeholders, selection defaults, or status text; describe the action and its consequence instead.
- All links resolve, including Next links and Related pages.
- Frontmatter `title`, `description`, and `order` match the page and its group.
- Every paragraph stays under about 80 words.
- Every Docs page ends with Next links or a concrete recap.
- Every Reference page opens with purpose plus a synopsis, signature, or minimal example.
