import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { archiveVersion } from './archive.mjs';
import { releaseVersion } from './release.mjs';
import { verifySite } from './verify-site.mjs';
import { validateManifest } from '../src/lib/versioning.ts';

// Ignores the developer's git config so signing and hooks cannot break tests.
function git(cwd, ...args) {
  execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.com', ...args], {
    cwd,
    stdio: 'ignore',
    env: { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1' },
  });
}

function tagRelease(root, version) {
  git(root, 'add', 'content');
  git(root, 'commit', '--allow-empty', '-m', version);
  git(root, 'tag', `v${version}`);
}

// `root` sits below the repository top level, as `docs/` does.
function fixture() {
  const repo = mkdtempSync(join(tmpdir(), 'servo-docs-'));
  const root = join(repo, 'docs');
  mkdirSync(join(root, 'content', 'latest', 'use'), { recursive: true });
  mkdirSync(join(root, 'content', 'changelog'), { recursive: true });
  writeFileSync(join(root, 'content', 'latest', 'home.mdx'), '---\ntitle: Home\n---\nHome\n');
  writeFileSync(join(root, 'content', 'latest', 'use', 'sessions.mdx'), 'Sessions\n');
  writeFileSync(join(root, 'content', 'changelog', '0-1-0.md'), '0.1.0\n');
  writeFileSync(join(root, 'content', 'changelog', '0-2-0.md'), '0.2.0\n');
  writeFileSync(
    join(root, 'versions.json'),
    `${JSON.stringify(
      {
        current: '0.1.0',
        releases: [{ version: '0.1.0', released: '2026-01-01', archived: false, cratesPublished: false }],
      },
      null,
      2,
    )}\n`,
  );
  git(repo, 'init');
  tagRelease(root, '0.1.0');
  return root;
}

function cleanup(t, root) {
  t.after(() => rmSync(dirname(root), { recursive: true, force: true }));
}

test('archive then release freezes the previous docs and advances current', (t) => {
  const root = fixture();
  cleanup(t, root);

  const archived = archiveVersion(root, '0.1.0');
  assert.equal(archived.version, '0.1.0');
  assert.ok(existsSync(join(root, 'content', 'versions', '0.1.0', 'use', 'sessions.mdx')));
  const afterArchive = JSON.parse(readFileSync(join(root, 'versions.json'), 'utf8'));
  assert.equal(afterArchive.releases[0].archived, true);
  assert.equal(validateManifest(afterArchive), afterArchive);
  assert.throws(() => archiveVersion(root, '0.1.0'), /immutable|already archived/);

  assert.throws(
    () => releaseVersion(root, '0.1.5', { date: '2026-02-01' }),
    /missing changelog entry/,
  );

  const released = releaseVersion(root, '0.2.0', { date: '2026-02-01' });
  assert.equal(released.created, true);
  const manifest = JSON.parse(readFileSync(join(root, 'versions.json'), 'utf8'));
  assert.equal(validateManifest(manifest), manifest);
  assert.equal(manifest.current, '0.2.0');
  assert.deepEqual(manifest.releases.map((r) => [r.version, r.archived]), [
    ['0.1.0', true],
    ['0.2.0', false],
  ]);

  tagRelease(root, '0.2.0');
  archiveVersion(root, '0.2.0');
  const annotated = releaseVersion(root, '0.2.0', {
    date: '2026-02-02',
    cratesPublished: true,
  });
  assert.equal(annotated.created, false);
  const updated = JSON.parse(readFileSync(join(root, 'versions.json'), 'utf8'));
  assert.equal(updated.releases[1].cratesPublished, true);
  assert.equal(updated.releases[1].released, '2026-02-02');
});

test('annotating cratesPublished preserves the existing release date', (t) => {
  const root = fixture();
  cleanup(t, root);

  archiveVersion(root, '0.1.0');
  releaseVersion(root, '0.2.0', { date: '2026-02-01' });
  releaseVersion(root, '0.2.0', { cratesPublished: true });
  const manifest = JSON.parse(readFileSync(join(root, 'versions.json'), 'utf8'));
  assert.equal(manifest.releases[1].cratesPublished, true);
  assert.equal(manifest.releases[1].released, '2026-02-01');
});

