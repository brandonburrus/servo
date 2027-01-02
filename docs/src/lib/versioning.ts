export interface Release {
  version: string;
  released: string;
  archived: boolean;
  cratesPublished: boolean;
}

export interface Manifest {
  current: string;
  releases: Release[];
}

export interface NavEntry {
  slug: string;
  title: string;
  description: string;
  area: string;
  order: number;
  href: string;
  external?: boolean;
  /** A word at the end of the row, such as a release's date. Such a row has no icon. */
  note?: string;
  children?: NavEntry[];
}

export interface NavGroup {
  area: string;
  label: string;
  items: NavEntry[];
  /** Links to the first pages of other tabs, which are not pages of this one. */
  onward?: boolean;
}

export const SECTION_ORDER = ['docs', 'reference'] as const;

export type Section = (typeof SECTION_ORDER)[number];

export const SECTION_LABELS: Record<Section, string> = {
  docs: 'Documentation',
  reference: 'Reference',
};

export const SECTION_ICONS: Record<Section, string> = {
  docs: 'book',
  reference: 'code-xml',
};

export const SECTION_DESCRIPTIONS: Record<Section, string> = {
  docs: 'Learn Servo from your first session through customization.',
  reference: 'Every command, setting, and the SDK.',
};

export const CHANGELOG_AREA = {
  key: 'changelog',
  label: 'Changelog',
  icon: 'history',
  description: 'Release notes for every version.',
} as const;

export interface DocTabGroup {
  label: string;
  /** Content keys, in the order the sidebar and the page links follow. */
  pages: readonly string[];
}

export interface DocTab {
  label: string;
  icon: string;
  description: string;
  groups: readonly DocTabGroup[];
  /** Tabs that the end of the sidebar leads on to. */
  onward?: readonly DocTabKey[];
}

export const DOC_TAB_ORDER = ['start', 'guides', 'customize'] as const;

export type DocTabKey = (typeof DOC_TAB_ORDER)[number];

/**
 * How the current edition's `docs` pages are split over the topbar. Page addresses do not
 * depend on it. Archived editions keep one sidebar, grouped by folder and frontmatter `order`.
 */
export const DOC_TABS: Record<DocTabKey, DocTab> = {
  start: {
    label: 'Get Started',
    icon: 'rocket',
    description: 'Install Servo and finish a first session.',
    groups: [
      {
        label: 'Getting Started',
        pages: [
          'start/what-is-servo',
          'start/install',
          'start/setup-provider',
          'start/first-session',
          'use/prompting-and-context',
          'use/steering-and-questions',
          'use/models',
          'use/sessions',
          'use/detach',
        ],
      },
    ],
    onward: ['guides', 'customize'],
  },
  guides: {
    label: 'Guides',
    icon: 'book',
    description: 'Get more done, from plans to automation.',
    groups: [
      {
        label: 'Working in a Session',
        pages: [
          'use/context-management',
          'use/checkpoints',
          'use/editors',
          'use/ssh',
          'use/voice',
          'use/web-search',
          'use/other-harnesses',
        ],
      },
      {
        label: 'Bigger Tasks',
        pages: ['use/plans', 'use/agents', 'use/goals', 'use/worktrees', 'use/handoff', 'use/auto-merge', 'use/background-jobs'],
      },
      { label: 'Safety and Cost', pages: ['use/permissions', 'use/sandbox', 'use/budgets'] },
      { label: 'Automation', pages: ['use/automations', 'use/scripting', 'use/github-action'] },
      { label: 'Memory', pages: ['use/memory', 'use/reflection'] },
      {
        label: 'How Servo Works',
        pages: [
          'understand/how-a-turn-works',
          'understand/sessions-and-memory',
          'understand/sandboxing-and-trust',
          'understand/plugins-and-extensions',
        ],
      },
    ],
  },
  customize: {
    label: 'Customize',
    icon: 'pencil-ruler',
    description: 'Skills, agents, hooks, themes, and keys.',
    groups: [
      {
        label: 'Overview',
        pages: ['customize/choose-your-approach', 'customize/configuration-and-trust', 'customize/plugins'],
      },
      {
        label: 'Extend the Agent',
        pages: [
          'customize/instructions',
          'customize/skills',
          'customize/agents',
          'customize/workflows',
          'customize/hooks',
          'customize/mcp',
          'customize/agent-plugins',
        ],
      },
      { label: 'Connections', pages: ['customize/github', 'customize/secrets'] },
      { label: 'Look and Feel', pages: ['customize/themes', 'customize/keybinds', 'customize/tui', 'customize/widgets'] },
    ],
  },
};

