#!/usr/bin/env node
// Downloads the videos the pages show from the `doc-videos` branch into public/videos/,
// which git ignores. `videos.json` names the commit and the checksum of each file.
//
//   node scripts/videos.mjs        download what is missing or differs
//   node scripts/videos.mjs pin    name the newest commit of the branch, and its checksums
//
// Without a network it warns and goes on, unless SERVO_DOCS_VIDEOS=required, as it is
// where the site is deployed. A file that is not the one named is an error everywhere.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, globSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const DOCS_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const REPOSITORY = 'brandonburrus/servo';
const BRANCH = 'doc-videos';
const MAX_BYTES = 2_000_000;
const ATTEMPTS = 3;

/** GitHub could not be asked, which says nothing about the file. */
class Unreachable extends Error {}

export const videosRequired = () => process.env.SERVO_DOCS_VIDEOS === 'required';

export const readManifest = (root = DOCS_ROOT) =>
  JSON.parse(readFileSync(join(root, 'videos.json'), 'utf8'));

/** The attributes of every video that a current or archived page shows. */
export function shownVideos(root = DOCS_ROOT) {
  return globSync('content/{latest,versions/*}/**/*.mdx', { cwd: root }).flatMap((page) =>
    [...readFileSync(join(root, page), 'utf8').matchAll(/<Video\s([^>]*)\/>/g)].map(([, attributes]) =>
      Object.fromEntries([...attributes.matchAll(/(\w+)="([^"]*)"/g)].map(([, key, value]) => [key, value])),
    ),
  );
}

/** The files of those videos, each once. */
export const videoFiles = (videos) =>
  [...new Set(videos.flatMap(({ name }) => [`${name}-dark.mp4`, `${name}-light.mp4`]))].sort();

const checksum = (bytes) => createHash('sha256').update(bytes).digest('hex');

async function download(commit, file, { fetch = globalThis.fetch, wait = 1000 } = {}) {
  const url = `https://raw.githubusercontent.com/${REPOSITORY}/${commit}/${file}`;
  for (let attempt = 1; ; attempt += 1) {
    let problem;
    let last = attempt === ATTEMPTS;
    try {
      const response = await fetch(url, { signal: AbortSignal.timeout(30_000) });
      if (response.ok) return Buffer.from(await response.arrayBuffer());
      if (response.status === 404) throw new Error(`commit ${commit} of ${BRANCH} has no ${file}`);
      problem = `HTTP ${response.status}`;
    } catch (error) {
      if (error.message.startsWith('commit ')) throw error;
      problem = error.cause?.code ?? error.message;
      // One wait is enough to know that a network answers nothing.
      last ||= error.name === 'TimeoutError';
    }
    if (last) throw new Unreachable(`cannot download ${file} (${problem})`);
    await new Promise((done) => setTimeout(done, wait * attempt));
  }
}

/** Puts each file of the manifest in place, and returns the ones it could not reach. */
export async function fetchVideos(root = DOCS_ROOT, options = {}) {
  const { commit, files } = readManifest(root);
  const folder = join(root, 'public', 'videos');
  const results = await Promise.allSettled(
    Object.entries(files).map(async ([file, expected]) => {
      const target = join(folder, file);
      mkdirSync(dirname(target), { recursive: true });
      if (existsSync(target) && checksum(readFileSync(target)) === expected) return;
      const bytes = await download(commit, file, options);
      const found = checksum(bytes);
      if (found !== expected) throw new Error(`${file} has checksum ${found}, and videos.json names ${expected}`);
      const partial = `${target}.part-${process.pid}`;
      writeFileSync(partial, bytes);
      renameSync(partial, target);
    }),
  );
  const problems = results.filter(({ status }) => status === 'rejected').map(({ reason }) => reason);
  const wrong = problems.find((problem) => !(problem instanceof Unreachable));
  if (wrong) throw wrong;
  return problems.map(({ message }) => message);
}

/** Names `commit` in videos.json, with the checksum of each file the pages show. */
export async function pinVideos(root, commit, options = {}) {
  const files = {};
  for (const file of videoFiles(shownVideos(root))) {
    const bytes = await download(commit, file, options);
    if (bytes.length > MAX_BYTES) {
      throw new Error(`${file} is ${(bytes.length / 1e6).toFixed(1)} MB, and a video may have ${MAX_BYTES / 1e6} MB`);
    }
    files[file] = checksum(bytes);
  }
  writeFileSync(join(root, 'videos.json'), `${JSON.stringify({ commit, files }, null, 2)}\n`);
}

async function main([command]) {
  if (command === 'pin') {
    const refs = execFileSync('git', ['ls-remote', `https://github.com/${REPOSITORY}.git`, `refs/heads/${BRANCH}`]);
    const commit = refs.toString().split('\t')[0];
    if (!commit) throw new Error(`there is no branch ${BRANCH}`);
    await pinVideos(DOCS_ROOT, commit);
    console.log(`videos.json now names ${commit}`);
  } else if (command !== undefined) {
    throw new Error(`unknown command "${command}"`);
  }
  const missing = await fetchVideos();
  if (missing.length === 0) return;
  if (videosRequired()) throw new Error(missing.join('\n'));
  console.warn(`videos: ${missing.join('\nvideos: ')}\nvideos: going on without them, so their pages show only the poster`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(`videos: ${error.message}`);
    process.exit(1);
  });
}