test('a candidate is added without archiving or replacing the current release', (t) => {
  const root = fixture();
  cleanup(t, root);
  assert.throws(() => releaseVersion(root, '0.2.0-rc.1'), /missing changelog entry/);
  writeFileSync(join(root, 'content', 'changelog', '0-2-0-rc-1.md'), '0.2.0-rc.1\n');

  const { manifest } = releaseVersion(root, '0.2.0-rc.1', { date: '2026-02-01' });

  assert.equal(manifest.current, '0.1.0');
  assert.deepEqual(manifest.releases.map((r) => [r.version, r.archived]), [
    ['0.1.0', false],
    ['0.2.0-rc.1', false],
  ]);
  archiveVersion(root, '0.1.0');
  assert.equal(releaseVersion(root, '0.2.0').manifest.current, '0.2.0');
});

test('release refuses to advance while previous current is not archived', (t) => {
  const root = fixture();
  cleanup(t, root);
  assert.throws(() => releaseVersion(root, '0.2.0'), /not archived/);
  assert.throws(() => releaseVersion(root, 'not-semver'), /not a semver/);
  assert.throws(() => releaseVersion(root, '0.2.0', { date: 'June 1' }), /YYYY-MM-DD/);
});

test('archive tolerates only the current version and never overwrites', (t) => {
  const root = fixture();
  cleanup(t, root);
  assert.throws(() => archiveVersion(root, '0.9.0'), /only the current docs/);
  mkdirSync(join(root, 'content', 'versions', '0.1.0'), { recursive: true });
  assert.throws(() => archiveVersion(root, '0.1.0'), /immutable/);
});

test('archive snapshots the docs at the release tag, not the newer working tree', (t) => {
  const root = fixture();
  cleanup(t, root);
  const latest = join(root, 'content', 'latest');
  writeFileSync(join(latest, 'home.mdx'), 'Next release\n');
  writeFileSync(join(latest, 'unreleased.mdx'), 'Unreleased\n');
  rmSync(join(latest, 'use', 'sessions.mdx'));
  git(root, 'add', '-A', 'content');
  git(root, 'commit', '-m', 'next');

  const { archiveDir } = archiveVersion(root, '0.1.0');

  assert.equal(readFileSync(join(archiveDir, 'home.mdx'), 'utf8'), '---\ntitle: Home\n---\nHome\n');
  assert.equal(readFileSync(join(archiveDir, 'use', 'sessions.mdx'), 'utf8'), 'Sessions\n');
  assert.ok(!existsSync(join(archiveDir, 'unreleased.mdx')));
});

test('archive fails without the release tag and changes nothing', (t) => {
  const root = fixture();
  cleanup(t, root);
  git(root, 'tag', '-d', 'v0.1.0');
  const manifest = readFileSync(join(root, 'versions.json'), 'utf8');

  assert.throws(() => archiveVersion(root, '0.1.0'), /cannot read the docs at tag v0\.1\.0/);

  assert.ok(!existsSync(join(root, 'content', 'versions', '0.1.0')));
  assert.equal(readFileSync(join(root, 'versions.json'), 'utf8'), manifest);
});

test('archive refuses a release tag that holds no docs', (t) => {
  const root = fixture();
  cleanup(t, root);
  git(root, 'rm', '-r', '-q', '--cached', 'content/latest');
  git(root, 'commit', '-m', 'no docs');
  git(root, 'tag', '-f', 'v0.1.0');

  assert.throws(() => archiveVersion(root, '0.1.0'), /tag v0\.1\.0 has no content\/latest/);
  assert.ok(!existsSync(join(root, 'content', 'versions', '0.1.0')));
});

test('verifySite finds broken links and missing deployment artifacts', (t) => {
  const root = fixture();
  cleanup(t, root);
  writeFileSync(
    join(root, 'versions.json'),
    JSON.stringify({ current: '0.1.0', releases: [{ version: '0.1.0', released: '2026-01-01', archived: false, cratesPublished: false }] }),
  );
  const dist = join(root, 'dist');
  mkdirSync(join(dist, 'docs'), { recursive: true });
  mkdirSync(join(dist, 'pagefind'), { recursive: true });
  writeFileSync(join(dist, 'CNAME'), 'getservo.dev\n');
  writeFileSync(join(dist, 'sitemap-index.xml'), '<urlset/>');
  writeFileSync(join(dist, 'llms.txt'), '- [Home](https://getservo.dev/docs/)\n');
  writeFileSync(join(dist, 'pagefind', 'pagefind.js'), '');
  writeFileSync(
    join(dist, 'docs', 'index.html'),
    '<a href="/docs/missing/">missing</a><a href="/">home</a><a href="relative/">rel</a><a href="#top">top</a><a href="https://docs.rs">ext</a>',
  );
  writeFileSync(join(dist, 'index.html'), '<a href="/docs/">docs</a>');

  const result = verifySite(dist, root);
  assert.equal(result.htmlFiles, 2);
  assert.ok(result.errors.some((error) => error.includes('/docs/missing/')));
  assert.ok(result.errors.some((error) => error.includes('relative/')));
  assert.ok(!result.errors.some((error) => error.includes('home')));

  writeFileSync(join(dist, 'docs', 'index.html'), '<a href="/">home</a>');
  assert.deepEqual(verifySite(dist, root).errors, []);

  const copies = (text) => {
    writeFileSync(join(dist, 'docs', 'index.html'), `<button data-copy-text="${text}">Copy</button>`);
    return verifySite(dist, root).errors;
  };
  assert.deepEqual(copies("/agents start --max-cost 2 Don't stop..."), []);
  assert.match(copies('/agents start \u2014max-cost 2 Go')[0], /typographic punctuation/);
});