/** The tab that lists a current page, or none for a page outside `docs`. */
export function docTabOf(docKey: string): DocTabKey | undefined {
  return DOC_TAB_ORDER.find((tab) => DOC_TABS[tab].groups.some(({ pages }) => pages.includes(docKey)));
}

/** The sidebar of one tab. A page that no tab lists, or a listed one that does not exist, stops the build. */
export function docTabNav(entries: NavEntry[], tab: DocTabKey): NavGroup[] {
  const bySlug = new Map(entries.map((entry) => [entry.slug, entry]));
  const listed = new Set(DOC_TAB_ORDER.flatMap((key) => DOC_TABS[key].groups.flatMap(({ pages }) => pages)));
  const unlisted = entries.filter(({ slug }) => !listed.has(slug)).map(({ slug }) => slug);
  if (unlisted.length > 0) throw new Error(`add ${unlisted.join(', ')} to DOC_TABS in src/lib/versioning.ts`);
  return DOC_TABS[tab].groups.map(({ label, pages }) => ({
    area: tab,
    label,
    items: pages.map((slug) => {
      const entry = bySlug.get(slug);
      if (!entry) throw new Error(`DOC_TABS lists ${slug}, which has no visible page`);
      return entry;
    }),
  }));
}

/** Links to the first pages of the tabs that `tab` leads on to. */
export function onwardNav(entries: NavEntry[], tab: DocTabKey): NavGroup[] {
  const tabs = DOC_TABS[tab].onward ?? [];
  if (tabs.length === 0) return [];
  const items = tabs.map((key) => ({
    slug: key,
    title: DOC_TABS[key].label,
    description: DOC_TABS[key].description,
    area: key,
    order: 0,
    href: sectionLandingHref(docTabNav(entries, key)),
  }));
  return [{ area: tab, label: 'Keep Going', items, onward: true }];
}

export const DOC_GROUP_ORDER = ['start', 'use', 'customize', 'understand'] as const;

export type DocGroup = (typeof DOC_GROUP_ORDER)[number];

export const DOC_GROUP_LABELS: Record<DocGroup, string> = {
  start: 'Getting Started',
  use: 'Use Servo',
  customize: 'Customize Servo',
  understand: 'Understand Servo',
};

export const LEGACY_DOC_GROUP_ORDER = ['concepts', 'architecture'] as const;

export type LegacyDocGroup = (typeof LEGACY_DOC_GROUP_ORDER)[number];

export type AnyDocGroup = DocGroup | LegacyDocGroup;

export const LEGACY_DOC_GROUP_LABELS: Record<LegacyDocGroup, string> = {
  concepts: 'Concepts',
  architecture: 'Architecture',
};

export interface DocLocation {
  section: Section;
  group?: AnyDocGroup;
  slug: string;
  key: string;
}

export function isDocGroup(value: string): value is DocGroup {
  return (DOC_GROUP_ORDER as readonly string[]).includes(value);
}

export function isLegacyDocGroup(value: string): value is LegacyDocGroup {
  return (LEGACY_DOC_GROUP_ORDER as readonly string[]).includes(value);
}

export function isAnyDocGroup(value: string): value is AnyDocGroup {
  return isDocGroup(value) || isLegacyDocGroup(value);
}

export function isSection(value: string): value is Section {
  return (SECTION_ORDER as readonly string[]).includes(value);
}

