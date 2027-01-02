import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import test from 'node:test';
import {
  allReleases,
  archivedReleases,
  assertKnownVersion,
  appendPluginSdkApiLink,
  baseForVersion,
  breadcrumbs,
  candidatesOf,
  changelogAnchor,
  changelogNav,
  compareVersions,
  docsRsAvailable,
  docsRsUrl,
  DOC_GROUP_LABELS,
  DOC_TAB_ORDER,
  DOC_TABS,
  docTabNav,
  docTabOf,
  onwardNav,
  DOC_GROUP_ORDER,
  docRouteSlug,
  groupNav,
  navPath,
  nestNavEntries,
  referenceGroups,
  parseDocKey,
  parseVersionedEntryId,
  sectionLandingHref,
  routeFor,
  routeForVersion,
  switchVersionTarget,
  validateManifest,
  versionedEntryId,
  upcomingCandidates,
  versionOptions,
} from '../src/lib/versioning.ts';
import { rehypeDocEnhance, remarkVersionLinks } from '../src/lib/markdown.ts';

const manifest = {
  current: '0.2.0',
  releases: [
    { version: '0.1.0', released: '2026-01-01', archived: true, cratesPublished: true },
    { version: '0.2.0', released: '2026-06-01', archived: false, cratesPublished: false },
  ],
};

test('shipped manifest is valid', () => {
  const shipped = JSON.parse(readFileSync(new URL('../versions.json', import.meta.url), 'utf8'));
  assert.equal(validateManifest(shipped), shipped);
});

test('validateManifest rejects duplicate, bad, and missing-current entries', () => {
  assert.throws(() => validateManifest({ ...manifest, current: '1.0' }), /semver/);
  assert.throws(
    () =>
      validateManifest({
        current: '0.2.0',
        releases: [...manifest.releases, manifest.releases[1]],
      }),
    /twice/,
  );
  assert.equal(
    validateManifest({
      current: '0.1.0',
      releases: [{ ...manifest.releases[0] }],
    }).current,
    '0.1.0',
  );
  assert.throws(
    () => validateManifest({ current: '9.0.0', releases: manifest.releases }),
    /no release entry/,
  );
});

test('current, archived, and all releases sort newest first', () => {
  assert.deepEqual(archivedReleases(manifest).map((r) => r.version), ['0.1.0']);
  assert.deepEqual(allReleases(manifest).map((r) => r.version), ['0.2.0', '0.1.0']);
  assert.ok(compareVersions('0.2.0', '0.10.0') < 0);
  assert.ok(compareVersions('1.0.0', '1.0.0-rc.1') > 0);
});

test('baseForVersion routes current to /docs and archives to /v/<version>', () => {
  assert.equal(baseForVersion(manifest, '0.2.0'), '/docs/');
  assert.equal(baseForVersion(manifest, '0.1.0'), '/v/0.1.0/');
  assert.throws(() => baseForVersion(manifest, '0.3.0'), /not listed in versions\.json/);
  assert.throws(() => assertKnownVersion(manifest, '9.9.9'), /not listed in versions\.json/);
});

test('an archived snapshot of the current release stays current until a successor is named', () => {
  const snapshot = {
    ...manifest,
    current: '0.2.0',
    releases: [
      manifest.releases[0],
      { ...manifest.releases[1], archived: true },
    ],
  };
  assert.equal(validateManifest(snapshot), snapshot);
  assert.equal(baseForVersion(snapshot, '0.2.0'), '/docs/');
  assert.deepEqual(archivedReleases(snapshot).map((r) => r.version), ['0.1.0']);
});

test('routeFor handles home and nested slugs', () => {
  assert.equal(routeFor('/docs/', 'home'), '/docs/');
  assert.equal(routeFor('/docs/', ''), '/docs/');
  assert.equal(routeFor('/docs/', 'use/sessions'), '/docs/use/sessions/');
  assert.equal(routeFor('/docs/', 'customize/skills'), '/docs/customize/skills/');
  assert.equal(routeFor('/v/0.1.0/', 'reference/servo'), '/v/0.1.0/reference/servo/');
  assert.equal(routeFor('/docs/', 'concepts/sessions'), '/docs/concepts/sessions/');
});

