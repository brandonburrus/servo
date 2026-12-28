import assert from 'node:assert/strict';
import { globSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const DOCS_ROOT = fileURLToPath(new URL('..', import.meta.url));

// `cancelled` and `cancelling` are left out: Servo prints and stores them.
const BRITISH =
  /\b(?:\w*colour\w*|\w*behaviour\w*|greys?|greyed|labell(?:ed|ing)|modell(?:ed|ing)|favourites?|honour\w*|centred?|catalogues?|whilst|artefacts?|(?:recogn|organ|custom|initial|summar|normal|serial|author|optim|minim|maxim|synchron|canonical)is(?:e|es|ed|ing|ation))\b/gi;

/** British spellings in a page's words, not in its code. */
function britishWords(markdown) {
  const prose = markdown.replace(/^```.*?^```/gms, '').replace(/`[^`]*`/g, '').replace(/\]\([^)]*\)/g, ']');
  return prose.match(BRITISH) ?? [];
}

test('British spellings are found in words and not in code', () => {
  assert.deepEqual(britishWords('A colour, a Behaviour, and it recognises.'), ['colour', 'Behaviour', 'recognises']);
  assert.deepEqual(britishWords('A color.\n\n```sh\necho colour\n```\n\nUse `grey` or [this](/docs/#colour).'), []);
  assert.deepEqual(britishWords('Promise, precise, exercise, otherwise.'), []);
});

test('the current docs use US spelling', () => {
  const pages = globSync('content/{latest,changelog}/**/*.{md,mdx}', { cwd: DOCS_ROOT });
  assert.ok(pages.length > 100);
  const found = pages.flatMap((page) =>
    britishWords(readFileSync(`${DOCS_ROOT}/${page}`, 'utf8')).map((word) => `${page}: ${word}`),
  );
  assert.deepEqual(found, []);
});
