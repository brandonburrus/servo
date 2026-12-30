import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, globSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { fetchVideos, pinVideos, readManifest, shownVideos, videoFiles } from './videos.mjs';

const VIDEOS = fileURLToPath(new URL('../public/videos', import.meta.url));
const shown = shownVideos();
const names = [...new Set(shown.map(({ name }) => name))].sort();

// The player asks for the dark edition and the captions only when a visitor presses play,
// so a page with one of them missing looks whole.
test('every video on a page is pinned in both themes and has posters and captions, and nothing is left over', () => {
  const { commit, files } = readManifest();
  assert.match(commit, /^[0-9a-f]{40,64}$/);
  assert.ok(names.length >= 4);
  assert.deepEqual(Object.keys(files).sort(), videoFiles(shown));
  const beside = globSync('**/*.{webp,vtt}', { cwd: VIDEOS }).sort();
  assert.deepEqual(beside, names.flatMap((name) => [`${name}-dark.webp`, `${name}-light.webp`, `${name}.vtt`]).sort());
});

// The notes are how a change finds the videos that it makes wrong.
test('every video has a note, and every note has a video', () => {
  const notes = globSync('*/*.md', { cwd: fileURLToPath(new URL('../videos', import.meta.url)) });
  assert.deepEqual(notes.map((note) => note.slice(0, -3)).sort(), names);
});

test('a video is in the folder of a docs section', () => {
  assert.deepEqual(names.filter((name) => !/^[a-z-]+\/[a-z0-9-]+$/.test(name)), []);
});

test('a video names its length in minutes and seconds', () => {
  assert.deepEqual(shown.map(({ length }) => length).filter((length) => !/^\d+:[0-5]\d$/.test(length)), []);
});

test('captions follow one another without overlapping', () => {
  const seconds = (stamp) => stamp.split(':').reduce((total, part) => total * 60 + Number(part), 0);
  for (const name of names) {
    const captions = readFileSync(`${VIDEOS}/${name}.vtt`, 'utf8');
    assert.match(captions, /^WEBVTT\n\n/);
    const times = [...captions.matchAll(/^(\S+) --> (\S+)$/gm)].flatMap(([, from, to]) => [seconds(from), seconds(to)]);
    assert.ok(times.length > 2, name);
    assert.deepEqual(times, [...times].sort((a, b) => a - b), name);
  }
});

const sha256 = (text) => createHash('sha256').update(text).digest('hex');

/** A docs folder with one page that shows one video, and a manifest that names its files. */
function site(files = { 'start/a-dark.mp4': sha256('dark'), 'start/a-light.mp4': sha256('light') }) {
  const root = mkdtempSync(join(tmpdir(), 'servo-videos-'));
  mkdirSync(join(root, 'content/latest/start'), { recursive: true });
  writeFileSync(join(root, 'content/latest/start/a.mdx'), '<Video name="start/a" title="A" length="0:10" />\n');
  writeFileSync(join(root, 'videos.json'), JSON.stringify({ commit: 'c0', files }));
  return { root, file: (name) => join(root, 'public/videos', name) };
}

/** Answers for `<commit>/<file>`, and counts what it was asked. */
function served(answers) {
  const asked = [];
  const fetch = async (url) => {
    const path = url.split('/').slice(-3).join('/');
    asked.push(path);
    const answer = answers[path] ?? 404;
    if (answer instanceof Error) throw answer;
    return typeof answer === 'number' ? new Response('', { status: answer }) : new Response(answer);
  };
  return { asked, options: { fetch, wait: 0 } };
}

test('videos come from the named commit, and one that is in place is not downloaded again', async () => {
  const { root, file } = site();
  const { asked, options } = served({ 'c0/start/a-dark.mp4': 'dark', 'c0/start/a-light.mp4': 'light' });
  assert.deepEqual(await fetchVideos(root, options), []);
  assert.equal(readFileSync(file('start/a-dark.mp4'), 'utf8'), 'dark');
  writeFileSync(file('start/a-light.mp4'), 'older');
  assert.deepEqual(await fetchVideos(root, options), []);
  assert.equal(readFileSync(file('start/a-light.mp4'), 'utf8'), 'light');
  assert.deepEqual(asked.sort(), ['c0/start/a-dark.mp4', 'c0/start/a-light.mp4', 'c0/start/a-light.mp4']);
});

test('a host that cannot be reached is asked again and then reported', async () => {
  const { root, file } = site();
  const { asked, options } = served({ 'c0/start/a-dark.mp4': new Error('offline'), 'c0/start/a-light.mp4': 503 });
  assert.deepEqual(await fetchVideos(root, options), [
    'cannot download start/a-dark.mp4 (offline)',
    'cannot download start/a-light.mp4 (HTTP 503)',
  ]);
  assert.equal(asked.length, 6);
  assert.ok(!existsSync(file('start/a-dark.mp4')));
});

test('a file with another checksum, or one the commit lacks, is an error and is not kept', async () => {
  const { root, file } = site();
  const wrong = served({ 'c0/start/a-dark.mp4': 'other', 'c0/start/a-light.mp4': 'light' });
  await assert.rejects(fetchVideos(root, wrong.options), /start\/a-dark\.mp4 has checksum/);
  assert.ok(!existsSync(file('start/a-dark.mp4')));
  await assert.rejects(fetchVideos(root, served({}).options), /commit c0 of doc-videos has no start\/a-dark\.mp4/);
});

test('pinning names the commit and the files the pages show, and refuses a large one', async () => {
  const { root } = site({});
  const { options } = served({ 'c1/start/a-dark.mp4': 'dark', 'c1/start/a-light.mp4': 'light' });
  await pinVideos(root, 'c1', options);
  const pinned = { commit: 'c1', files: { 'start/a-dark.mp4': sha256('dark'), 'start/a-light.mp4': sha256('light') } };
  assert.deepEqual(readManifest(root), pinned);
  const large = served({ 'c2/start/a-dark.mp4': 'x'.repeat(2_000_001), 'c2/start/a-light.mp4': 'light' });
  await assert.rejects(pinVideos(root, 'c2', large.options), /start\/a-dark\.mp4 is 2\.0 MB/);
  assert.deepEqual(readManifest(root), pinned);
});