test('getting started routes omit the start group and other groups keep their path', () => {
  assert.equal(docRouteSlug('start/install'), 'install');
  assert.equal(docRouteSlug('use/sessions'), 'use/sessions');
  assert.equal(docRouteSlug('customize/skills'), 'customize/skills');
  assert.equal(docRouteSlug('understand/how-a-turn-works'), 'understand/how-a-turn-works');
  assert.equal(docRouteSlug('reference/servo'), 'servo');
  assert.equal(docRouteSlug('concepts/sessions'), 'concepts/sessions');
  assert.equal(docRouteSlug('architecture/agent-loop'), 'architecture/agent-loop');
  assert.equal(routeForVersion(manifest, '0.2.0', 'start/install'), '/docs/install/');
  assert.equal(routeForVersion(manifest, '0.1.0', 'start/install'), '/v/0.1.0/docs/install/');
  assert.equal(routeForVersion(manifest, '0.2.0', 'use/sessions'), '/docs/use/sessions/');
  assert.equal(routeForVersion(manifest, '0.2.0', 'customize/mcp'), '/docs/customize/mcp/');
  assert.equal(routeForVersion(manifest, '0.2.0', 'understand/sessions-and-memory'), '/docs/understand/sessions-and-memory/');
  assert.equal(routeForVersion(manifest, '0.2.0', 'reference/architecture/agent-loop'), '/reference/architecture/agent-loop/');
  assert.equal(routeForVersion(manifest, '0.1.0', 'concepts/sessions'), '/v/0.1.0/docs/concepts/sessions/');
  assert.equal(routeForVersion(manifest, '0.2.0', 'reference/servo'), '/reference/servo/');
});

test('doc groups have the approved reading order and labels', () => {
  assert.deepEqual([...DOC_GROUP_ORDER], ['start', 'use', 'customize', 'understand']);
  assert.deepEqual(
    DOC_GROUP_ORDER.map((group) => DOC_GROUP_LABELS[group]),
    ['Getting Started', 'Use Servo', 'Customize Servo', 'Understand Servo'],
  );
  assert.deepEqual(parseDocKey('understand/how-a-turn-works'), {
    section: 'docs',
    group: 'understand',
    slug: 'how-a-turn-works',
    key: 'understand/how-a-turn-works',
  });
  assert.deepEqual(parseDocKey('concepts/sessions'), {
    section: 'docs',
    group: 'concepts',
    slug: 'sessions',
    key: 'concepts/sessions',
  });
  assert.deepEqual(parseDocKey('reference/architecture/agent-loop'), {
    section: 'reference',
    slug: 'architecture/agent-loop',
    key: 'reference/architecture/agent-loop',
  });
  assert.throws(() => parseDocKey('notes/session'), /understand/);
});

test('navigation groups current docs first and keeps legacy archived groups last', () => {
  const entry = (slug, area, order) => ({ slug, title: slug, description: '', area, order, href: `/${slug}/` });
  const groups = groupNav([
    entry('understand/plugins-and-extensions', 'understand', 40),
    entry('start/install', 'start', 10),
    entry('architecture/agent-loop', 'architecture', 10),
    entry('use/sessions', 'use', 10),
    entry('concepts/sessions', 'concepts', 10),
    entry('customize/skills', 'customize', 21),
  ]);
  assert.deepEqual(
    groups.map((group) => [group.area, group.label]),
    [
      ['start', 'Getting Started'],
      ['use', 'Use Servo'],
      ['customize', 'Customize Servo'],
      ['understand', 'Understand Servo'],
      ['concepts', 'Concepts'],
      ['architecture', 'Architecture'],
    ],
  );
});

