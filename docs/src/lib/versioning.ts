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
}

export interface NavGroup {
  area: string;
  label: string;
  items: NavEntry[];
}

export const AREA_ORDER = ['start', 'concepts', 'builders', 'guides', 'recipes', 'reference'] as const;

export const AREA_LABELS: Record<string, string> = {
  start: 'Start here',
  concepts: 'Concepts',
  builders: 'Builders',
  guides: 'Guides',
  recipes: 'Recipes',
  reference: 'Reference',
};

export const AREA_SHORT_LABELS: Record<string, string> = {
  start: 'Start',
  concepts: 'Concepts',
  builders: 'Builders',
  guides: 'Guides',
  recipes: 'Recipes',
  reference: 'Reference',
};

export const AREA_ICONS: Record<string, string> = {
  start: 'rocket',
  concepts: 'compass',
  builders: 'code',
  guides: 'book',
  recipes: 'tools',
  reference: 'list-details',
};

export const AREA_DESCRIPTIONS: Record<string, string> = {
  start: 'Install Servo, connect a provider, and run your first session.',
  concepts: 'Sessions, the bash tool, providers, config, and plugins.',
  builders: 'The fixed loop, crate boundaries, event log, and plugin SDK.',
  guides: 'Walkthroughs for providers, headless scripts, hooks, and plugins.',
  recipes: 'Copy-paste configs, scripts, and common tasks.',
  reference: 'CLI commands, config keys, protocol formats, and SDK API.',
};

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
  slug: string,
  targetSlugs: Iterable<string>,
): string {
  const base = baseForVersion(manifest, targetVersion);
  const clean = normalizeSlug(slug);
  if (clean === 'home') return base;
  const available = new Set(targetSlugs);
  return routeFor(base, available.has(clean) ? clean : 'home');
}

export function changelogHref(version: string): string {
  return `/changelog/#${changelogAnchor(version)}`;
}

export function changelogAnchor(version: string): string {
  return `v${version.replace(/[^0-9A-Za-z]+/g, '-').replace(/-+$/g, '')}`;
}

export function docsRsUrl(version: string): string {
  return `https://docs.rs/servo-agent-sdk/${version}/servo_agent_sdk/`;
}

export function docsRsAvailable(release: Release): boolean {
  return release.cratesPublished === true;
}

export function releaseLabel(manifest: Manifest, release: Release): string {
  return release.version === manifest.current ? `Latest (${release.version})` : release.version;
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
  for (const area of AREA_ORDER) {
    const items = entries.filter((entry) => entry.area === area).sort((a, b) => a.order - b.order || a.title.localeCompare(b.title));
    if (items.length > 0) groups.push({ area, label: AREA_LABELS[area], items });
  }
  return groups;
}
