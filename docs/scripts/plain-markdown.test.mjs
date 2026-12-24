import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { plainPage } from '../src/lib/plain-markdown.ts';

const at = (path) => fileURLToPath(new URL(path, import.meta.url));
const read = (path) => readFileSync(path, 'utf8');

/** A page's frontmatter as far as these tests need it, and its body. */
function parse(source) {
  const [, head, body] = /^---\n([\s\S]*?)\n---\n([\s\S]*)$/.exec(source);
  const field = (name) => {
    const value = new RegExp(`^${name}:(.*)$`, 'm').exec(head)[1].trim();
    return value.startsWith('"') ? JSON.parse(value) : value;
  };
  return { data: { title: field('title'), description: field('description') }, body };
}

// `servo docs` is held to the same case, so the two publish the same words.
test('a page with every component becomes the markdown servo docs prints', () => {
  const { data, body } = parse(read(at('../../testing/docs-markdown/components.mdx')));

  assert.equal(plainPage(data, body), read(at('../../testing/docs-markdown/components.md')));
});

test('no current page keeps a component tag', () => {
  const root = at('../content/latest');
  const pages = readdirSync(root, { recursive: true }).filter((name) => name.endsWith('.mdx'));
  assert.ok(pages.length > 50, 'the pages were found');
  for (const name of pages) {
    const { data, body } = parse(read(join(root, name)));
    let fenced = false;
    for (const line of plainPage(data, body).split('\n')) {
      if (line.trimStart().startsWith('```')) fenced = !fenced;
      else if (!fenced) {
        // Inline code is prose about tags, not a tag.
        const prose = line.split('`').filter((_, index) => index % 2 === 0).join('');
        assert.doesNotMatch(prose, /<\/?[A-Z]/, `${name} keeps a component tag: ${line}`);
      }
    }
  }
});
