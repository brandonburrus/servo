# Servo docs prose profile

This profile covers every page under `docs/content/latest/`. It defines two registers, a shared structure pass, the boundary between user-facing content and internals, and a final rewrite pass based on the humanize workflow.

The companion skill is `.claude/skills/docs-prose/SKILL.md`. It includes a vendored copy of the humanize skill under `.claude/skills/docs-prose/references/humanize/`.

## Two registers

| | Docs guide | Reference manual |
|---|---|---|
| Voice | Second person, present tense, direct | Neutral technical, no opinions |
| Opening | What the reader will do and why it matters | What the thing does, plus a synopsis or example |
| Order | Outcome first, then steps, example, result, and next links | Purpose, synopsis, options, behavior, errors, related pages |
| Headings | Sentence case, action or task focused | Sentence case, noun or command focused |
| Structure | Short paragraphs, numbered steps, concrete example, expected result | Tables and bullets for fields, flags, defaults, and limits |
| Closing | One to three Next links, plus a concrete recap on longer guides | Related pages |
| Internals | Never | Allowed when the page is about them |

Docs guides teach a task or a plain-language idea. Reference pages answer exact questions about commands, settings, protocol, and SDK behavior.

## Paragraph and structure rules

- Target 40 to 60 words per paragraph. Split anything over about 80 words, in both registers.
- One idea per paragraph. Start a new paragraph when the subject changes.
- Use sentence-case headings. A heading describes what the reader will find, not just a topic label.
- Do not write heading warm-ups or a paragraph that restates the heading.
- Show a minimal working example early. Put options, flags, and edge cases after the example.
- Do not narrate what the reader can already see: label names, placeholder hints, selection defaults, or where a visible element sits. Describe the action and its consequence instead.
- Use numbered steps for procedures, bullets for conditions and choices, and tables for fields, options, and comparisons.
- Define a term the first time it appears. Keep new subject-specific terms to one or two per paragraph.
- End every Docs page with one to three Next links that follow the learning path.
- Keep page titles in Title Case in frontmatter. Body headings use sentence case.
- Use US spelling: color, gray, labeled, canceled, behavior. Quote program output and identifiers as they are. `scripts/spelling.test.mjs` fails on British forms.
- Use `openai/gpt-6.2-sol` as the example model, unless the example is about another provider or a cheaper model.

## Internals boundary

Docs pages describe what the reader can do, see, configure, or observe. Reference and Understand pages can explain how pieces fit together.

Do not include these in Docs pages:

- Rust crates, traits, registries, loader order, or startup checks
- Event names, JSONL record layouts, or event log fields
- RPC or protocol mechanics
- Broker, keychain, or credential storage internals
- Source folders or module names

User-facing paths, commands, settings, and file names that the reader edits are allowed. When a Docs page needs an internal explanation, link to the matching Reference or Understand page instead of including it.

## Humanize rules

Apply the humanize skill in `.claude/skills/docs-prose/references/humanize/SKILL.md` and its catalog at `.claude/skills/docs-prose/references/humanize/references/ai-patterns.md`.

Hard rules:

- No em dashes or en dashes in the final prose.
- No emojis.
- No curly quotes.
- No mechanical boldface in running prose.
- Never invent facts, commands, limits, examples, or analogies. Use only behavior present in the code or existing docs.
- Apply the cluster rule. A single common word or normal grammar choice is not a tell.

Prose rules:

- Cut filler openers and signposting. Start at the first real sentence.
- Break binary contrasts such as "not X, it is Y." State Y directly.
- Use active voice with a named actor. Passive voice is fine when the actor is unknown or irrelevant.
- Replace vague importance claims with the concrete consequence.
- Put the reader in the room with "you" and a concrete situation.
- Vary sentence length. Use a short sentence to land a point.
- Preserve mixed feelings, asides, and specific details that already exist in the source.

## Teaching arc for Docs guides

Use selected techniques from the teach-through-writing skill without turning every page into a long lesson. Short task pages only need the parts that fit.