const tabEntries = DOC_TAB_ORDER.flatMap((tab) =>
  DOC_TABS[tab].groups.flatMap(({ pages }) =>
    pages.map((slug) => ({ slug, title: slug, description: '', area: tab, order: 1, href: `/docs/${slug}/` })),
  ),
);

test('the topbar tabs list every guide page exactly once', () => {
  const root = new URL('../content/latest/', import.meta.url);
  const pages = DOC_GROUP_ORDER.flatMap((folder) =>
    readdirSync(new URL(`${folder}/`, root), { recursive: true })
      .filter((file) => file.endsWith('.mdx') && !/^hidden: true$/m.test(readFileSync(new URL(`${folder}/${file}`, root), 'utf8')))
      .map((file) => `${folder}/${file.replace(/\.mdx$/, '')}`),
  );
  assert.deepEqual(tabEntries.map(({ slug }) => slug).sort(), pages.sort());
});

test('a tab shows only its own pages, in the listed order', () => {
  assert.deepEqual(DOC_TAB_ORDER.map((tab) => DOC_TABS[tab].label), ['Get Started', 'Guides', 'Customize']);
  const groups = docTabNav([...tabEntries].reverse(), 'start');
  assert.deepEqual(groups.map(({ label }) => label), ['Getting Started']);
  assert.equal(docTabNav(tabEntries, 'guides').at(-1).label, 'How Servo Works');
  assert.equal(sectionLandingHref(groups), '/docs/start/what-is-servo/');
  assert.equal(docTabOf('understand/how-a-turn-works'), 'guides');
  assert.equal(docTabOf('use/sessions'), 'start');
  assert.equal(docTabOf('use/memory'), 'guides');
  assert.equal(docTabOf('reference/help'), undefined);
});

test('a page missing from the tabs, or a tab entry without a page, is an error', () => {
  const extra = { ...tabEntries[0], slug: 'use/new-page' };
  assert.throws(() => docTabNav([...tabEntries, extra], 'start'), /add use\/new-page to DOC_TABS/);
  assert.throws(() => docTabNav(tabEntries.slice(1), 'start'), /no visible page/);
});

test('Get Started ends with links to the first pages of Guides and Customize', () => {
  assert.deepEqual(
    onwardNav(tabEntries, 'start').flatMap(({ items }) => items.map(({ title, href }) => [title, href])),
    [
      ['Guides', '/docs/use/context-management/'],
      ['Customize', '/docs/customize/choose-your-approach/'],
    ],
  );
  assert.deepEqual(onwardNav(tabEntries, 'guides'), []);
});

test('nested navigation nests children under their closest parent in order', () => {
  const entry = (slug, order) => ({ slug, title: slug, description: '', area: 'reference', order, href: `/${slug}/` });
  const nested = nestNavEntries([
    entry('reference/architecture', 10),
    entry('reference/architecture/agent-loop', 10),
    entry('reference/commands', 40),
    entry('reference/commands/plugin', 30),
    entry('reference/commands/run', 20),
    entry('reference/commands/run/deep', 10),
    entry('reference/configuration', 20),
    entry('reference/configuration/config-json', 10),
    entry('reference/slash-commands', 50),
  ]);

  assert.deepEqual(nested.map((item) => item.slug), [
    'reference/architecture',
    'reference/commands',
    'reference/configuration',
    'reference/slash-commands',
  ]);
  assert.deepEqual(nested[0].children.map((item) => item.slug), ['reference/architecture/agent-loop']);
  assert.deepEqual(nested[1].children.map((item) => item.slug), [
    'reference/commands/plugin',
    'reference/commands/run',
  ]);
  assert.deepEqual(nested[1].children[1].children.map((item) => item.slug), [
    'reference/commands/run/deep',
  ]);
  assert.deepEqual(nested[2].children.map((item) => item.slug), ['reference/configuration/config-json']);
});

