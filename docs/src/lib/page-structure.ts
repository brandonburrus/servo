import { isCommandPage, pageIcons } from './page-icons.ts';
import { docRouteSlug } from './versioning.ts';

type Node = {
  type: string;
  tagName?: string;
  name?: string | null;
  value?: string;
  properties?: Record<string, unknown>;
  attributes?: { type: string; name: string; value: string }[];
  children?: Node[];
};

/** Longest first-column term, in characters, that still fits beside its meaning. */
const MAX_TERM_LENGTH = 24;
/** Longest code, in characters, that stays in one piece in a table of three or more columns. */
const MAX_UNBROKEN_CODE = 20;
const PROBLEM_HEADER = /^(What you see|Message|Symptom)\b/;
/** A table that opens with one of these and has a meaning column lists settings, one per row. */
const SETTING_HEADER = /^(Key|Field)$/;
const MEANING_HEADER = /^(Meaning|Notes)$/;
const LINK_SECTIONS = new Set(['Next', 'Related', 'See also']);
/** What may stand between two code spans that name the same thing. */
const TERM_SEPARATOR = /^(?:\s|,|\/|\bor\b|\band\b)*$/;

/** A run of names this long is read as a list, not as a sentence. */
const MIN_LISTED_NAMES = { td: 3, p: 5 };
/** A cell shorter than this, in words, stays one paragraph. */
const LONG_CELL_WORDS = 35;

const iconByPath = new Map(
  Object.entries(pageIcons).map(([slug, icon]) => [
    `${slug.startsWith('reference/') ? '/reference/' : '/docs/'}${docRouteSlug(slug)}`,
    icon,
  ]),
);

const isTag = (node: Node | undefined, ...tags: string[]) =>
  node?.type === 'element' && tags.includes(node.tagName ?? '');

/** Terminal mocks draw Markdown the way the terminal does, so the page's own structure stops at them. */
const isTerminalMock = (node: Node) => /^(?:Tui|Prompt)/.test(node.name ?? '');

function text(node: Node): string {
  return node.value ?? (node.children ?? []).map(text).join('');
}

function solidChildren(node: Node): Node[] {
  return (node.children ?? []).filter((child) => child.type !== 'text' || child.value?.trim());
}

function addClass(node: Node, name: string) {
  const current = node.properties?.className ?? node.properties?.class;
  const names = Array.isArray(current) ? current : current ? [current] : [];
  const { class: _, ...rest } = node.properties ?? {};
  node.properties = { ...rest, className: [...names, name] };
}

function find(node: Node, tag: string): Node[] {
  return (node.children ?? []).flatMap((child) => (isTag(child, tag) ? [child] : find(child, tag)));
}

function isTerm(cell: Node): boolean {
  const children = cell.children ?? [];
  return (
    children.some((child) => isTag(child, 'code')) &&
    children.every((child) => isTag(child, 'code') || (child.type === 'text' && TERM_SEPARATOR.test(child.value ?? '')))
  );
}

/** Rows laid out as blocks lose their table meaning in some browsers, so the roles say it again. */
function keepTableRoles(table: Node) {
  const roles: Record<string, string> = {
    thead: 'rowgroup',
    tbody: 'rowgroup',
    tr: 'row',
    th: 'columnheader',
    td: 'cell',
  };
  const walk = (node: Node) => {
    const role = roles[node.tagName ?? ''];
    if (role) node.properties = { ...node.properties, role };
    node.children?.forEach(walk);
  };
  table.properties = { ...table.properties, role: 'table' };
  walk(table);
}

