import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { archiveVersion } from './archive.mjs';
import { releaseVersion } from './release.mjs';
import { verifySite } from './verify-site.mjs';
import { validateManifest } from '../src/lib/versioning.ts';

function fixture() {
  const root = mkdtempSync(join(tmpdir(), 'servo-docs-'));
  mkdirSync(join(root, 'content', 'latest', 'concepts'), { recursive: true });
  mkdirSync(join(root, 'content', 'changelog'), { recursive: true });
  writeFileSync(join(root, 'content', 'latest', 'home.mdx'), '---\ntitle: Home\n---\nHome\n');
  writeFileSync(join(root, 'content', 'latest', 'concepts', 'plugins.mdx'), 'Plugins\n');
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
  return root;
}

test('archive then release freezes the previous docs and advances current', (t) => {
  const root = fixture();
  t.after(() => rmSync(root, { recursive: true, force: true }));

  const archived = archiveVersion(root, '0.1.0');
  assert.equal(archived.version, '0.1.0');
  assert.ok(existsSync(join(root, 'content', 'versions', '0.1.0', 'concepts', 'plugins.mdx')));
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
  t.after(() => rmSync(root, { recursive: true, force: true }));

  archiveVersion(root, '0.1.0');
  releaseVersion(root, '0.2.0', { date: '2026-02-01' });
  releaseVersion(root, '0.2.0', { cratesPublished: true });
  const manifest = JSON.parse(readFileSync(join(root, 'versions.json'), 'utf8'));
  assert.equal(manifest.releases[1].cratesPublished, true);
  assert.equal(manifest.releases[1].released, '2026-02-01');
});

test('release refuses to advance while previous current is not archived', (t) => {
  const root = fixture();
  t.after(() => rmSync(root, { recursive: true, force: true }));
  assert.throws(() => releaseVersion(root, '0.2.0'), /not archived/);
  assert.throws(() => releaseVersion(root, 'not-semver'), /not a semver/);
  assert.throws(() => releaseVersion(root, '0.2.0', { date: 'June 1' }), /YYYY-MM-DD/);
});

test('archive tolerates only the current version and never overwrites', (t) => {
  const root = fixture();
  t.after(() => rmSync(root, { recursive: true, force: true }));
  assert.throws(() => archiveVersion(root, '0.9.0'), /only the current docs/);
  mkdirSync(join(root, 'content', 'versions', '0.1.0'), { recursive: true });
  assert.throws(() => archiveVersion(root, '0.1.0'), /immutable/);
});

test('verifySite finds broken links and missing deployment artifacts', (t) => {
  const root = fixture();
  t.after(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(
    join(root, 'versions.json'),
    JSON.stringify({ current: '0.1.0', releases: [{ version: '0.1.0', released: '2026-01-01', archived: false, cratesPublished: false }] }),
  );
  const dist = join(root, 'dist');
  mkdirSync(join(dist, 'docs'), { recursive: true });
  mkdirSync(join(dist, 'pagefind'), { recursive: true });
  writeFileSync(join(dist, 'CNAME'), 'getservo.dev\n');
  writeFileSync(join(dist, 'sitemap-index.xml'), '<urlset/>');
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
});

test('verifySite warns about missing archived release pages', (t) => {
  const root = fixture();
  t.after(() => rmSync(root, { recursive: true, force: true }));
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
  writeFileSync(join(dist, 'pagefind', 'pagefind.js'), '');
  const { errors } = verifySite(dist, root);
  assert.ok(errors.some((error) => error.includes('/v/0.1.0/index.html')));
});
