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

function shapeTable(table: Node) {
  const headers = find(table, 'th').map((header) => text(header).trim());
  const rows = find(table, 'tr')
    .map((row) => find(row, 'td'))
    .filter((cells) => cells.length > 0);
  if (headers.length === 0 || rows.length === 0) return;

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
      else if (isTag(node, 'ul') && LINK_SECTIONS.has(section)) shapeLinks(node);
      node.children?.forEach(walk);
    };
    walk(tree);
    wrapRecap(tree);
  };
}