/** Parses a content-relative doc key such as `start/install` or `reference/servo`. */
export function parseDocKey(docKey: string): DocLocation {
  const clean = docKey.replace(/^\/+|\/+$/g, '');
  if (clean === '' || clean === 'home') {
    return { section: 'docs', slug: 'home', key: 'home' };
  }
  const [first, ...rest] = clean.split('/');
  if (isAnyDocGroup(first) && rest.length > 0) {
    return { section: 'docs', group: first, slug: rest.join('/'), key: clean };
  }
  if (first === 'reference' && rest.length > 0) {
    return { section: first, slug: rest.join('/'), key: clean };
  }
  throw new Error(`content path "${docKey}" must start with start/, use/, customize/, understand/, or reference/`);
}

export function sectionOfKey(docKey: string): Section {
  return parseDocKey(docKey).section;
}

export function sectionHref(version: string, section: Section, current: string): string {
  return version === current ? `/${section}/` : `/v/${version}/${section}/`;
}

export function sectionLandingHref(groups: NavGroup[]): string {
  const first = groups.flatMap((group) => group.items)[0];
  if (!first) throw new Error('section has no pages to land on');
  return first.href;
}

/** Reference pages that have a heading of their own in the sidebar, below the others. */
const REFERENCE_GROUPS: readonly DocTabGroup[] = [
  { label: 'Programmatic Use', pages: ['reference/programmatic-agents', 'reference/programmatic-agents-typescript', 'reference/programmatic-agents-python', 'reference/harness-plugins', 'reference/plugin-sdk'] },
];

/** The current edition's sidebar of Reference, from its top-level entries. A group without a page here is left out. */
export function referenceGroups(items: NavEntry[]): NavGroup[] {
  const own = new Set(REFERENCE_GROUPS.flatMap(({ pages }) => pages));
  const groups = [
    { label: SECTION_LABELS.reference, items: items.filter(({ slug }) => !own.has(slug)) },
    ...REFERENCE_GROUPS.map(({ label, pages }) => ({
      label,
      items: pages.flatMap((page) => items.filter(({ slug }) => slug === page)),
    })),
  ];
  return groups.filter((group) => group.items.length > 0).map((group) => ({ area: 'reference', ...group }));
}

/** Nests entries beneath the closest existing ancestor slug, preserving sorted order. */
export function nestNavEntries(entries: NavEntry[]): NavEntry[] {
  const nodes = new Map(entries.map((entry) => [entry.slug, { ...entry }]));
  const roots: NavEntry[] = [];
  for (const entry of entries) {
    const node = nodes.get(entry.slug)!;
    const parts = entry.slug.split('/');
    let parent: NavEntry | undefined;
    for (let end = parts.length - 1; end > 0; end -= 1) {
      const candidate = nodes.get(parts.slice(0, end).join('/'));
      if (candidate) {
        parent = candidate;
        break;
      }
    }
    if (parent) {
      parent.children = [...(parent.children ?? []), node];
    } else {
      roots.push(node);
    }
  }
  return roots;
}

/** The pages above a page and then the page itself. Empty when the nav leaves the page out. */
export function navPath(groups: NavGroup[], docKey: string): NavEntry[] {
  const search = (items: NavEntry[]): NavEntry[] => {
    for (const item of items) {
      if (item.slug === docKey) return [item];
      const below = search(item.children ?? []);
      if (below.length > 0) return [item, ...below];
    }
    return [];
  };
  return search(groups.flatMap((group) => group.items));
}

export interface Crumb {
  name: string;
  href: string;
}

/** A section root only redirects, so its crumb is its first page, unless the path already has that page. */
export function breadcrumbs(groups: NavGroup[], label: string, docKey: string): Crumb[] {
  const path = navPath(groups, docKey).map(({ title, href }) => ({ name: title, href }));
  const landing = sectionLandingHref(groups);
  if (path.length === 0 || path.some(({ href }) => href === landing)) return path;
  return [{ name: label, href: landing }, ...path];
}