test('programmatic use has a heading of its own in Reference', () => {
  const entry = (slug) => ({ slug, title: slug, description: '', area: 'reference', order: 1, href: `/${slug}/` });
  const pages = ['reference/architecture', 'reference/plugin-sdk', 'reference/servo-events', 'reference/programmatic-agents'].map(entry);
  assert.deepEqual(
    referenceGroups(pages).map(({ label, items }) => [label, items.map(({ slug }) => slug)]),
    [
      ['Reference', ['reference/architecture', 'reference/servo-events']],
      ['Programmatic Use', ['reference/programmatic-agents', 'reference/plugin-sdk']],
    ],
  );
  assert.deepEqual(referenceGroups([entry('reference/architecture')]).map(({ label }) => label), ['Reference']);
});

test('section roots land on the first page in navigation order', () => {
  const groups = [
    {
      area: 'start',
      label: 'Getting Started',
      items: [
        { slug: 'start/install', title: 'Install', description: '', area: 'start', order: 10, href: '/docs/install/' },
        { slug: 'start/setup-provider', title: 'Set up a provider', description: '', area: 'start', order: 20, href: '/docs/setup-provider/' },
      ],
    },
    {
      area: 'use',
      label: 'Use Servo',
      items: [
        { slug: 'use/sessions', title: 'Managing Sessions', description: '', area: 'use', order: 10, href: '/docs/use/sessions/' },
      ],
    },
  ];

  assert.equal(sectionLandingHref(groups), '/docs/install/');
  assert.throws(() => sectionLandingHref([]), /no pages/);
});

test('versioned entry ids round-trip', () => {
  assert.equal(versionedEntryId('0.1.0', 'reference/servo'), '0.1.0/reference/servo');
  assert.deepEqual(parseVersionedEntryId('0.1.0/reference/servo'), {
    version: '0.1.0',
    slug: 'reference/servo',
  });
  assert.throws(() => parseVersionedEntryId('no-version-here'), /versioned entry/i);
});

test('version switcher preserves slugs present in the target version', () => {
  assert.equal(
    switchVersionTarget(manifest, '0.1.0', 'reference/servo', ['reference/servo']),
    '/v/0.1.0/reference/servo/',
  );
  assert.equal(
    switchVersionTarget(manifest, '0.1.0', 'new-page', ['reference/servo']),
    '/v/0.1.0/',
  );
  assert.equal(
    switchVersionTarget(manifest, '0.2.0', 'new-page', ['reference/servo']),
    '/docs/',
  );
  assert.equal(
    switchVersionTarget(manifest, '0.2.0', 'reference/servo', ['reference/servo']),
    '/reference/servo/',
  );
  assert.equal(
    switchVersionTarget(manifest, '0.1.0', 'start/install', ['start/install']),
    '/v/0.1.0/docs/install/',
  );
  assert.equal(
    switchVersionTarget(manifest, '0.2.0', 'start/install', ['start/install']),
    '/docs/install/',
  );
  assert.equal(switchVersionTarget(manifest, '0.2.0', 'home', ['home']), '/docs/');
});

test('changelog anchors, docs.rs links, and publication gating', () => {
  assert.equal(changelogAnchor('0.1.0'), 'v0-1-0');
  assert.equal(changelogAnchor('1.0.0-rc.1'), 'v1-0-0-rc-1');
  assert.equal(docsRsAvailable(manifest.releases[0]), true);
  assert.equal(docsRsAvailable(manifest.releases[1]), false);
  assert.equal(
    docsRsUrl('0.1.0'),
    'https://docs.rs/servo-agent-sdk/0.1.0/servo_agent_sdk/',
  );
  assert.equal(
    docsRsUrl('0.35.0-rc.1'),
    'https://docs.rs/servo-agent-plugin-sdk/0.35.0-rc.1/servo_agent_plugin_sdk/',
  );
});

