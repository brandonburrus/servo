import assert from 'node:assert/strict';
import { readdirSync } from 'node:fs';
import test from 'node:test';
import { isCommandPage, pageIcons } from '../src/lib/page-icons.ts';
import { rehypePageStructure } from '../src/lib/page-structure.ts';
import { tuiHues, tuiDark, tuiTokenTransformer } from '../src/tui-theme.mjs';

const el = (tagName, ...children) => ({
  type: 'element',
  tagName,
  properties: {},
  children: children.map((child) => (typeof child === 'string' ? { type: 'text', value: child } : child)),
});
const code = (value) => el('code', value);
const link = (href, ...children) => ({ ...el('a', ...children), properties: { href } });
const row = (...cells) => el('tr', ...cells.map((cell) => el('td', ...[cell].flat())));
const table = (headers, ...rows) =>
  el('table', el('thead', el('tr', ...headers.map((header) => el('th', header)))), el('tbody', ...rows));
const classes = (node) => node.properties.className ?? [];
const run = (children, path = '/docs/content/latest/use/checkpoints.mdx') => {
  const tree = { type: 'root', children };
  rehypePageStructure()(tree, { path });
  return tree;
};
const cells = (node) => node.children[1].children.map((tr) => tr.children);

test('a recap wraps its section and stops at the next heading', () => {
  const tree = run([el('h2', 'Limits'), el('p', 'a'), el('h2', 'Recap'), el('ul'), el('h3', 'More'), el('h2', 'Next')]);
  assert.deepEqual(tree.children.map((node) => node.tagName), ['h2', 'p', 'div', 'h2']);
  assert.deepEqual(classes(tree.children[2]), ['recap']);
  assert.deepEqual(tree.children[2].children.map((node) => node.tagName), ['h2', 'ul', 'h3']);
});

test('a recap that ends the page keeps everything after it, and a page without one is unchanged', () => {
  assert.equal(run([el('h2', 'Recap'), el('p', 'a'), el('p', 'b')]).children[0].children.length, 3);
  assert.deepEqual(run([el('h2', 'Recap of limits')]).children.map((node) => node.tagName), ['h2']);
});

test('closing links become cards with the icon of the page they open', () => {
  const list = el(
    'ul',
    '\n',
    el('li', link('/docs/use/checkpoints/#undo', 'Checkpoints')),
    el('li', el('p', link('/v/0.9.0/docs/install/', 'Install'))),
    el('li', link('/docs/no-such-page/', 'Other')),
  );
  run([el('h2', 'Next'), list]);
  assert.deepEqual(classes(list), ['link-cards']);
  const icons = [list.children[1].children[0], list.children[2].children[0].children[0], list.children[3].children[0]].map(
    (anchor) => anchor.children[0].attributes[0].value,
  );
  assert.deepEqual(icons, [pageIcons['use/checkpoints'], pageIcons['start/install'], 'file-text']);
});

test('a paragraph or cell that is only names becomes a list, and a sentence does not', () => {
  const names = () => ['a', 'b', 'c', 'd', 'e'].flatMap((name, index) => [code(name), index === 3 ? ', and ' : index === 4 ? '.' : ',\n']);
  const alone = el('p', ...names());
  const sentence = el('p', 'The names are ', ...names());
  const cell = table(['Kind', 'Names'], row('Letters', names()));
  run([alone, sentence, cell]);
  assert.equal(alone.tagName, 'ul');
  assert.deepEqual(classes(alone), ['name-list']);
  assert.equal(alone.children.length, 5);
  assert.equal(sentence.tagName, 'p');
  assert.deepEqual(classes(cells(cell)[0][1].children[0]), ['name-list']);
});

test('a long cell starts a line at each value it explains', () => {
  const filler = `${'word '.repeat(20)}end. `;
  const long = [`What it does. `, code('none'), ` ${filler}`, code('macos'), ` runs `, code('x'), ` ${filler}`];
  const node = table(['Key', 'Meaning'], row(code('mode'), long), row(code('other'), ['Short. ', code('a'), ' one. ', code('b'), ' two.']));
  run([node]);
  const [first, second] = cells(node);
  assert.deepEqual(first[1].children.map((line) => line.children.length), [1, 2, 4]);
  assert.equal(second[1].children.length, 5);
});

test('every current page that shows an icon has its own', () => {
  const missing = readdirSync(new URL('../content/latest/', import.meta.url), { recursive: true })
    .filter((file) => file.endsWith('.mdx'))
    .map((file) => file.replaceAll('\\', '/').replace(/\.mdx$/, ''))
    .filter((slug) => !isCommandPage(slug) && !pageIcons[slug]);
  assert.deepEqual(missing, []);
});

test('command page cards have no icon', () => {
  const anchor = link('/reference/commands/update/', code('servo update'));
  run([el('h2', 'Related'), el('ul', el('li', anchor))]);
  assert.deepEqual(classes(anchor), ['is-command']);
  assert.equal(anchor.children.length, 1);
  assert.ok(isCommandPage('reference/slash-commands/mcp'));
  assert.ok(!isCommandPage('reference/commands'));
});

test('links with a description, and lists outside the closing sections, stay lists', () => {
  const described = el('ul', el('li', link('/docs/use/agents/', 'Agents'), ' shows when to use them.'));
  const elsewhere = el('ul', el('li', link('/docs/use/agents/', 'Agents')));
  run([el('h2', 'Limits'), elsewhere, el('h2', 'Related'), described, el('ul')]);
  assert.deepEqual(classes(described), []);
  assert.deepEqual(classes(elsewhere), []);
});