/** Returns the URL segment for a doc key; the `start` group is omitted from its public path. */
export function docRouteSlug(docKey: string): string {
  const location = parseDocKey(docKey);
  if (location.section === 'docs') {
    return location.group === 'start' ? location.slug : `${location.group}/${location.slug}`;
  }
  return location.slug;
}

export function routeForVersion(manifest: Manifest, version: string, docKey: string): string {
  const clean = docKey.replace(/^\/+|\/+$/g, '');
  if (clean === '' || clean === 'home') return versionRoot(manifest, version);
  parseDocKey(clean);
  const release = assertKnownVersion(manifest, version);
  if (release.version !== manifest.current && !release.archived) {
    throw new Error(`version ${version} is neither current nor archived; archive it before publishing`);
  }
  const location = parseDocKey(clean);
  const currentPath =
    location.section === 'docs' ? `/docs/${docRouteSlug(clean)}/` : `/${location.section}/${location.slug}/`;
  if (version === manifest.current) return currentPath;
  return `/v/${version}${currentPath}`;
}

export function versionRoot(manifest: Manifest, version: string): string {
  assertKnownVersion(manifest, version);
  if (version === manifest.current) return '/docs/';
  return `/v/${version}/`;
}

const VERSION_RE = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;

export function validateManifest(manifest: Manifest): Manifest {
  if (!manifest || typeof manifest.current !== 'string' || !Array.isArray(manifest.releases)) {
    throw new Error('versions.json must have a current version and a releases array');
  }
  if (!VERSION_RE.test(manifest.current)) {
    throw new Error(`versions.json current version "${manifest.current}" is not a semver version`);
  }
  const seen = new Set<string>();
  for (const release of manifest.releases) {
    if (!VERSION_RE.test(release.version)) {
      throw new Error(`versions.json release "${release.version}" is not a semver version`);
    }
    if (seen.has(release.version)) {
      throw new Error(`versions.json lists ${release.version} twice`);
    }
    seen.add(release.version);
  }
  if (isPrerelease(manifest.current)) {
    throw new Error(`versions.json current version "${manifest.current}" is a release candidate; keep the latest stable release`);
  }
  const current = manifest.releases.find((release) => release.version === manifest.current);
  if (!current) throw new Error(`versions.json has no release entry for current ${manifest.current}`);
  return manifest;
}

export function currentRelease(manifest: Manifest): Release {
  const release = manifest.releases.find((entry) => entry.version === manifest.current);
  if (!release) throw new Error(`unknown current version ${manifest.current}`);
  return release;
}

export function archivedReleases(manifest: Manifest): Release[] {
  return manifest.releases
    .filter((release) => release.archived && release.version !== manifest.current)
    .sort((a, b) => compareVersions(b.version, a.version));
}

export function allReleases(manifest: Manifest): Release[] {
  return [...manifest.releases].sort((a, b) => compareVersions(b.version, a.version));
}

export function compareVersions(a: string, b: string): number {
  const split = (value: string) => {
    const [core, ...rest] = value.split('-');
    const numbers = core.split('.').map((part) => Number(part) || 0);
    return { numbers: [numbers[0] ?? 0, numbers[1] ?? 0, numbers[2] ?? 0], pre: rest.join('-') };
  };
  const left = split(a);
  const right = split(b);
  for (let index = 0; index < 3; index += 1) {
    const delta = left.numbers[index] - right.numbers[index];
    if (delta !== 0) return delta;
  }
  if (left.pre === right.pre) return 0;
  if (left.pre === '') return 1;
  if (right.pre === '') return -1;
  return left.pre.localeCompare(right.pre, undefined, { numeric: true });
}

export function isPrerelease(version: string): boolean {
  return version.includes('-');
}

/** The release a candidate leads to: `0.20.0` for `0.20.0-rc.1`. */
export function stableOf(version: string): string {
  return version.split('-')[0];
}

