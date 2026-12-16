import { readFileSync } from 'node:fs';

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

const versions = JSON.parse(
  readFileSync(new URL('../../versions.json', import.meta.url), 'utf8'),
) as { current: string; releases: { version: string; archived?: boolean }[] };

function versionFromFile(file: string | undefined): string | null {
  if (!file) return null;
  const match = file.replaceAll('\\', '/').match(/\/content\/versions\/([^/]+)\//);
  return match ? match[1] : null;
}

const VERSIONED_PREFIXES = ['/docs', '/guides', '/reference'];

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

/** Lifts a `title="..."` fence label onto the `<pre>` for the code block chrome. */
export function remarkCodeTitle() {
  return (tree: Node) => {
    const walk = (node: Node) => {
      if (node.type === 'code' && node.meta) {
        const match = node.meta.match(/(?:^|\s)title="([^"]+)"/);
        if (match) {
          node.data ??= {};
          node.data.hProperties = {
            ...(node.data.hProperties ?? {}),
            'data-title': match[1],
            // Shiki replaces the highlighted <pre>; pass the raw fence meta along so
            // the Shiki transformer can restore the title onto the new element.
            metastring: node.meta,
          };
        }
      }
      node.children?.forEach(walk);
    };
    walk(tree);
  };
}

function textContent(node: Node): string {
  if (node.type === 'text') return node.value ?? '';
  return (node.children ?? []).map(textContent).join('');
}

export function rehypeDocEnhance() {
  return (tree: Node) => {
    const walk = (node: Node) => {
      if (!node.children) return;
      node.children = node.children.map((child) => {
        if (child.type === 'element' && child.tagName === 'pre') {
          const code = child.children?.find((inner) => inner.type === 'element' && inner.tagName === 'code');
          const props = code?.properties ?? {};
          const childProps = child.properties ?? {};
          const title =
            childProps['data-title'] ?? childProps.dataTitle ?? props['data-title'] ?? props.dataTitle;
          const language =
            childProps['data-language'] ?? childProps.dataLanguage ?? props['data-language'];
          if (typeof title === 'string') {
            child.properties = { ...childProps, 'data-title': title };
          }
          if (code?.properties) {
            delete code.properties['data-title'];
            delete code.properties.dataTitle;
          }
          child.properties = {
            ...(child.properties ?? {}),
            'data-code-block': 'true',
            'data-label':
              typeof title === 'string'
                ? title
                : typeof language === 'string' && language
                  ? language
                  : 'code',
          };
        }
        if (child.type === 'element' && child.tagName === 'table') {
          walk(child);
          return {
            type: 'element',
            tagName: 'div',
            properties: { class: 'table-scroll', role: 'region', tabindex: '0', 'aria-label': 'Table' },
            children: [child],
          };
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
              ...(child.children ?? []),
              {
                type: 'element',
                tagName: 'a',
                properties: {
                  class: 'heading-anchor',
                  href: `#${id}`,
                  'aria-hidden': 'true',
                  tabindex: '-1',
                },
                children: [{ type: 'text', value: '#' }],
              },
            ];
          }
        }
        walk(child);
        return child;
      });
    };
    walk(tree);
  };
}
