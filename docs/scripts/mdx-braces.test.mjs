import assert from 'node:assert/strict';
import { globSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const DOCS_ROOT = fileURLToPath(new URL('..', import.meta.url));

/** Brace lists that MDX would run as code, which shows only the last name of each. */
function runLists(mdx) {
  return mdx.replace(/^```.*?^```/gms, '').match(/(?<![=`])\{`[\w?.]+`(?:,\s*`[\w?.]+`)*\}/g) ?? [];
}

test('a list of names in braces is found unless it is code or a prop', () => {
  assert.deepEqual(runLists('A {`plugin`, `reason`}.'), ['{`plugin`, `reason`}']);
  assert.deepEqual(runLists('A `{plugin, reason}`.\n\n```js\nf({`a`})\n```\n'), []);
  assert.deepEqual(runLists('<Terminal code={`servo run`} />'), []);
});

test('no current page has a brace list that MDX would run', () => {
  const pages = globSync('content/latest/**/*.mdx', { cwd: DOCS_ROOT });
  assert.ok(pages.length > 100);
  const found = pages.flatMap((page) =>
    runLists(readFileSync(`${DOCS_ROOT}/${page}`, 'utf8')).map((list) => `${page}: ${list}`),
  );
  assert.deepEqual(found, []);
});
