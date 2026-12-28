#!/usr/bin/env node
// Advance or annotate the documentation manifest:
//   release <new-version> [--date YYYY-MM-DD] [--crates-published]
//   release <new-version>-rc.<n> ...  (adds the candidate; the current version stays)
//   release <existing-version> --crates-published [--date YYYY-MM-DD]
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const DOCS_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const VERSION_RE = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const DATE_RE = /^\d{4}-\d{2}-\d{2}$/;

function today() {
  return new Date().toISOString().slice(0, 10);
}

function changelogFile(version) {
  return `${version.replace(/[^0-9A-Za-z]+/g, '-').replace(/-+$/g, '')}.md`;
}

export function releaseVersion(root, version, { date, cratesPublished = false } = {}) {
  if (!VERSION_RE.test(version)) throw new Error(`"${version}" is not a semver version`);
  const releaseDate = date ?? today();
  if (!DATE_RE.test(releaseDate)) throw new Error(`"${releaseDate}" is not a YYYY-MM-DD date`);

  const manifestPath = join(root, 'versions.json');
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  const existing = manifest.releases.find((entry) => entry.version === version);

  if (existing) {
    if (date !== undefined) existing.released = date;
    if (cratesPublished) existing.cratesPublished = true;
    writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
    return { manifest, updated: existing, created: false };
  }

  // The site stays on the latest stable release, so a candidate archives and replaces nothing.
  const candidate = version.includes('-');
  const previous = manifest.releases.find((entry) => entry.version === manifest.current);
  if (!candidate && !previous?.archived) {
    throw new Error(
      `previous current release ${manifest.current} is not archived; run ` +
        `\`task docs:archive\` (or node scripts/archive.mjs ${manifest.current}) first`,
    );
  }

  const changelog = join(root, 'content', 'changelog', changelogFile(version));
  if (!existsSync(changelog)) {
    throw new Error(
      `missing changelog entry content/changelog/${changelogFile(version)}; add it before releasing ${version}`,
    );
  }

  const created = { version, released: releaseDate, archived: false, cratesPublished };
  manifest.releases.push(created);
  if (!candidate) manifest.current = version;
  writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
  return { manifest, updated: created, created: true };
}

function parseArgs(argv) {
  let version;
  let date;
  let cratesPublished = false;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--date') {
      date = argv[++index];
      if (!date) throw new Error('--date needs a YYYY-MM-DD value');
    } else if (arg === '--crates-published') {
      cratesPublished = true;
    } else if (arg.startsWith('-')) {
      throw new Error(`unknown flag ${arg}`);
    } else if (!version) {
      version = arg;
    } else {
      throw new Error(`unexpected argument ${arg}`);
    }
  }
  if (!version) {
    throw new Error('usage: release.mjs <version> [--date YYYY-MM-DD] [--crates-published]');
  }
  return { version, date, cratesPublished };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const { version, date, cratesPublished } = parseArgs(process.argv.slice(2));
    const result = releaseVersion(DOCS_ROOT, version, {
      ...(date ? { date } : {}),
      cratesPublished,
    });
    console.log(
      result.created
        ? version.includes('-')
          ? `added release candidate ${version}; ${result.manifest.current} stays current`
          : `released ${version} as the current documentation version`
        : `updated metadata for ${version}`,
    );
  } catch (error) {
    console.error(`release: ${error.message}`);
    process.exit(1);
  }
}
