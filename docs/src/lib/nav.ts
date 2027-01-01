import { getCollection, type CollectionEntry } from 'astro:content';
import { manifest } from './site';
import { archivesEnabled } from './build-mode';
import { llmsIndexes, type LlmsIndexes } from './llms';
import {
  appendPluginSdkApiLink,
  archivedReleases,
  assertKnownVersion,
  CHANGELOG_AREA,
  DOC_TAB_ORDER,
  DOC_TABS,
  docTabNav,
  onwardNav,
  groupNav,
  parseDocKey,
  parseVersionedEntryId,
  nestNavEntries,
  referenceGroups,
  routeForVersion,
  SECTION_DESCRIPTIONS,
  SECTION_ICONS,
  SECTION_LABELS,
  SECTION_TONES,
  sectionLandingHref,
  sectionOfKey,
  versionOptions as allVersionOptions,
  type DocTabKey,
  type IconTone,
  type Manifest,
  type NavEntry,
  type NavGroup,
  type Section,
  type VersionOption,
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

function sectionNavEntries(entries: DocEntry[], version: string, section: Section): NavEntry[] {
  return sectionEntries(entries, section)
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
}

export interface DocTabNavigation {
  /** What the sidebar shows, with its links to other tabs. */
  sidebar: NavGroup[];
  /** The pages of every tab in reading order, for the links to the previous and next page. */
  reading: NavGroup[];
}

/** The navigation of one tab of the current edition. */
export function docTabNavigation(entries: DocEntry[], tab: DocTabKey): DocTabNavigation {
  const items = sectionNavEntries(entries, manifest.current, 'docs');
  return {
    sidebar: [...docTabNav(items, tab), ...onwardNav(items, tab)],
    reading: DOC_TAB_ORDER.flatMap((key) => docTabNav(items, key)),
  };
}

export function sectionNavGroups(entries: DocEntry[], version: string, section: Section): NavGroup[] {
  const items = sectionNavEntries(entries, version, section);
  if (section === 'docs') return groupNav(items);
  if (items.length === 0) return [];
  const sorted = [...items].sort((a, b) => a.order - b.order || a.title.localeCompare(b.title));
  const release = assertKnownVersion(manifest, version);
  const nested = nestNavEntries(sorted);
  const withSdkApi = appendPluginSdkApiLink(nested, release);
  // An archived edition keeps one list, as its guides keep one sidebar.
  if (version === manifest.current) return referenceGroups(withSdkApi);
  return [{ area: section, label: SECTION_LABELS[section], items: withSdkApi }];
}

/** The parts of the current manual, as `/llms.txt` lists them. */
export async function manualIndexes(): Promise<LlmsIndexes> {
  const entries = await latestEntries();
  return llmsIndexes(
    docTabNavigation(entries, 'start').reading,
    sectionNavGroups(entries, manifest.current, 'reference'),
  );
}

export function flattenedNav(groups: NavGroup[]): NavEntry[] {
  const flatten = (items: NavEntry[]): NavEntry[] =>
    items.flatMap((item) =>
      item.external ? [] : [item, ...flatten(item.children ?? [])],
    );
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

export type { VersionOption };

/** The version switcher's options, offering archives only in a build that renders them. */
export function versionOptions(
  manifest: Manifest,
  activeVersion: string,
  docKey: string,
  slugs: Map<string, Set<string>>,
): VersionOption[] {
  const releases = manifest.releases.filter(
    (release) => release.version === manifest.current || archivesEnabled,
  );
  return allVersionOptions({ ...manifest, releases }, activeVersion, docKey, slugs);
}

export type AreaKey = DocTabKey | 'reference' | typeof CHANGELOG_AREA.key;

export interface AreaLink {
  key: AreaKey;
  label: string;
  icon: string;
  description: string;
  href: string;
  tone: IconTone;
}

/** The topbar's links, which always lead to the current edition. */
export async function docsAreaLinks(): Promise<AreaLink[]> {
  const entries = await latestEntries();
  const tabs = DOC_TAB_ORDER.map((key) => {
    const { label, icon, description, tone } = DOC_TABS[key];
    return { key, label, icon, description, tone, href: sectionLandingHref(docTabNavigation(entries, key).sidebar) };
  });
  const reference: AreaLink = {
    key: 'reference',
    label: SECTION_LABELS.reference,
    icon: SECTION_ICONS.reference,
    description: SECTION_DESCRIPTIONS.reference,
    href: sectionLandingHref(sectionNavGroups(entries, manifest.current, 'reference')),
    tone: SECTION_TONES.reference,
  };
  return [...tabs, reference, { ...CHANGELOG_AREA, href: '/changelog/' }];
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
