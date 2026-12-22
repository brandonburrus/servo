import { readFileSync } from 'node:fs';
import Slugger from 'github-slugger';
import { tokenizeInlineCode } from './code-tokens.ts';
import { splitShortcutKeys } from './kbd.ts';

type Node = {
  type: string;
  tagName?: string;
  url?: string;
  value?: string;
  meta?: string | null;
  data?: { hProperties?: Record<string, unknown> };
  properties?: Record<string, unknown>;
  children?: Node[];
};

type MarkdownFile = { path?: string };

const HEADING_TAGS = new Set(['h1', 'h2', 'h3', 'h4', 'h5', 'h6']);

const versions = JSON.parse(
  readFileSync(new URL('../../versions.json', import.meta.url), 'utf8'),
) as { current: string; releases: { version: string; archived?: boolean }[] };

function normalizeFilePath(file: string | undefined): string | null {
  if (!file) return null;
  const normalized = file.replaceAll('\\', '/');
  return normalized.startsWith('/') ? normalized : `/${normalized}`;
}

function versionFromFile(file: string | undefined): string | null {
  const normalized = normalizeFilePath(file);
  if (!normalized) return null;
  const match = normalized.match(/\/content\/versions\/([^/]+)\//);
  return match ? match[1] : null;
}

const VERSIONED_PREFIXES = ['/docs', '/reference'];

/** Rewrites authored root-relative links so archived entries stay inside their version tree. */
export function remarkVersionLinks() {
  return (tree: Node, file: { path?: string }) => {
    const version = versionFromFile(file.path);
    if (!version || version === versions.current) return;
    const prefix = `/v/${version}`;
    const walk = (node: Node) => {
      if (node.type === 'link' && node.url) {
        const url = node.url;
        const matched = VERSIONED_PREFIXES.find(
          (root) => url === root || url === `${root}/` || url.startsWith(`${root}/`),
        );
        if (matched) {
          const rest = url.slice(matched.length);
          node.url = `${prefix}${matched}${rest === '' ? '/' : rest}`;
        }
      }
      node.children?.forEach(walk);
    };
    walk(tree);
  };
}

function tokenizeCodeNode(node: Node): Node[] {
  const children = node.children ?? [];
  if (children.length === 0 || !children.every((child) => child.type === 'text')) return children;
  const text = textContent(node);
  const tokens = tokenizeInlineCode(text);
  if (!tokens.some((token) => token.kind !== 'plain')) return children;
  return tokens.map((token) => {
    if (token.kind === 'plain') return { type: 'text', value: token.text };
    return {
      type: 'element',
      tagName: 'span',
      properties: { class: `code-token code-token--${token.kind}` },
      children: [{ type: 'text', value: token.text }],
    };
  });
}

function shortcutNode(node: Node): Node | null {
  const children = node.children ?? [];
  if (children.length === 0 || !children.every((child) => child.type === 'text')) return null;
  const keys = splitShortcutKeys(textContent(node));
  if (!keys) return null;

  if (keys.length === 1) {
    return {
      type: 'element',
      tagName: 'kbd',
      properties: { class: 'kbd-key' },
      children: [{ type: 'text', value: keys[0] }],
    };
  }

  const chordChildren: Node[] = [];
  keys.forEach((key, index) => {
    if (index > 0) {
      chordChildren.push({
        type: 'element',
        tagName: 'span',
        properties: { class: 'kbd-plus' },
        children: [{ type: 'text', value: '+' }],
      });
    }
    chordChildren.push({
      type: 'element',
      tagName: 'kbd',
      properties: { class: 'kbd-key' },
      children: [{ type: 'text', value: key }],
    });
  });
  return {
    type: 'element',
    tagName: 'span',
    properties: { class: 'kbd-chord' },
    children: chordChildren,
  };
}

function enhanceInlineCode(node: Node, insidePre = false): void {
  if (!node.children) return;
  const inPre = insidePre || (node.type === 'element' && node.tagName === 'pre');
  node.children = node.children.map((child) => {
    if (!inPre && child.type === 'element' && child.tagName === 'code') {
      const kbd = shortcutNode(child);
      if (kbd) return kbd;
      child.children = tokenizeCodeNode(child);
      return child;
    }
    enhanceInlineCode(child, inPre);
    return child;
  });
}

function changelogPrefix(file: MarkdownFile | undefined): string | null {
  const normalized = normalizeFilePath(file?.path);
  const match = normalized?.match(/\/content\/changelog\/([^/]+)\.(?:md|mdx)$/);
  if (!match) return null;
  return `v${match[1].replace(/[^0-9A-Za-z]+/g, '-').replace(/-+$/g, '')}`;
}

function headingText(node: Node, isMdx: boolean): string {
  let text = '';
  for (const child of node.children ?? []) {
    if (child.type === 'text') {
      text += child.value ?? '';
    } else if (child.type === 'raw') {
      if (!/^\n?<.*>\n?$/.test(child.value ?? '')) text += child.value ?? '';
    } else if (child.type === 'mdxTextExpression') {
      if (isMdx) text += child.value ?? '';
    } else if (child.children) {
      text += headingText(child, isMdx);
    }
  }
  return text;
}

function textContent(node: Node): string {
  if (node.type === 'text') return node.value ?? '';
  return (node.children ?? []).map(textContent).join('');
}

/**
 * Adds stable heading ids before Astro's rehypeHeadingIds runs (which preserves
 * an existing id), then enhances h2/h3 headings with permalink anchors.
 */
export function rehypeDocEnhance() {
  return (tree: Node, file?: MarkdownFile) => {
    const slugger = new Slugger();
    const prefix = changelogPrefix(file);
    const isMdx = Boolean(file?.path?.endsWith('.mdx'));

    const ensureIds = (node: Node) => {
      if (node.type === 'element' && node.tagName && HEADING_TAGS.has(node.tagName)) {
        const existing = typeof node.properties?.id === 'string' ? node.properties.id : null;
        const slug = existing ?? slugger.slug(headingText(node, isMdx));
        const id = prefix ? `${prefix}-${slug}` : slug;
        node.properties = { ...(node.properties ?? {}), id };
      }
      node.children?.forEach(ensureIds);
    };
    ensureIds(tree);

    const walk = (node: Node) => {
      if (!node.children) return;
      node.children = node.children.map((child) => {
        if (child.type === 'element' && child.tagName === 'table') {
          walk(child);
          return {
            type: 'element',
            tagName: 'div',
            properties: { class: 'table-scroll', role: 'region', tabindex: '0', 'aria-label': 'Table' },
            children: [child],
          };
        }
        if (child.type === 'element' && child.tagName === 'h2' && prefix) {
          child.tagName = 'h3';
        }
        if (child.type === 'element' && (child.tagName === 'h2' || child.tagName === 'h3')) {
          walk(child);
          const id = child.properties?.id;
          if (typeof id === 'string') {
            const label = textContent(child);
            child.properties = {
              ...(child.properties ?? {}),
              'data-heading': label,
            };
            child.children = [
              {
                type: 'element',
                tagName: 'a',
                properties: {
                  class: 'heading-anchor',
                  href: `#${id}`,
                  'aria-label': `Link to ${label}`,
                },
                children: child.children ?? [],
              },
            ];
          }
        }
        walk(child);
        return child;
      });
    };
    walk(tree);
    enhanceInlineCode(tree);
  };
}
