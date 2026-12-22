import assert from 'node:assert/strict';
import test from 'node:test';
import { tokenizeInlineCode, tokenizePromptText } from '../src/lib/code-tokens.ts';
import { rehypeDocEnhance } from '../src/lib/markdown.ts';

test('inline code classifies commands, file mentions, and shortcuts', () => {
  const kinds = (text) => tokenizeInlineCode(text).map((token) => [token.kind, token.text]);

  assert.deepEqual(kinds('/help q'), [['command', '/help'], ['plain', ' q']]);
  assert.deepEqual(kinds('@src/main.rs'), [['file', '@src/main.rs']]);
  assert.deepEqual(kinds('plugins/jobs/'), [['file', 'plugins/jobs/']]);
  assert.deepEqual(kinds('Ctrl+C'), [['shortcut', 'Ctrl+C']]);
});

test('inline code leaves ambiguous prose tokens plain', () => {
  const kinds = (text) => tokenizeInlineCode(text).map((token) => token.kind);

  assert.deepEqual(kinds('HOME'), ['plain']);
  assert.deepEqual(kinds('Command'), ['plain']);
  assert.deepEqual(kinds('servo/'), ['plain']);
  assert.deepEqual(kinds('/v1/traces'), ['plain']);
  assert.deepEqual(kinds('**/*'), ['plain']);
});

test('prompt text does not color standalone key words', () => {
  const tokens = tokenizePromptText('Press Enter to continue, or use Ctrl+C');
  assert.deepEqual(
    tokens.map((token) => [token.kind, token.text]),
    [['plain', 'Press Enter to continue, or use '], ['shortcut', 'Ctrl+C']],
  );
  assert.deepEqual(
    tokenizePromptText('Explain @src/main.rs').map((token) => [token.kind, token.text]),
    [['plain', 'Explain '], ['file', '@src/main.rs']],
  );
});

test('rehype enhancement tokenizes inline code and preserves code blocks', () => {
  const code = (text) => ({
    type: 'element',
    tagName: 'code',
    properties: {},
    children: [{ type: 'text', value: text }],
  });
  const pre = { type: 'element', tagName: 'pre', properties: {}, children: [code('Ctrl+C')] };
  const tree = { type: 'root', children: [code('Ctrl+C'), pre] };

  rehypeDocEnhance()(tree, { path: 'src/content/latest/docs/index.mdx' });

  const shortcut = tree.children[0].children[0];
  assert.equal(shortcut.properties.class, 'code-token code-token--shortcut');
  assert.equal(shortcut.children[1].properties.class, 'code-token-plus');
  assert.deepEqual(tree.children[1].children[0].children, [{ type: 'text', value: 'Ctrl+C' }]);
});
