import { DOC_TABS, type DocTabKey, type NavEntry, type NavGroup } from './versioning.ts';

/** One part of the manual, listed at `/llms/<name>.txt`. */
export interface LlmsIndex {
  name: string;
  label: string;
  description: string;
  groups: { label?: string; pages: NavEntry[] }[];
}

export interface LlmsIndexes {
  indexes: LlmsIndex[];
  /** Reference pages that belong to no part, which `/llms.txt` lists itself. */
  others: NavEntry[];
}

const flat = (pages: NavEntry[]): NavEntry[] =>
  pages.flatMap((page) => (page.external ? [] : [page, ...flat(page.children ?? [])]));

/**
 * Splits the manual so that a reader who fetches an index gets only the part it needs: one index
 * for each tab of guides, and one for each reference page that has pages below it.
 */
export function llmsIndexes(guides: NavGroup[], reference: NavGroup[]): LlmsIndexes {
  const indexes = new Map<string, LlmsIndex>();
  for (const group of guides) {
    const { label, description } = DOC_TABS[group.area as DocTabKey];
    const name = label.toLowerCase().replaceAll(' ', '-');
    const index = indexes.get(name) ?? { name, label, description, groups: [] };
    index.groups.push({ label: group.label, pages: flat(group.items) });
    indexes.set(name, index);
  }
  const others: NavEntry[] = [];
  for (const page of reference.flatMap(({ items }) => items)) {
    if (page.external) continue;
    if (!page.children?.length) {
      others.push(page);
      continue;
    }
    const name = page.slug.split('/').at(-1)!;
    if (indexes.has(name)) throw new Error(`two parts of the manual want /llms/${name}.txt`);
    indexes.set(name, {
      name,
      label: `${page.title} reference`,
      description: page.description,
      groups: [{ pages: flat([page]) }],
    });
  }
  return { indexes: [...indexes.values()], others };
}

const link = (title: string, path: string, description: string, site: URL) =>
  `- [${title}](${new URL(path, site)}): ${description}`;

const pageLink = (page: NavEntry, site: URL) =>
  link(page.title, page.href.replace(/\/$/, '.md'), page.description, site);

/** `/llms.txt`, per https://llmstxt.org: the parts of the manual, not their pages. */
export function llmsRoot({ indexes, others }: LlmsIndexes, version: string, site: URL): string {
  return [
    '# Servo',
    '',
    `> The manual for Servo ${version}, an AI agent for your terminal.`,
    '',
    'Each part of the manual has a short index of its own. Fetch the index of the part you need, then the pages it links to. Every page is Markdown.',
    '',
    '## Parts of the manual',
    '',
    ...indexes.map(({ name, label, description }) => link(label, `/llms/${name}.txt`, description, site)),
    ...(others.length > 0 ? ['', '## Other reference pages', '', ...others.map((page) => pageLink(page, site))] : []),
    '',
  ].join('\n');
}

/** `/llms/<name>.txt`: the pages of one part. */
export function llmsPart(index: LlmsIndex, version: string, site: URL): string {
  const lines = [
    `# Servo: ${index.label}`,
    '',
    `> ${index.description} Part of the manual for Servo ${version}. All parts: ${new URL('/llms.txt', site)}`,
  ];
  for (const { label, pages } of index.groups) {
    if (label && index.groups.length > 1) lines.push('', `## ${label}`);
    lines.push('', ...pages.map((page) => pageLink(page, site)));
  }
  return `${lines.join('\n')}\n`;
}
