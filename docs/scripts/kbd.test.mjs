import assert from 'node:assert/strict';
import test from 'node:test';
import { splitShortcutKeys } from '../src/lib/kbd.ts';

test('splits recognized shortcuts into keycaps', () => {
  assert.deepEqual(splitShortcutKeys('Ctrl+C'), ['Ctrl', 'C']);
  assert.deepEqual(splitShortcutKeys('Ctrl+Shift+Up'), ['Ctrl', 'Shift', 'Up']);
  assert.deepEqual(splitShortcutKeys('Ctrl+b'), ['Ctrl', 'B']);
  assert.deepEqual(splitShortcutKeys('Command+Option+F12'), ['Command', 'Option', 'F12']);
  assert.deepEqual(splitShortcutKeys('Esc'), ['Esc']);
  assert.deepEqual(splitShortcutKeys('Tab'), ['Tab']);
  assert.deepEqual(splitShortcutKeys('Ctrl'), ['Ctrl']);
  assert.deepEqual(splitShortcutKeys('F13'), ['F13']);
});

test('rejects prose, config values, placeholders, and glyphs', () => {
  for (const text of [
    '',
    'ctrl+b',
    'shift+enter',
    'Ctrl-C',
    'Press Enter',
    'Shift+Enter Newline',
    'Enter Run',
    'N',
    'n',
    'HOME',
    'Command',
    '↑',
    '← / →',
    'Ctrl++',
    'Ctrl+up',
    '/help',
  ]) {
    assert.equal(splitShortcutKeys(text), null, text);
  }
});