test('plugin sdk navigation links the published Rust API below its pages', () => {
  const sdk = {
    slug: 'reference/plugin-sdk',
    title: 'Servo SDK',
    description: '',
    area: 'reference',
    order: 60,
    href: '/reference/plugin-sdk/',
    children: [
      {
        slug: 'reference/plugin-sdk/errors',
        title: 'Error Handling',
        description: '',
        area: 'reference',
        order: 80,
        href: '/reference/plugin-sdk/errors/',
      },
    ],
  };
  const items = [sdk];
  const linked = appendPluginSdkApiLink(items, manifest.releases[0]);
  assert.equal(linked[0].children.at(-1).title, 'Rust API');
  assert.equal(linked[0].children.at(-1).href, 'https://docs.rs/servo-agent-sdk/0.1.0/servo_agent_sdk/');
  assert.equal(linked[0].children.at(-1).external, true);
  assert.equal(sdk.children.length, 1);
  assert.equal(appendPluginSdkApiLink(items, manifest.releases[1]), items);
});

test('remarkVersionLinks keeps archived links inside their version tree', () => {
  const plugin = remarkVersionLinks();
  const tree = {
    type: 'root',
    children: [
      { type: 'link', url: '/docs/use/sessions/', children: [] },
      { type: 'link', url: '/docs/', children: [] },
      { type: 'link', url: '/changelog/#v0-1-0', children: [] },
      { type: 'link', url: 'https://getservo.dev/docs/', children: [] },
    ],
  };
  const path = 'content/versions/0.0.1/docs/use/sessions.mdx';
  plugin(tree, { path });
  assert.deepEqual(
    tree.children.map((node) => node.url),
    [
      '/v/0.0.1/docs/use/sessions/',
      '/v/0.0.1/docs/',
      '/changelog/#v0-1-0',
      'https://getservo.dev/docs/',
    ],
  );

  const latestTree = {
    type: 'root',
    children: [{ type: 'link', url: '/docs/use/sessions/', children: [] }],
  };
  plugin(latestTree, {
    path: 'content/latest/use/sessions.mdx',
  });
  assert.equal(latestTree.children[0].url, '/docs/use/sessions/');
});

test('version options mark pages missing from a target edition as home fallbacks', () => {
  const slugs = new Map([
    ['0.2.0', new Set(['start/install', 'use/sessions'])],
    ['0.1.0', new Set(['start/install'])],
  ]);
  const options = versionOptions(manifest, '0.2.0', 'use/sessions', slugs);

  assert.deepEqual(
    options.map(({ version, label, href, current, fallback }) => ({ version, label, href, current, fallback })),
    [
      { version: '0.2.0', label: '0.2.0 (latest)', href: '/docs/use/sessions/', current: true, fallback: false },
      { version: '0.1.0', label: '0.1.0', href: '/v/0.1.0/', current: false, fallback: true },
    ],
  );
  assert.equal(versionOptions(manifest, '0.2.0', 'start/install', slugs)[1].fallback, false);
  assert.ok(versionOptions(manifest, '0.2.0', 'home', slugs).every((option) => !option.fallback));
});

test('heading enhancement adds accessible anchors and avoids duplicate ids', () => {
  const heading = (tagName, value) => ({
    type: 'element',
    tagName,
    properties: {},
    children: [{ type: 'text', value }],
  });
  const tree = {
    type: 'root',
    children: [heading('h2', 'Getting Started'), heading('h2', 'Getting Started'), heading('h3', 'Commands')],
  };

  rehypeDocEnhance()(tree, { path: 'src/content/latest/start/install.mdx' });

  const [first, second] = tree.children;
  assert.equal(first.properties.id, 'getting-started');
  assert.equal(second.properties.id, 'getting-started-1');
  const anchor = first.children.at(-1);
  assert.equal(anchor.tagName, 'a');
  assert.equal(anchor.properties.href, '#getting-started');
  assert.equal(anchor.properties['aria-label'], 'Link to Getting Started');
  assert.deepEqual(anchor.children, [{ type: 'text', value: 'Getting Started' }]);
  assert.equal(first.properties['data-heading'], 'Getting Started');
});

