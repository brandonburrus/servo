import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';

const read = (path) => readFile(new URL(`../src/${path}`, import.meta.url), 'utf8');

// A build succeeds without these rules, and the block then renders as loose text.
test('every part of the prompt block has styles', async () => {
  const [component, styles] = await Promise.all([read('components/Prompt.astro'), read('styles/global.css')]);
  const parts = new Set(component.match(/prompt-block[a-z-]*/g));
  assert.ok(parts.size >= 5);
  const unstyled = [...parts].filter((part) => !new RegExp(`^\\.${part} \\{`, 'm').test(styles));
  assert.deepEqual(unstyled, []);
});
