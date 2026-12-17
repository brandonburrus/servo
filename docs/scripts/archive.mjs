#!/usr/bin/env node
// Freeze the current documentation into content/versions/<version> and record
// it as an archived release. Archives are immutable: an existing directory is
// never overwritten.
import { cpSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const DOCS_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');

export function archiveVersion(root, version) {
  const manifestPath = join(root, 'versions.json');
  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
  const target = version ?? manifest.current;

  if (target !== manifest.current) {
    throw new Error(
      `only the current docs (${manifest.current}) can be archived; ${target} is not current`,
    );
  }
  const release = manifest.releases.find((entry) => entry.version === target);
  if (!release) throw new Error(`versions.json has no release entry for ${target}`);
  if (release.archived) throw new Error(`${target} is already archived in versions.json`);

  const latestDir = join(root, 'content', 'latest');
  if (!existsSync(latestDir)) throw new Error(`missing ${latestDir}`);
  const archiveDir = join(root, 'content', 'versions', target);
  if (existsSync(archiveDir)) {
    throw new Error(`content/versions/${target} already exists; archives are immutable`);
  }

  mkdirSync(dirname(archiveDir), { recursive: true });
  const staging = `${archiveDir}.staging-${process.pid}`;
  try {
    cpSync(latestDir, staging, { recursive: true });
    renameSync(staging, archiveDir);
  } catch (error) {
    rmSync(staging, { recursive: true, force: true });
    throw error;
  }

  release.archived = true;
  manifest.releases = manifest.releases.map((entry) => (entry === release ? release : entry));
  writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
  return { version: target, archiveDir, manifest };
}

function main(argv) {
  const version = argv[0] && !argv[0].startsWith('-') ? argv[0] : undefined;
  const result = archiveVersion(DOCS_ROOT, version);
  console.log(`archived ${result.version} docs to content/versions/${result.version}/`);
  console.log(
    `versions.json now records ${result.version} as archived; run ` +
      '`node scripts/release.mjs <next-version>` (or task docs:release) to name the new current release',
  );
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(`archive: ${error.message}`);
    process.exit(1);
  }
}