test('two-column tables are shaped by what their first column holds', () => {
  const terms = table(['Option', 'Meaning'], row(code('--yes'), 'a'), row([code('-v'), ' or ', code('--version')], 'b'));
  const long = table(['Command', 'Meaning'], row(code('servo agents start --worktree'), 'a'));
  const problems = table(['What you see', 'What to do'], row('A compile error', 'Update'), row(code('no binary'), 'b'));
  const pairs = table(['Mode', 'Meaning'], row(['The ', code('auto'), ' mode'], 'a'));
  run([terms, long, problems, pairs]);
  assert.deepEqual([terms, long, problems, pairs].map((node) => classes(node)[0]), [
    'table--terms',
    'table--stacked',
    'table--stacked',
    'table--pairs',
  ]);
  assert.equal(terms.properties.style, '--term-length: 15');
  assert.deepEqual(classes(cells(terms)[1][0]), ['is-term']);
  assert.deepEqual(classes(cells(problems)[0][0]), []);
  assert.equal(problems.properties.role, 'table');
  assert.equal(cells(problems)[0][0].properties.role, 'cell');
});

test('settings tables label every cell with its column', () => {
  const headers = ['Key', 'User-only', 'Type', 'Default', 'Meaning', 'Applies'];
  const settings = table(headers, row(code('start'), 'Yes', 'string', 'new', 'What opens', 'next session'));
  run([settings]);
  assert.deepEqual(classes(settings), ['table--settings']);
  assert.deepEqual(cells(settings)[0].map((cell) => cell.properties['data-label']), headers);
  assert.equal(cells(settings)[0][1].properties['data-col'], 'user-only');
});

test('a table of four columns that opens with a key and has a meaning lists settings', () => {
  const settings = table(['Field', 'Values', 'Default', 'Notes'], row(code('role'), code('"a"'), code('"a"'), 'Who speaks'));
  const noMeaning = table(['Key', 'Type', 'Default', 'Set in'], row(code('role'), 'string', 'none', 'config'));
  run([settings, noMeaning]);
  assert.deepEqual([classes(settings), classes(noMeaning)], [['table--settings'], []]);
  assert.deepEqual(
    cells(settings)[0].map((cell) => cell.properties['data-col']),
    ['key', 'values', 'default', 'meaning'],
  );
});

test('long code in a wide table can wrap after its separators', () => {
  const url = 'https://api.example.com/v1';
  const wide = table(['Name', 'URL', 'Cache'], row(code('a'), code(url), 'yes'));
  run([wide]);
  const [name, address] = cells(wide)[0].map((cell) => cell.children[0].children);
  assert.equal(name.length, 1);
  assert.equal(address.map((node) => node.value ?? '|').join(''), 'https://|api.|example.|com/|v1');
});

test('a term cell with several names can wrap between them', () => {
  const names = [code('duration_ms'), ', ', code('output_inline')];
  const terms = table(['Field', 'Meaning'], row(code('id'), 'a'), row(names, 'b'));
  run([terms]);
  assert.deepEqual(cells(terms).map(([first]) => classes(first)), [['is-term'], ['is-term', 'is-list']]);
});

test('other wide tables, and tables without rows, keep their own layout', () => {
  const wide = table(['ID', 'Agent', 'State', 'Cost', 'Time'], row(code('1'), 'a', 'b', 'c', 'd'));
  const empty = table(['Key', 'Meaning']);
  run([wide, empty]);
  assert.deepEqual([classes(wide), classes(empty)], [[], []]);
});

test('numbered lists become steps and keep the number they start at', () => {
  const first = el('ol', el('li', 'a'));
  const later = { ...el('ol', el('li', 'b')), properties: { start: 4 } };
  run([first, later]);
  assert.deepEqual(classes(first), ['step-list']);
  assert.equal(first.properties.style, undefined);
  assert.equal(later.properties.style, 'counter-reset: step 3');
});

test('terminal mocks and changelog entries are left alone', () => {
  const inMock = el('ol', el('li', 'a'));
  run([{ type: 'mdxJsxFlowElement', name: 'TuiReply', attributes: [], children: [inMock] }]);
  const inChangelog = el('ol', el('li', 'a'));
  run([inChangelog], '/docs/content/changelog/0-9-0.md');
  assert.deepEqual([classes(inMock), classes(inChangelog)], [[], []]);
});

const colored = (...lines) =>
  tuiTokenTransformer()
    .tokens.call({ options: { lang: 'text', theme: tuiDark } }, lines.map((content) => [{ content }]))
    .map((line) => line.filter((token) => token.color !== tuiHues.dark.normal).map((token) => token.content));

test('terminal output colors servo commands, flags, and versions', () => {
  assert.deepEqual(colored('$ servo update --check', 'Updated servo 0.20.0 to 0.21.0.'), [
    ['$ ', 'servo', 'update', '--check'],
    ['servo', '0.20.0', '0.21.0'],
  ]);
});

test('terminal output without a servo command stays plain', () => {
  assert.deepEqual(colored('Wrote /Users/you/.servo/config.json', 'servo: Waiting for OS Keychain...', 'v 1.2.3'), [
    [],
    [],
    [],
  ]);
});

test('terminal output keeps its text, and paths and unknown words stay plain', () => {
  const line = 'Hint: servo updates ~/.local/bin/servo, run servo docs';
  const tokens = tuiTokenTransformer().tokens.call({ options: { lang: 'text', theme: tuiDark } }, [[{ content: line }], []]);
  assert.equal(tokens[0].map((token) => token.content).join(''), line);
  assert.deepEqual(tokens[1], []);
  assert.deepEqual(colored(line), [['servo', 'servo', 'docs']]);
});