/** Lets a long name or address in a narrow column wrap after its separators, not in mid-word. */
function breakLongCode(cell: Node) {
  for (const code of find(cell, 'code')) {
    code.children = (code.children ?? []).flatMap((child) => {
      const value = child.type === 'text' ? (child.value ?? '') : '';
      if (value.length <= MAX_UNBROKEN_CODE) return [child];
      return value
        .split(/(?<=[/_.,(]|::)(?=\w)/)
        .flatMap((part, index) => [
          ...(index > 0 ? [{ type: 'element', tagName: 'wbr', properties: {}, children: [] }] : []),
          { type: 'text', value: part },
        ]);
    });
  }
}

/** The names in a paragraph or cell that holds nothing else, or null. */
function listedNames(node: Node): Node[] | null {
  const children = solidChildren(node);
  const names = children.filter((child) => isTag(child, 'code'));
  if (names.length < MIN_LISTED_NAMES[node.tagName === 'td' ? 'td' : 'p']) return null;
  const last = children.at(-1);
  const only = children.every(
    (child) =>
      isTag(child, 'code') ||
      (child.type === 'text' &&
        TERM_SEPARATOR.test(child === last ? (child.value ?? '').replace(/\.\s*$/, '') : (child.value ?? ''))),
  );
  return only ? names : null;
}

/** Lays out a long run of names as a wrapping list, so that no name breaks in the middle. */
function listNames(names: Node[]): Node {
  return {
    type: 'element',
    tagName: 'ul',
    properties: { className: ['name-list'] },
    children: names.map((name) => ({ type: 'element', tagName: 'li', properties: {}, children: [name] })),
  };
}

/** Starts a line in a long cell at each sentence that opens with a value, such as "`none` runs ...". */
function breakValueSentences(cell: Node) {
  const children = cell.children ?? [];
  if (text(cell).split(/\s+/).length < LONG_CELL_WORDS) return;
  const starts = children.flatMap((child, index) => {
    if (!isTag(child, 'code')) return [];
    const before = children[index - 1];
    return !before || (before.type === 'text' && /[.:]\s+$/.test(before.value ?? '')) ? [index] : [];
  });
  if (starts.length < 2) return;
  const bounds = [...new Set([0, ...starts, children.length])];
  cell.children = bounds.slice(0, -1).map((start, index) => ({
    type: 'element',
    tagName: 'span',
    properties: { className: ['cell-line'] },
    children: children.slice(start, bounds[index + 1]),
  }));
}

function shapeCell(cell: Node) {
  const names = listedNames(cell);
  if (names) cell.children = [listNames(names)];
  else breakValueSentences(cell);
}

/** Says who may set a key, for a cell that answers the column's question with yes or no. */
function userOnlyNote(answer: string): Node[] {
  if (answer === 'Yes') return [{ type: 'text', value: 'User config only' }];
  if (answer === 'No') return [];
  return [{ type: 'text', value: answer.replace(/^No, narrows only$/, 'A project can only narrow it') }];
}

function shapeTable(table: Node) {
  const headers = find(table, 'th').map((header) => text(header).trim());
  const rows = find(table, 'tr')
    .map((row) => find(row, 'td'))
    .filter((cells) => cells.length > 0);
  if (headers.length === 0 || rows.length === 0) return;

  for (const cells of rows) cells.slice(1).forEach(shapeCell);

  const terms = rows.map(([first]) => first);
  for (const cell of terms) if (isTerm(cell)) addClass(cell, 'is-term');
  const allTerms = terms.every(isTerm);

  const meaning = headers.findIndex((header) => MEANING_HEADER.test(header));
  if (headers.length >= 4 && SETTING_HEADER.test(headers[0]) && meaning > 0 && allTerms) {
    addClass(table, 'table--settings');
    for (const cells of rows) {
      cells.forEach((cell, index) => {
        cell.properties = {
          ...cell.properties,
          'data-label': headers[index],
          'data-col': index === 0 ? 'key' : index === meaning ? 'meaning' : headers[index].toLowerCase(),
        };
        if (headers[index] === 'Default') {
          const solid = solidChildren(cell);
          if (solid.length === 1 && isTag(solid[0], 'code')) cell.properties['data-value'] = '';
          else if (text(cell).trim() === 'required') cell.properties['data-required'] = '';
        }
        if (headers[index] === 'User-only') cell.children = userOnlyNote(text(cell).trim());
      });
    }
    keepTableRoles(table);
    return;
  }
  if (headers.length !== 2) {
    for (const cells of rows) cells.forEach(breakLongCode);
    return;
  }

  const longest = Math.max(...terms.map((cell) => text(cell).trim().length));
  const longestCode = Math.max(...terms.flatMap((cell) => find(cell, 'code').map((code) => text(code).length)), 0);
  if (PROBLEM_HEADER.test(headers[0]) || (allTerms && longestCode > MAX_TERM_LENGTH)) {
    addClass(table, 'table--stacked');
    keepTableRoles(table);
  } else if (allTerms) {
    addClass(table, 'table--terms');
    for (const cell of terms) {
      if (text(cell).trim().length > MAX_TERM_LENGTH) addClass(cell, 'is-list');
    }
    table.properties = { ...table.properties, style: `--term-length: ${longest}` };
  } else {
    addClass(table, 'table--pairs');
  }
}

function numberList(list: Node) {
  addClass(list, 'step-list');
  const start = Number(list.properties?.start ?? 1);
  if (start !== 1) list.properties = { ...list.properties, style: `counter-reset: step ${start - 1}` };
}

/** The one link a list item holds, or null when it says anything more. */
function onlyLink(item: Node): Node | null {
  let children = solidChildren(item);
  if (children.length === 1 && isTag(children[0], 'p')) children = solidChildren(children[0]);
  return children.length === 1 && isTag(children[0], 'a') ? children[0] : null;
}

function shapeLinks(list: Node) {
  const links = solidChildren(list).map(onlyLink);
  if (links.length === 0 || links.some((link) => link === null)) return;
  addClass(list, 'link-cards');
  for (const link of links as Node[]) {
    const path = String(link.properties?.href ?? '')
      .replace(/#.*$/, '')
      .replace(/^\/v\/[^/]+(?=\/)/, '')
      .replace(/\/$/, '');
    const label = text(link).trim();
    if (/^(?:servo |\/)/.test(label)) addClass(link, 'is-command');
    if (isCommandPage(path.slice(1))) continue;
    link.children = [
      {
        type: 'mdxJsxTextElement',
        name: 'Icon',
        attributes: [
          { type: 'mdxJsxAttribute', name: 'name', value: iconByPath.get(path) ?? 'file-text' },
          { type: 'mdxJsxAttribute', name: 'size', value: '17' },
        ],
        children: [],
      },
      { type: 'element', tagName: 'span', properties: {}, children: link.children ?? [] },
    ];
  }
}

function wrapRecap(tree: Node) {
  const children = tree.children ?? [];
  const start = children.findIndex((node) => isTag(node, 'h2') && text(node).trim() === 'Recap');
  if (start === -1) return;
  const after = children.findIndex((node, index) => index > start && isTag(node, 'h2'));
  const end = after === -1 ? children.length : after;
  children.splice(start, end - start, {
    type: 'element',
    tagName: 'div',
    properties: { className: ['recap'] },
    children: children.slice(start, end),
  });
}

/**
 * Marks the structures that recur across pages (steps, tables, closing links, the recap)
 * so the stylesheet can lay each one out, without any markup in the page's own source.
 * Runs before `rehypeDocEnhance`, which rewrites the code spans this reads.
 */
export function rehypePageStructure() {
  return (tree: Node, file?: { path?: string }) => {
    if (!file?.path?.endsWith('.mdx')) return;
    let section = '';
    const walk = (node: Node) => {
      if (isTerminalMock(node)) return;
      if (isTag(node, 'h2')) section = text(node).trim();
      else if (isTag(node, 'table')) shapeTable(node);
      else if (isTag(node, 'ol')) numberList(node);
      else if (isTag(node, 'p')) {
        const names = listedNames(node);
        if (names) Object.assign(node, listNames(names));
      }
      else if (isTag(node, 'ul') && LINK_SECTIONS.has(section)) shapeLinks(node);
      node.children?.forEach(walk);
    };
    walk(tree);
    wrapRecap(tree);
  };
}