1. Orient the reader in the first two sentences. Say what the page helps them do, why it matters, and what prior knowledge is assumed. Assume general technical literacy and no subject-specific knowledge. Say what the page leaves out only when that prevents a wrong turn.
2. Build a mental model before mechanics on Understand pages and on any guide that introduces a new concept. Use plain language or a short analogy only when it is accurate to the product and needs no invented detail. Skip the analogy if it would stretch the facts.
3. Layer mechanics one concept at a time, from familiar to new. Do not use a term before the page or a prerequisite link defines it. Group order and Next links carry the progression between pages.
4. Use worked examples that build in complexity. Start with a minimal realistic example, add one variable per step, then show alternatives. Explain why a step is needed and what result to expect.
5. Name likely misconceptions and real failures in a short "If it does not work" or "A common assumption" section. Use concrete symptoms and fixes.
6. Close Understand pages and longer guides with a three to six item recap of concrete facts, commands, or choices. Quick task pages end with Next links only.
7. Keep the tone warm, direct, and professional. No exclamation points, no false hedging, and rhetorical questions only when a reader would genuinely ask them. Reference stays neutral.

## Resolving teaching against humanize

The teaching techniques and the humanize rules pull in different directions in a few places. Resolve them toward humanize.

| Teaching suggests | Humanize rule | How to write it |
|---|---|---|
| Signpost a transition between sections | Ban on signposting and heading warm-ups | Use a heading or a Next link instead of "Now that the mental model is in place" |
| Use an analogy or narrated example | Never invent specifics | Use only analogies and examples grounded in real behavior or existing docs |
| End with a reference summary | No celebratory wrap-up or boilerplate conclusion | Use a recap only when it restates concrete facts |
| Ask rhetorical questions | Reject question-first templates and formulaic contrasts | Ask a question only where a reader would genuinely pause, then answer it directly |

## Curse-of-knowledge pass

Run this pass separately from the phrasing scan. A passage can avoid every AI tell and still assume knowledge the reader does not have.

| Check | What to scan for | Why it is a gap |
|---|---|---|
| Undefined jargon | Domain terms and acronyms with no gloss, more than roughly two per paragraph | The writer reads them as plain words and the reader stops at each one |
| Missing "why this matters" | A feature stated with its stakes assumed | The reader cannot tell whether to care |
| Unanswered "so what" | A claim that never reaches a consequence the reader feels | Relevance stays in the writer's head |
| Abstraction with no instance | Abstract nouns carrying the meaning with no concrete example | The reader pictures nothing and cannot check the claim |
| Smart-outsider read | A passage a sharp non-specialist could not follow on one read | The expert's skipped steps stay invisible |

When a check fires, supply the missing term, stake, consequence, or example from real source material. If no real detail exists, leave the sentence general or flag the gap instead of inventing one.

## Checklists

### Docs page

- [ ] The first two sentences say what the reader will do and why it matters.
- [ ] The page opens with the outcome or a minimal working example, not a history lesson.
- [ ] Headings are sentence case and describe what the reader will find.
- [ ] No paragraph is over about 80 words.
- [ ] Steps use numbers; conditions and choices use bullets; fields and comparisons use tables.
- [ ] A realistic example shows the why and the expected result.
- [ ] Terms are defined before use.
- [ ] Likely misconceptions or failures have concrete symptoms and fixes.
- [ ] No Rust, event log, protocol, broker, or source folder internals appear.
- [ ] No sentence narrates a visible label, placeholder, selection default, or status message the reader can already see.
- [ ] Longer pages and Understand pages end with a concrete recap.
- [ ] One to three Next links follow the learning path.
- [ ] The page is in its tab and group in `DOC_TABS` (`src/lib/versioning.ts`), where a reader would look for it, and frontmatter `order` agrees with that place.

### Reference page

- [ ] The page opens with a one-sentence purpose.
- [ ] A synopsis, signature, or minimal example follows.
- [ ] Options, fields, or behavior sit in short sections with tables or bullets.
- [ ] Errors, exit codes, limits, and edge cases appear where relevant.
- [ ] Every paragraph is under about 80 words.
- [ ] Code samples, defaults, constraints, and limits are preserved exactly.
- [ ] Related pages link to the pages a reader needs next.

### Final scan

- [ ] No em dashes or en dashes.
- [ ] No emojis.
- [ ] No curly quotes.
- [ ] No mechanical boldface in running prose.
- [ ] No binary contrast, filler opener, stock signposting, vague importance claim, or celebratory wrap-up.
- [ ] No invented facts, commands, limits, examples, or analogies.
- [ ] No internal terms in Docs pages other than reader-facing paths and settings.
- [ ] Every link resolves and every moved fact still exists somewhere in the docs.
- [ ] Frontmatter title, description, and order match the page and its group.
