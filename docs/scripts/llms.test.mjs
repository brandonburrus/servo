import assert from 'node:assert/strict';
import test from 'node:test';
import { llmsIndexes, llmsPart, llmsRoot } from '../src/lib/llms.ts';

const site = new URL('https://getservo.dev');
const page = (slug, extra = {}) => ({ slug, title: slug, description: `About ${slug}.`, area: 'start', order: 1, href: `/${slug}/`, ...extra });
const guides = [
  { area: 'start', label: 'Getting Started', items: [page('docs/install')] },
  { area: 'guides', label: 'Bigger Tasks', items: [page('docs/use/agents')] },
  { area: 'guides', label: 'Memory', items: [page('docs/use/memory')] },
];
const reference = [{
  area: 'reference',
  label: 'Reference',
  items: [
    page('reference/commands', {
      title: 'CLI Commands',
      children: [page('reference/commands/run'), page('api', { external: true })],
    }),
    page('reference/session-files'),
  ],
}];

test('llms.txt lists the parts of the manual and not their pages', () => {
  const root = llmsRoot(llmsIndexes(guides, reference), '1.2.3', site);
  assert.deepEqual([...root.matchAll(/\]\((.*?)\)/g)].map((link) => link[1]), [
    'https://getservo.dev/llms/get-started.txt',
    'https://getservo.dev/llms/guides.txt',
    'https://getservo.dev/llms/commands.txt',
    'https://getservo.dev/reference/session-files.md',
  ]);
  assert.match(root, /^# Servo\n\n> The manual for Servo 1\.2\.3/);
});

test('the index of a part lists its pages under their groups', () => {
  const { indexes } = llmsIndexes(guides, reference);
  const [start, tab, commands] = indexes.map((index) => llmsPart(index, '1.2.3', site));
  assert.match(tab, /## Bigger Tasks\n\n- \[docs\/use\/agents\]\(https:\/\/getservo\.dev\/docs\/use\/agents\.md\): About docs\/use\/agents\.\n\n## Memory\n/);
  assert.doesNotMatch(start, /^## /m, 'one group needs no heading');
  assert.match(commands, /reference\/commands\.md.*\n.*reference\/commands\/run\.md/);
  assert.doesNotMatch(commands, /api/, 'a page on another site is left out');
});

test('two parts cannot share an index', () => {
  const clash = [{ ...reference[0], items: [page('reference/guides', { children: [page('reference/guides/a')] })] }];
  assert.throws(() => llmsIndexes(guides, clash), /llms\/guides\.txt/);
});