/** Candidates of a release that is still to come, newest first. */
export function upcomingCandidates(manifest: Manifest): Release[] {
  return allReleases(manifest).filter(
    ({ version }) => isPrerelease(version) && compareVersions(stableOf(version), manifest.current) > 0,
  );
}

/** Candidates that led to a release, oldest first. */
export function candidatesOf(manifest: Manifest, version: string): Release[] {
  return allReleases(manifest)
    .filter((release) => isPrerelease(release.version) && stableOf(release.version) === version)
    .reverse();
}

export function isCurrent(manifest: Manifest, version: string): boolean {
  return manifest.current === version;
}

export function assertKnownVersion(manifest: Manifest, version: string): Release {
  const release = manifest.releases.find((entry) => entry.version === version);
  if (!release) throw new Error(`version ${version} is not listed in versions.json`);
  return release;
}

export function baseForVersion(manifest: Manifest, version: string): string {
  const release = assertKnownVersion(manifest, version);
  if (release.version === manifest.current) return '/docs/';
  if (!release.archived) throw new Error(`version ${version} is neither current nor archived; archive it before publishing`);
  return `/v/${version}/`;
}

export function routeFor(base: string, slug: string): string {
  const clean = slug.replace(/^\/+|\/+$/g, '');
  if (clean === '' || clean === 'home') return base;
  return `${base}${clean}/`;
}

export function normalizeSlug(slug: string | undefined): string {
  if (!slug) return 'home';
  const clean = slug.replace(/^\/+|\/+$/g, '');
  return clean === '' ? 'home' : clean;
}

export function versionedEntryId(version: string, slug: string): string {
  return `${version}/${normalizeSlug(slug)}`;
}

export function parseVersionedEntryId(id: string): { version: string; slug: string } {
  const [version, ...rest] = id.split('/');
  if (!version || rest.length === 0) throw new Error(`versioned entry id "${id}" has no slug`);
  return { version, slug: rest.join('/') };
}

export function switchVersionTarget(
  manifest: Manifest,
  targetVersion: string,
  docKey: string,
  targetKeys: Iterable<string>,
): string {
  const clean = docKey.replace(/^\/+|\/+$/g, '');
  if (clean === '' || clean === 'home') return versionRoot(manifest, targetVersion);
  const available = new Set(targetKeys);
  if (!available.has(clean)) return versionRoot(manifest, targetVersion);
  return routeForVersion(manifest, targetVersion, clean);
}


export interface VersionOption {
  version: string;
  label: string;
  href: string;
  current: boolean;
  fallback: boolean;
}

export function versionOptions(
  manifest: Manifest,
  activeVersion: string,
  docKey: string,
  slugs: Map<string, Set<string>>,
): VersionOption[] {
  const clean = docKey.replace(/^\/+|\/+$/g, '');
  const hasPage = clean !== '' && clean !== 'home';
  const releases = [...manifest.releases].sort((a, b) => {
    if (a.version === manifest.current) return -1;
    if (b.version === manifest.current) return 1;
    return compareVersions(b.version, a.version);
  });
  return releases
    .filter((release) => release.version === manifest.current || release.archived)
    .filter((release) => !isPrerelease(release.version) || release.version === activeVersion)
    .map((release) => {
      const targetSlugs = new Set(slugs.get(release.version) ?? []);
      return {
        version: release.version,
        label: release.version === manifest.current ? `${release.version} (latest)` : release.version,
        href: switchVersionTarget(manifest, release.version, clean, targetSlugs),
        current: release.version === activeVersion,
        fallback: hasPage && !targetSlugs.has(clean),
      };
    });
}

export function changelogAnchor(version: string): string {
  return `v${version.replace(/[^0-9A-Za-z]+/g, '-').replace(/-+$/g, '')}`;
}

/** The page that holds the notes of one release. */
export function releaseNotesHref(version: string): string {
  return `/changelog/${version}/`;
}