const withCandidates = {
  current: '0.2.0',
  releases: [
    ...manifest.releases,
    { version: '0.2.0-rc.1', released: '2026-05-20', archived: true, cratesPublished: true },
    { version: '0.2.0-rc.2', released: '2026-05-25', archived: true, cratesPublished: true },
    { version: '0.3.0-rc.1', released: '2026-06-20', archived: false, cratesPublished: true },
    { version: '0.3.0-rc.2', released: '2026-06-25', archived: false, cratesPublished: true },
  ],
};

test('a candidate is upcoming until its release is out, then belongs to that release', () => {
  const versions = (releases) => releases.map(({ version }) => version);
  assert.deepEqual(versions(upcomingCandidates(withCandidates)), ['0.3.0-rc.2', '0.3.0-rc.1']);
  assert.deepEqual(versions(candidatesOf(withCandidates, '0.2.0')), ['0.2.0-rc.1', '0.2.0-rc.2']);
  assert.deepEqual(upcomingCandidates(manifest), []);
  assert.deepEqual(candidatesOf(withCandidates, '0.1.0'), []);
});

test('a candidate is never the current version', () => {
  assert.equal(validateManifest(withCandidates), withCandidates);
  assert.throws(() => validateManifest({ ...withCandidates, current: '0.3.0-rc.1' }), /release candidate/);
});

test('version options leave candidates out, except the edition being read', () => {
  const versions = (active) => versionOptions(withCandidates, active, 'home', new Map()).map(({ version }) => version);
  assert.deepEqual(versions('0.2.0'), ['0.2.0', '0.1.0']);
  assert.deepEqual(versions('0.2.0-rc.1'), ['0.2.0', '0.2.0-rc.1', '0.1.0']);
});

const element = (tagName, ...children) => ({ type: 'element', tagName, properties: {}, children });
const words = (value) => ({ type: 'text', value });

test('breaking entries are listed above the first category and link to their entry', () => {
  const entry = element('li', element('strong', words('Breaking: new keys in '), element('em', words('lists.'))), words(' Tab moves.'));
  const loose = element('li', words('\n'), element('p', element('strong', words('Breaking: `paste` is gone.'))));
  const other = element('li', element('strong', words('A new command.')));
  const tree = { type: 'root', children: [element('p', words('Intro')), element('h2', words('Changed')), element('ul', entry, other, loose)] };

  rehypeDocEnhance()(tree, { path: 'content/changelog/0-9-0.md' });

  assert.deepEqual(tree.children.map((node) => node.tagName), ['p', 'section', 'h3', 'ul']);
  const links = tree.children[1].children[1].children.map((item) => item.children[0]);
  assert.deepEqual(links.map((link) => link.properties.href), ['#v0-9-0-breaking-1', '#v0-9-0-breaking-2']);
  assert.equal(links[0].children[0].value, 'New keys in ');
  assert.equal(links[1].children[0].value, '`paste` is gone');
  assert.equal(entry.properties.id, 'v0-9-0-breaking-1');
  assert.equal(other.properties.id, undefined);
  const [word, space, ...headline] = entry.children[0].children;
  assert.deepEqual([word.properties.class, word.children[0].value, space.value], ['changelog-breaking', 'Breaking.', ' ']);
  assert.equal(headline[0].value, 'New keys in ');
  assert.equal(other.properties.class, 'changelog-item');
  assert.equal(other.children[0].children[0].value, 'A new command');
});

test('a release without breaking entries, or a page that is not a release, gets no list', () => {
  const tree = (headline) => ({ type: 'root', children: [element('h2', words('Added')), element('ul', element('li', element('strong', words(headline))))] });
  const quiet = tree('A new command.');
  rehypeDocEnhance()(quiet, { path: 'content/changelog/0-9-0.md' });
  assert.equal(quiet.children.length, 2);
  const page = tree('Breaking: a word.');
  rehypeDocEnhance()(page, { path: 'content/latest/start/install.mdx' });
  assert.equal(page.children.length, 2);
});