test('verifySite wants an llms.txt whose pages were all built', (t) => {
  const root = fixture();
  cleanup(t, root);
  writeFileSync(
    join(root, 'versions.json'),
    JSON.stringify({ current: '0.1.0', releases: [{ version: '0.1.0', released: '2026-01-01', archived: false, cratesPublished: false }] }),
  );
  const dist = join(root, 'dist');
  mkdirSync(join(dist, 'docs'), { recursive: true });
  writeFileSync(join(dist, 'docs', 'index.html'), '');
  const about = () => verifySite(dist, root).errors.filter((error) => error.includes('llms.txt'));

  assert.deepEqual(about(), ['missing llms.txt']);
  writeFileSync(join(dist, 'llms.txt'), '# Servo\n');
  assert.deepEqual(about(), ['llms.txt links to no page']);
  writeFileSync(join(dist, 'llms.txt'), '- [Gone](https://getservo.dev/docs/gone.md)\n');
  assert.deepEqual(about(), ['llms.txt: broken link "/docs/gone.md"']);
  writeFileSync(join(dist, 'docs', 'gone.md'), '');
  assert.deepEqual(about(), []);
});

test('verifySite follows llms.txt into the index of each part', (t) => {
  const root = fixture();
  cleanup(t, root);
  writeFileSync(
    join(root, 'versions.json'),
    JSON.stringify({ current: '0.1.0', releases: [{ version: '0.1.0', released: '2026-01-01', archived: false, cratesPublished: false }] }),
  );
  const dist = join(root, 'dist');
  mkdirSync(join(dist, 'docs'), { recursive: true });
  mkdirSync(join(dist, 'llms'));
  writeFileSync(join(dist, 'docs', 'index.html'), '');
  writeFileSync(join(dist, 'docs', 'install.md'), '');
  writeFileSync(join(dist, 'llms.txt'), '- [Guides](https://getservo.dev/llms/guides.txt)\n');
  const about = () => verifySite(dist, root).errors.filter((error) => error.includes('llms'));
  const part = (text) => writeFileSync(join(dist, 'llms', 'guides.txt'), text);

  part('- [Gone](https://getservo.dev/docs/gone.md)\n');
  assert.deepEqual(about(), [
    'llms/guides.txt: broken link "/docs/gone.md"',
    'llms.txt: no index lists "/docs/install.md"',
  ]);
  part('- [Install](https://getservo.dev/docs/install.md)\n');
  assert.deepEqual(about(), []);
  part(`- [Install](https://getservo.dev/docs/install.md)${' '.repeat(11 * 1024)}`);
  assert.match(about()[0], /^llms\/guides\.txt: \d+ bytes, over the 10240/);

  part('- [Install](https://getservo.dev/docs/install.md)\n');
  writeFileSync(join(dist, 'docs', 'quiet.md'), '');
  assert.deepEqual(about(), ['llms.txt: no index lists "/docs/quiet.md"']);
  mkdirSync(join(root, 'content/latest'), { recursive: true });
  writeFileSync(join(root, 'content/latest/quiet.mdx'), '---\ntitle: Quiet\nhidden: true\n---\n');
  assert.deepEqual(about(), []);
});

function indexingErrors(t, files) {
  const root = fixture();
  cleanup(t, root);
  const dist = join(root, 'dist');
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(dist, path)), { recursive: true });
    writeFileSync(join(dist, path), content);
  }
  return verifySite(dist, root).errors.filter((error) => /noindex|title|archived pages/.test(error));
}