/** The crate that plugins are written with. Up to 0.34 it was `servo-agent-sdk`. */
export function pluginSdkCrate(version: string): string {
  const [major = 0, minor = 0] = version.split(/[.-]/).map(Number);
  return major === 0 && minor <= 34 ? 'servo-agent-sdk' : 'servo-agent-plugin-sdk';
}

export function docsRsUrl(version: string): string {
  const name = pluginSdkCrate(version);
  return `https://docs.rs/${name}/${version}/${name.replaceAll('-', '_')}/`;
}

export function docsRsAvailable(release: Release): boolean {
  return release.cratesPublished === true;
}

/** Adds the published Rust API reference as the last Servo SDK sidebar link. */
export function appendPluginSdkApiLink(items: NavEntry[], release: Release): NavEntry[] {
  if (!docsRsAvailable(release)) return items;
  const link: NavEntry = {
    slug: 'reference/plugin-sdk/rust-api',
    title: 'Rust API',
    description: `Rust API reference for ${pluginSdkCrate(release.version)} ${release.version} on docs.rs.`,
    area: 'reference',
    order: Number.MAX_SAFE_INTEGER,
    href: docsRsUrl(release.version),
    external: true,
  };
  return items.map((item) =>
    item.slug === 'reference/plugin-sdk'
      ? { ...item, children: [...(item.children ?? []), link] }
      : item,
  );
}

export function releaseLabel(manifest: Manifest, release: Release): string {
  return release.version === manifest.current ? `${release.version} (latest)` : release.version;
}

/** The releases of the changelog by month, newest first, as its sidebar lists them. */
export function changelogNav(releases: { version: string; date: string }[]): NavGroup[] {
  const format = (date: string, options: Intl.DateTimeFormatOptions) =>
    new Date(`${date}T00:00:00Z`).toLocaleDateString('en-US', { timeZone: 'UTC', ...options });
  const groups: NavGroup[] = [];
  const sorted = releases
    .filter(({ version }) => !isPrerelease(version))
    .sort((a, b) => compareVersions(b.version, a.version));
  for (const [order, { version, date }] of sorted.entries()) {
    const label = format(date, { month: 'long', year: 'numeric' });
    if (groups.at(-1)?.label !== label) groups.push({ area: CHANGELOG_AREA.key, label, items: [] });
    groups.at(-1)?.items.push({
      slug: version,
      title: version,
      description: '',
      area: CHANGELOG_AREA.key,
      order,
      href: releaseNotesHref(version),
      note: format(date, { month: 'short', day: 'numeric' }),
    });
  }
  return groups;
}

export function formatDate(iso: string): string {
  const match = iso.match(/^(\d{4})-(\d{2})-(\d{2})$/);
  if (!match) return iso;
  const [, year, month, day] = match;
  const months = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
  return `${months[Number(month) - 1]} ${Number(day)}, ${year}`;
}

export function sortNavEntries<T extends { order: number; title: string }>(entries: T[]): T[] {
  return [...entries].sort((a, b) => a.order - b.order || a.title.localeCompare(b.title));
}

export function groupNav(entries: NavEntry[]): NavGroup[] {
  const groups: NavGroup[] = [];
  for (const group of DOC_GROUP_ORDER) {
    const items = entries.filter((entry) => entry.area === group).sort((a, b) => a.order - b.order || a.title.localeCompare(b.title));
    if (items.length > 0) groups.push({ area: group, label: DOC_GROUP_LABELS[group], items });
  }
  for (const group of LEGACY_DOC_GROUP_ORDER) {
    const items = entries.filter((entry) => entry.area === group).sort((a, b) => a.order - b.order || a.title.localeCompare(b.title));
    if (items.length > 0) groups.push({ area: group, label: LEGACY_DOC_GROUP_LABELS[group], items });
  }
  for (const section of SECTION_ORDER) {
    const items = entries.filter((entry) => entry.area === section).sort((a, b) => a.order - b.order || a.title.localeCompare(b.title));
    if (items.length > 0) groups.push({ area: section, label: SECTION_LABELS[section], items });
  }
  return groups;
}
