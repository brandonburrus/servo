import assert from 'node:assert/strict';
import test from 'node:test';
import { tokenizeInlineCode, tokenizePromptText } from '../src/lib/code-tokens.ts';
import { rehypeDocEnhance } from '../src/lib/markdown.ts';

test('inline code classifies commands and file mentions', () => {
  const kinds = (text) => tokenizeInlineCode(text).map((token) => [token.kind, token.text]);

  assert.deepEqual(kinds('/help q'), [['command', '/help'], ['plain', ' q']]);
  assert.deepEqual(kinds('@src/main.rs'), [['file', '@src/main.rs']]);
  assert.deepEqual(kinds('plugins/jobs/'), [['file', 'plugins/jobs/']]);
  assert.deepEqual(kinds('Ctrl+C'), [['plain', 'Ctrl+C']]);
});

test('inline code colors prompt syntax symbols and pasted placeholders', () => {
  const kinds = (text) => tokenizeInlineCode(text).map((token) => [token.kind, token.text]);

  assert.deepEqual(kinds('/'), [['command', '/']]);
  assert.deepEqual(kinds('@'), [['file', '@']]);
  assert.deepEqual(kinds('@"my notes.txt"'), [['file', '@"my notes.txt"']]);
  assert.deepEqual(kinds('@"my notes"'), [['file', '@"my notes"']]);
  assert.deepEqual(kinds('@"notes/"'), [['file', '@"notes/"']]);
  assert.deepEqual(kinds('[Pasted 42 lines]'), [['pasted', '[Pasted 42 lines]']]);
  assert.deepEqual(kinds('[Pasted 1001 characters]'), [['pasted', '[Pasted 1001 characters]']]);
  assert.deepEqual(kinds('!git status'), [['shell', '!'], ['plain', 'git status']]);
});

test('inline code leaves output examples and prose paths plain', () => {
  const kinds = (text) => tokenizeInlineCode(text).map((token) => token.kind);

  assert.deepEqual(kinds('File · src/main.rs, 120 lines'), ['plain']);
  assert.deepEqual(kinds('Image · shot.png'), ['plain']);
  assert.deepEqual(kinds('Trusted /path/to/project.'), ['plain']);
  assert.deepEqual(kinds('keybinds.json is not valid JSONC'), ['plain']);
  assert.deepEqual(kinds('your edit is kept in <dir>/config.edit-<pid>.json'), ['plain']);
  assert.deepEqual(tokenizeInlineCode('File · src/main.rs, 120 lines'), [
    { kind: 'plain', text: 'File · src/main.rs, 120 lines' },
  ]);
});

test('inline code still colors whole paths and explicit @ mentions', () => {
  const kinds = (text) => tokenizeInlineCode(text).map((token) => [token.kind, token.text]);

  assert.deepEqual(kinds('src/main.rs'), [['file', 'src/main.rs']]);
  assert.deepEqual(kinds('plugins/jobs/'), [['file', 'plugins/jobs/']]);
  assert.deepEqual(kinds('~/.servo/config.json'), [['file', '~/.servo/config.json']]);
  assert.deepEqual(kinds('read @src/main.rs next'), [
    ['plain', 'read '],
    ['file', '@src/main.rs'],
    ['plain', ' next'],
  ]);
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
  assert.deepEqual(
    tokenizePromptText('Use @ to mention, / for commands, and ! for shell').map((token) => [token.kind, token.text]),
    [
      ['plain', 'Use '],
      ['file', '@'],
      ['plain', ' to mention, '],
      ['command', '/'],
      ['plain', ' for commands, and '],
      ['shell', '!'],
      ['plain', ' for shell'],
    ],
  );
  assert.deepEqual(
    tokenizePromptText('Email user@example.com and say hello!').map((token) => token.kind),
    ['plain'],
  );
});

test('rehype enhancement converts exact shortcuts to KBD and preserves code blocks', () => {
  const code = (text) => ({
    type: 'element',
    tagName: 'code',
    properties: {},
    children: [{ type: 'text', value: text }],
  });
  const pre = { type: 'element', tagName: 'pre', properties: {}, children: [code('Ctrl+C')] };
  const tree = {
    type: 'root',
    children: [code('Ctrl+C'), code('Esc'), code('HOME'), code('Press Enter'), pre],
  };

  rehypeDocEnhance()(tree, { path: 'src/content/latest/docs/index.mdx' });

  const chord = tree.children[0];
  assert.equal(chord.tagName, 'span');
  assert.equal(chord.properties.class, 'kbd-chord');
  assert.deepEqual(
    chord.children.map((node) => [node.tagName, node.properties?.class, node.children[0]?.value]),
    [
      ['kbd', 'kbd-key', 'Ctrl'],
      ['span', 'kbd-plus', '+'],
      ['kbd', 'kbd-key', 'C'],
    ],
  );

  const single = tree.children[1];
  assert.equal(single.tagName, 'kbd');
  assert.equal(single.properties.class, 'kbd-key');
  assert.equal(single.children[0].value, 'Esc');

  assert.equal(tree.children[2].tagName, 'code');
  assert.deepEqual(tree.children[2].children, [{ type: 'text', value: 'HOME' }]);
  assert.equal(tree.children[3].tagName, 'code');
  assert.deepEqual(tree.children[3].children, [{ type: 'text', value: 'Press Enter' }]);
  assert.deepEqual(tree.children[4].children[0].children, [{ type: 'text', value: 'Ctrl+C' }]);
});