const NOINDEX = '<meta name="robots" content="noindex">';

test('verifySite accepts noindex archives that repeat current titles', (t) => {
  const errors = indexingErrors(t, {
    'docs/hooks/index.html': '<title>Hooks</title>',
    'reference/hooks/index.html': '<title>Hooks | Servo SDK</title>',
    'v/0.1.0/docs/hooks/index.html': `${NOINDEX}<title>Hooks</title>`,
    'sitemap-0.xml': '<loc>https://getservo.dev/docs/hooks/</loc>',
  });
  assert.deepEqual(errors, []);
});

test('verifySite rejects archives that search engines can index', (t) => {
  const errors = indexingErrors(t, {
    'v/0.1.0/index.html': '<title>Servo 0.1.0 docs</title>',
    'sitemap-0.xml': '<loc>https://getservo.dev/docs/</loc><loc>https://getservo.dev/v/0.1.0/</loc>',
  });
  assert.deepEqual(errors, [
    '/v/0.1.0/index.html: archived page must be noindex',
    'sitemap-0.xml: lists 1 archived pages',
  ]);
});

test('verifySite rejects a repeated title, except on pages kept out of the index', (t) => {
  const errors = indexingErrors(t, {
    'docs/hooks/index.html': '<title>Hooks</title>',
    'docs/old/index.html': `${NOINDEX}<title>Hooks</title>`,
    'reference/hooks/index.html': '<title>Hooks</title>',
  });
  assert.deepEqual(errors, [
    '/reference/hooks/index.html: title "Hooks" is already used by /docs/hooks/index.html',
  ]);
});

test('verifySite warns about missing archived release pages', (t) => {
  const root = fixture();
  cleanup(t, root);
  writeFileSync(
    join(root, 'versions.json'),
    JSON.stringify({
      current: '0.2.0',
      releases: [
        { version: '0.1.0', released: '2026-01-01', archived: true, cratesPublished: false },
        { version: '0.2.0', released: '2026-02-01', archived: false, cratesPublished: false },
      ],
    }),
  );
  const dist = join(root, 'dist');
  mkdirSync(join(dist, 'docs'), { recursive: true });
  mkdirSync(join(dist, 'pagefind'), { recursive: true });
  writeFileSync(join(dist, 'docs', 'index.html'), '<p>ok</p>');
  writeFileSync(join(dist, 'CNAME'), 'getservo.dev\n');
  writeFileSync(join(dist, 'sitemap-index.xml'), '<urlset/>');
  writeFileSync(join(dist, 'llms.txt'), '- [Home](https://getservo.dev/docs/)\n');
  writeFileSync(join(dist, 'pagefind', 'pagefind.js'), '');
  const { errors } = verifySite(dist, root);
  assert.ok(errors.some((error) => error.includes('/v/0.1.0/index.html')));
});

test('verifySite can verify the current edition without archive pages', (t) => {
  const root = fixture();
  cleanup(t, root);
  writeFileSync(
    join(root, 'versions.json'),
    JSON.stringify({
      current: '0.2.0',
      releases: [
        { version: '0.1.0', released: '2026-01-01', archived: true, cratesPublished: false },
        { version: '0.2.0', released: '2026-02-01', archived: false, cratesPublished: false },
      ],
    }),
  );
  const dist = join(root, 'dist');
  mkdirSync(join(dist, 'docs'), { recursive: true });
  mkdirSync(join(dist, 'pagefind'), { recursive: true });
  writeFileSync(join(dist, 'docs', 'index.html'), '<a href="/">home</a>');
  writeFileSync(join(dist, 'index.html'), '<a href="/docs/">docs</a>');
  writeFileSync(join(dist, 'CNAME'), 'getservo.dev\n');
  writeFileSync(join(dist, 'sitemap-index.xml'), '<urlset/>');
  writeFileSync(join(dist, 'llms.txt'), '- [Home](https://getservo.dev/docs/)\n');
  writeFileSync(join(dist, 'pagefind', 'pagefind.js'), '');
  assert.deepEqual(verifySite(dist, root, { archives: false }).errors, []);
  assert.ok(verifySite(dist, root, { archives: true }).errors.some((error) => error.includes('/v/0.1.0/index.html')));
  rmSync(join(dist, 'docs', 'index.html'));
  assert.ok(verifySite(dist, root, { archives: false }).errors.some((error) => error.includes('/docs/index.html')));
});
