import assert from 'node:assert/strict';
import { globSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import test from 'node:test';

const DOCS_ROOT = fileURLToPath(new URL('..', import.meta.url));
const VIDEOS = `${DOCS_ROOT}/public/videos`;
const PARTS = ['-dark.mp4', '-dark.webp', '-light.mp4', '-light.webp', '.vtt'];

const shown = globSync('content/{latest,versions/*}/**/*.mdx', { cwd: DOCS_ROOT }).flatMap((page) =>
  [...readFileSync(`${DOCS_ROOT}/${page}`, 'utf8').matchAll(/^<Video name="([^"]*)" title="([^"]*)" length="([^"]*)" \/>$/gm)],
);
const names = [...new Set(shown.map(([, name]) => name))].sort();

// The player asks for the dark edition and the captions only when a visitor presses play,
// so a page with one of them missing looks whole.
test('every video on a page has both editions, their posters, and captions, and no file is left over', () => {
  assert.ok(names.length >= 4);
  assert.deepEqual(readdirSync(VIDEOS).sort(), names.flatMap((name) => PARTS.map((part) => name + part)).sort());
});

test('a video names its length in minutes and seconds', () => {
  assert.deepEqual(shown.map(([, , , length]) => length).filter((length) => !/^\d+:[0-5]\d$/.test(length)), []);
});

// Git keeps every edition of a file for good, so a video is made small before it is added.
test('no video is larger than 2 MB', () => {
  const large = readdirSync(VIDEOS).filter((file) => statSync(`${VIDEOS}/${file}`).size > 2_000_000);
  assert.deepEqual(large, []);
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
