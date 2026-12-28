import assert from 'node:assert/strict';
import test from 'node:test';
import { parseLastModified } from '../src/lib/last-modified.ts';

test('each route takes the date of the newest commit that changed its page', () => {
  const dates = parseLastModified(
    [
      '>2026-12-20T10:00:00Z', '', 'content/latest/start/install.mdx', 'content/changelog/0-2-0.md',
      '>2026-12-18T10:00:00Z', '', 'content/latest/start/install.mdx', 'content/latest/reference/commands/run.mdx',
      'content/changelog/0-1-0.md', 'content/changelog/0-1-0-rc-1.md', 'src/pages/index.astro', '',
    ].join('\n'),
  );
  assert.deepEqual([...dates], [
    ['/docs/install/', '2026-12-20T10:00:00Z'],
    ['/changelog/', '2026-12-20T10:00:00Z'],
    ['/changelog/0.2.0/', '2026-12-20T10:00:00Z'],
    ['/reference/commands/run/', '2026-12-18T10:00:00Z'],
    ['/changelog/0.1.0/', '2026-12-18T10:00:00Z'],
    ['/changelog/0.1.0-rc.1/', '2026-12-18T10:00:00Z'],
    ['/', '2026-12-18T10:00:00Z'],
  ]);
});

test('files that are not pages are skipped', () => {
  assert.deepEqual([...parseLastModified('>2026-12-20T10:00:00Z\n\ncontent/latest/use/shot.png\n')], []);
});

test('an empty log has no dates', () => {
  assert.equal(parseLastModified('').size, 0);
});