test('the changelog sidebar lists stable releases by month, newest first', () => {
  const groups = changelogNav([
    { version: '0.9.0', date: '2026-12-31' },
    { version: '0.10.0', date: '2027-01-01' },
    { version: '0.11.0-rc.1', date: '2027-01-02' },
    { version: '0.8.0', date: '2026-12-01' },
  ]);
  assert.deepEqual(
    groups.map(({ label, items }) => [label, items.map(({ title, note, href }) => [title, note, href])]),
    [
      ['January 2027', [['0.10.0', 'Jan 1', '/changelog/0.10.0/']]],
      ['December 2026', [['0.9.0', 'Dec 31', '/changelog/0.9.0/'], ['0.8.0', 'Dec 1', '/changelog/0.8.0/']]],
    ],
  );
});

test('changelog headings are prefixed and demoted so release headings stay unique', () => {
  const heading = (tagName, value) => ({
    type: 'element',
    tagName,
    properties: {},
    children: [{ type: 'text', value }],
  });
  const tree = {
    type: 'root',
    children: [heading('h2', 'Added'), heading('h3', 'Fixed')],
  };

  rehypeDocEnhance()(tree, { path: 'content/changelog/0-9-0.md' });

  assert.equal(tree.children[0].tagName, 'h3');
  assert.equal(tree.children[0].properties.id, 'v0-9-0-added');
  assert.equal(tree.children[0].children.at(-1).properties.href, '#v0-9-0-added');
  assert.equal(tree.children[1].properties.id, 'v0-9-0-fixed');
});

test('tables wrap in a focusable horizontal scroll region', () => {
  const table = { type: 'element', tagName: 'table', properties: {}, children: [] };
  const tree = { type: 'root', children: [table] };

  rehypeDocEnhance()(tree, { path: 'src/content/latest/reference/servo.md' });

  assert.equal(tree.children[0].tagName, 'div');
  assert.equal(tree.children[0].properties.class, 'table-scroll');
  assert.equal(tree.children[0].properties.tabindex, '0');
  assert.equal(tree.children[0].children[0].tagName, 'table');
});

const page = (slug, title, children) => ({ slug, title, href: `/${slug}/`, children });
const referenceNav = [
  {
    area: 'reference',
    label: 'Reference',
    items: [
      page('reference/architecture', 'Architecture', [page('reference/architecture/agent-loop', 'Agentic Loop')]),
      page('reference/plugin-sdk', 'Servo SDK', [page('reference/plugin-sdk/hooks', 'Hooks')]),
    ],
  },
];

test('breadcrumbs lead from the section through the parent to the page', () => {
  assert.deepEqual(breadcrumbs(referenceNav, 'Reference', 'reference/plugin-sdk/hooks'), [
    { name: 'Reference', href: '/reference/architecture/' },
    { name: 'Servo SDK', href: '/reference/plugin-sdk/' },
    { name: 'Hooks', href: '/reference/plugin-sdk/hooks/' },
  ]);
});

test('breadcrumbs never list one address twice', () => {
  assert.deepEqual(
    breadcrumbs(referenceNav, 'Reference', 'reference/architecture/agent-loop').map(({ name }) => name),
    ['Architecture', 'Agentic Loop'],
  );
  assert.deepEqual(
    breadcrumbs(referenceNav, 'Reference', 'reference/architecture').map(({ name }) => name),
    ['Architecture'],
  );
});

test('a page the nav hides has no path and no breadcrumbs', () => {
  assert.deepEqual(navPath(referenceNav, 'reference/help'), []);
  assert.deepEqual(breadcrumbs(referenceNav, 'Reference', 'reference/help'), []);
});
