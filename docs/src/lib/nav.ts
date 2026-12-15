import { getCollection, type CollectionEntry } from 'astro:content';
import { manifest } from './site';
import {
  archivedReleases,
  baseForVersion,
  compareVersions,
  groupNav,
  normalizeSlug,
  parseVersionedEntryId,
  AREA_DESCRIPTIONS,
  AREA_ICONS,
  AREA_SHORT_LABELS,
  routeFor,
  switchVersionTarget,
  type Manifest,
  type NavEntry,
  type NavGroup,
} from './versioning';

export type DocEntry = CollectionEntry<'latest'> | CollectionEntry<'versioned'>;

export async function latestEntries(): Promise<CollectionEntry<'latest'>[]> {
  const entries = await getCollection('latest');
  return entries;
}

export async function versionEntries(version: string): Promise<CollectionEntry<'versioned'>[]> {
  if (!archivedReleases(manifest).some((release) => release.version === version)) return [];
  const entries = await getCollection('versioned');
  return entries.filter((entry) => parseVersionedEntryId(entry.id).version === version);
}

export function slugOf(entry: DocEntry): string {
  if ('collection' in entry && entry.collection === 'latest') {
    return normalizeSlug(entry.id);
  }
  return normalizeSlug(parseVersionedEntryId(entry.id).slug);
}

export function navGroups(entries: DocEntry[], base: string): NavGroup[] {
  const items: NavEntry[] = entries
    .filter((entry) => entry.data.area !== 'home')
    .map((entry) => {
      const slug = slugOf(entry);
      return {
        slug,
        title: entry.data.title,
        description: entry.data.description,
        area: entry.data.area,
        order: entry.data.order,
        href: routeFor(base, slug),
      };
    });
  return groupNav(items);
}

export function flattenedNav(groups: NavGroup[]): NavEntry[] {
  return groups.flatMap((group) => group.items);
}

export function neighbours(groups: NavGroup[], slug: string): { previous?: NavEntry; next?: NavEntry } {
  const items = flattenedNav(groups);
  const index = items.findIndex((item) => item.slug === slug);
  if (index < 0) return {};
  return {
    previous: index > 0 ? items[index - 1] : undefined,
    next: index < items.length - 1 ? items[index + 1] : undefined,
  };
}

export async function slugsByVersion(manifest: Manifest): Promise<Map<string, Set<string>>> {
  const map = new Map<string, Set<string>>();
  const latest = await getCollection('latest');
  map.set(manifest.current, new Set(latest.map((entry) => normalizeSlug(entry.id))));
  if (archivedReleases(manifest).length > 0) {
    const versioned = await getCollection('versioned');
    for (const entry of versioned) {
      const { version, slug } = parseVersionedEntryId(entry.id);
      if (version === manifest.current) continue;
      const set = map.get(version) ?? new Set<string>();
      set.add(normalizeSlug(slug));
      map.set(version, set);
    }
  }
  return map;
}

export interface VersionOption {
  version: string;
  label: string;
  href: string;
  current: boolean;
}

export function versionOptions(
  manifest: Manifest,
  activeVersion: string,
  slug: string,
  slugs: Map<string, Set<string>>,
): VersionOption[] {
  const releases = [...manifest.releases].sort((a, b) => {
    if (a.version === manifest.current) return -1;
    if (b.version === manifest.current) return 1;
    return compareVersions(b.version, a.version);
  });
  return releases
    .filter((release) => release.version === manifest.current || release.archived)
    .map((release) => ({
      version: release.version,
      label: release.version === manifest.current ? `Latest (${release.version})` : release.version,
      href: switchVersionTarget(manifest, release.version, slug, slugs.get(release.version) ?? []),
      current: release.version === activeVersion,
    }));
}

export interface AreaLink {
  area: string;
  label: string;
  icon: string;
  description: string;
  href: string;
}

export async function docsAreaLinks(): Promise<AreaLink[]> {
  const entries = await latestEntries();
  const base = baseForVersion(manifest, manifest.current);
  return navGroups(entries, base).map((group) => ({
    area: group.area,
    label: AREA_SHORT_LABELS[group.area] ?? group.label,
    icon: AREA_ICONS[group.area] ?? 'file-text',
    description: AREA_DESCRIPTIONS[group.area] ?? '',
    href: group.items[0]?.href ?? base,
  }));
}

export function activeArea(groups: NavGroup[], slug: string): string | undefined {
  return groups.find((group) => group.items.some((item) => item.slug === slug))?.area;
}

export function baseFor(manifest: Manifest, version: string): string {
  return baseForVersion(manifest, version);
}

export function validateVersionedContent(entries: CollectionEntry<'versioned'>[]): void {
  const { releases, current } = manifest;
  const archived = new Set(releases.filter((release) => release.archived).map((release) => release.version));
  const published = new Set([...archived].filter((version) => version !== current));
  const seen = new Set<string>();
  for (const entry of entries) {
    const { version } = parseVersionedEntryId(entry.id);
    if (!archived.has(version)) {
      throw new Error(`content/versions/${version} is not an archived release in versions.json`);
    }
    seen.add(version);
  }
  for (const version of published) {
    if (!seen.has(version)) {
      throw new Error(`versions.json archives ${version} but content/versions/${version} has no pages`);
    }
  }
}
