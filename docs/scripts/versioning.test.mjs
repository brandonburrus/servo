import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  allReleases,
  archivedReleases,
  assertKnownVersion,
  baseForVersion,
  changelogAnchor,
  compareVersions,
  docsRsAvailable,
  docsRsUrl,
  docRouteSlug,
  nestNavEntries,
  parseVersionedEntryId,
  sectionLandingHref,
  routeFor,
  routeForVersion,
  switchVersionTarget,
  validateManifest,
  versionedEntryId,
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
  assert.equal(routeFor('/docs/', 'concepts/sessions'), '/docs/concepts/sessions/');
  assert.equal(routeFor('/v/0.1.0/', 'reference/servo'), '/v/0.1.0/reference/servo/');
});

test('getting started routes omit the start group', () => {
  assert.equal(docRouteSlug('start/install'), 'install');
  assert.equal(docRouteSlug('concepts/sessions'), 'concepts/sessions');
  assert.equal(docRouteSlug('architecture/agent-loop'), 'architecture/agent-loop');
  assert.equal(docRouteSlug('reference/servo'), 'servo');
  assert.equal(routeForVersion(manifest, '0.2.0', 'start/install'), '/docs/install/');
  assert.equal(routeForVersion(manifest, '0.1.0', 'start/install'), '/v/0.1.0/docs/install/');
  assert.equal(routeForVersion(manifest, '0.2.0', 'concepts/sessions'), '/docs/concepts/sessions/');
  assert.equal(routeForVersion(manifest, '0.2.0', 'architecture/agent-loop'), '/docs/architecture/agent-loop/');
  assert.equal(routeForVersion(manifest, '0.2.0', 'reference/servo'), '/reference/servo/');
});

test('nested navigation nests children under their closest parent in order', () => {
  const entry = (slug, order) => ({ slug, title: slug, description: '', area: 'reference', order, href: `/${slug}/` });
  const nested = nestNavEntries([
    entry('reference/commands', 10),
    entry('reference/commands/plugin', 30),
    entry('reference/commands/run', 20),
    entry('reference/commands/run/deep', 10),
    entry('reference/slash-commands', 20),
  ]);

  assert.deepEqual(nested.map((item) => item.slug), ['reference/commands', 'reference/slash-commands']);
  assert.deepEqual(nested[0].children.map((item) => item.slug), [
    'reference/commands/plugin',
    'reference/commands/run',
  ]);
  assert.deepEqual(nested[0].children[1].children.map((item) => item.slug), [
    'reference/commands/run/deep',
  ]);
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
      area: 'concepts',
      label: 'Concepts',
      items: [
        { slug: 'concepts/sessions', title: 'Sessions', description: '', area: 'concepts', order: 10, href: '/docs/concepts/sessions/' },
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
});

test('remarkVersionLinks keeps archived links inside their version tree', () => {
  const plugin = remarkVersionLinks();
  const tree = {
    type: 'root',
    children: [
      { type: 'link', url: '/docs/concepts/sessions/', children: [] },
      { type: 'link', url: '/docs/', children: [] },
      { type: 'link', url: '/changelog/#v0-1-0', children: [] },
      { type: 'link', url: 'https://getservo.dev/docs/', children: [] },
    ],
  };
  const path = 'content/versions/0.0.1/docs/concepts/plugins.mdx';
  plugin(tree, { path });
  assert.deepEqual(
    tree.children.map((node) => node.url),
    [
      '/v/0.0.1/docs/concepts/sessions/',
      '/v/0.0.1/docs/',
      '/changelog/#v0-1-0',
      'https://getservo.dev/docs/',
    ],
  );

  const latestTree = {
    type: 'root',
    children: [{ type: 'link', url: '/docs/concepts/sessions/', children: [] }],
  };
  plugin(latestTree, {
    path: 'content/latest/docs/concepts/plugins.mdx',
  });
  assert.equal(latestTree.children[0].url, '/docs/concepts/sessions/');
});

test('version options mark pages missing from a target edition as home fallbacks', () => {
  const slugs = new Map([
    ['0.2.0', new Set(['start/install', 'concepts/sessions'])],
    ['0.1.0', new Set(['start/install'])],
  ]);
  const options = versionOptions(manifest, '0.2.0', 'concepts/sessions', slugs);

  assert.deepEqual(
    options.map(({ version, label, href, current, fallback }) => ({ version, label, href, current, fallback })),
    [
      { version: '0.2.0', label: '0.2.0 (latest)', href: '/docs/concepts/sessions/', current: true, fallback: false },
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
  assert.deepEqual(anchor.children, []);
  assert.equal(first.properties['data-heading'], 'Getting Started');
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
