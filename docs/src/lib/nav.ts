import { getCollection, type CollectionEntry } from 'astro:content';
import { manifest } from './site';
import { archivesEnabled } from './build-mode';
import {
  archivedReleases,
  CHANGELOG_AREA,
  compareVersions,
  DOC_GROUP_LABELS,
  DOC_GROUP_ORDER,
  groupNav,
  parseDocKey,
  parseVersionedEntryId,
  nestNavEntries,
  routeForVersion,
  SECTION_DESCRIPTIONS,
  SECTION_ICONS,
  SECTION_LABELS,
  SECTION_ORDER,
  SECTION_TONES,
  sectionHref,
  sectionLandingHref,
  sectionOfKey,
  switchVersionTarget,
  type DocGroup,
  type IconTone,
  type Manifest,
  type NavEntry,
  type NavGroup,
  type Section,
} from './versioning';

export type DocEntry = CollectionEntry<'latest'> | CollectionEntry<'versioned'>;

export async function latestEntries(): Promise<CollectionEntry<'latest'>[]> {
  return getCollection('latest');
}

export async function versionEntries(version: string): Promise<CollectionEntry<'versioned'>[]> {
  if (!archivesEnabled) return [];
  if (!archivedReleases(manifest).some((release) => release.version === version)) return [];
  const entries = await getCollection('versioned');
  return entries.filter((entry) => parseVersionedEntryId(entry.id).version === version);
}

export function docKeyOf(entry: DocEntry): string {
  if ('collection' in entry && entry.collection === 'latest') {
    return entry.id.replace(/^\/+|\/+$/g, '');
  }
  return parseVersionedEntryId(entry.id).slug.replace(/^\/+|\/+$/g, '');
}

export function slugOf(entry: DocEntry): string {
  return docKeyOf(entry);
}

export function sectionEntries(entries: DocEntry[], section: Section): DocEntry[] {
  return entries.filter((entry) => sectionOfKey(docKeyOf(entry)) === section);
}

export function sectionNavGroups(entries: DocEntry[], version: string, section: Section): NavGroup[] {
  const items: NavEntry[] = sectionEntries(entries, section)
    .filter((entry) => !entry.data.hidden)
    .map((entry) => {
      const key = docKeyOf(entry);
      const location = parseDocKey(key);
      const area = section === 'docs' ? (location.group ?? 'start') : section;
      return {
        slug: key,
        title: entry.data.title,
        description: entry.data.description,
        area,
        order: entry.data.order,
        href: routeForVersion(manifest, version, key),
      };
    });
  if (section === 'docs') return groupNav(items);
  if (items.length === 0) return [];
  const sorted = [...items].sort((a, b) => a.order - b.order || a.title.localeCompare(b.title));
  return [{ area: section, label: SECTION_LABELS[section], items: nestNavEntries(sorted) }];
}

export function flattenedNav(groups: NavGroup[]): NavEntry[] {
  const flatten = (items: NavEntry[]): NavEntry[] =>
    items.flatMap((item) => [item, ...flatten(item.children ?? [])]);
  return groups.flatMap((group) => flatten(group.items));
}

export function neighbours(groups: NavGroup[], docKey: string): { previous?: NavEntry; next?: NavEntry } {
  const items = flattenedNav(groups);
  const index = items.findIndex((item) => item.slug === docKey);
  if (index < 0) return {};
  return {
    previous: index > 0 ? items[index - 1] : undefined,
    next: index < items.length - 1 ? items[index + 1] : undefined,
  };
}

export async function slugsByVersion(): Promise<Map<string, Set<string>>> {
  const map = new Map<string, Set<string>>();
  const latest = await getCollection('latest');
  map.set(manifest.current, new Set(latest.map((entry) => docKeyOf(entry))));
  if (archivesEnabled && archivedReleases(manifest).length > 0) {
    const versioned = await getCollection('versioned');
    for (const entry of versioned) {
      const { version, slug } = parseVersionedEntryId(entry.id);
      if (version === manifest.current) continue;
      const set = map.get(version) ?? new Set<string>();
      set.add(slug);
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
  docKey: string,
  slugs: Map<string, Set<string>>,
): VersionOption[] {
  const releases = [...manifest.releases].sort((a, b) => {
    if (a.version === manifest.current) return -1;
    if (b.version === manifest.current) return 1;
    return compareVersions(b.version, a.version);
  });
  return releases
    .filter((release) => release.version === manifest.current || (archivesEnabled && release.archived))
    .map((release) => ({
      version: release.version,
      label: release.version === manifest.current ? `${release.version} (latest)` : release.version,
      href: switchVersionTarget(manifest, release.version, docKey, slugs.get(release.version) ?? []),
      current: release.version === activeVersion,
    }));
}

export type AreaKey = Section | typeof CHANGELOG_AREA.key;

export interface AreaLink {
  key: AreaKey;
  label: string;
  icon: string;
  description: string;
  href: string;
  tone: IconTone;
}

export async function docsAreaLinks(version: string = manifest.current): Promise<AreaLink[]> {
  const entries = await latestEntries();
  const sections: AreaLink[] = SECTION_ORDER.map((section) => {
    const groups = sectionNavGroups(entries, version, section);
    const href = groups.length > 0 ? sectionLandingHref(groups) : sectionHref(version, section, manifest.current);
    return {
      key: section,
      label: SECTION_LABELS[section],
      icon: SECTION_ICONS[section],
      description: SECTION_DESCRIPTIONS[section],
      href,
      tone: SECTION_TONES[section],
    };
  });
  return [...sections, { ...CHANGELOG_AREA, href: '/changelog/' }];
}

export function activeArea(docKey: string | undefined): Section | undefined {
  if (!docKey || docKey === 'home') return undefined;
  try {
    return sectionOfKey(docKey);
  } catch {
    return undefined;
  }
}

export function activeGroup(docKey: string | undefined): DocGroup | undefined {
  if (!docKey || docKey === 'home') return undefined;
  return parseDocKey(docKey).group;
}

export function baseFor(_manifest: Manifest, version: string): string {
  return version === manifest.current ? '/docs/' : `/v/${version}/`;
}

export function validateVersionedContent(entries: CollectionEntry<'versioned'>[]): void {
  if (!archivesEnabled) return;
  const { releases, current } = manifest;
  const archived = new Set(releases.filter((release) => release.archived).map((release) => release.version));
  const published = new Set([...archived].filter((version) => version !== current));
  const seen = new Set<string>();
  for (const entry of entries) {
    const { version, slug } = parseVersionedEntryId(entry.id);
    if (!archived.has(version)) {
      throw new Error(`content/versions/${version} is not an archived release in versions.json`);
    }
    parseDocKey(slug);
    seen.add(version);
  }
  for (const version of published) {
    if (!seen.has(version)) {
      throw new Error(`versions.json archives ${version} but content/versions/${version} has no pages`);
    }
  }
}

export { DOC_GROUP_LABELS, DOC_GROUP_ORDER, SECTION_LABELS, SECTION_ORDER };
