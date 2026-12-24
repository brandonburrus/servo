import assert from 'node:assert/strict';
import test from 'node:test';
import { createTopography } from '../src/lib/topography.ts';
import { coverOpacity, createFadeNoise, FADE_HEIGHT, FADE_WIDTH } from '../src/lib/topography-fade.ts';

const PATH_PATTERN =
  /^M-?\d+(?:\.\d+)? -?\d+(?:\.\d+)?(?:C(?:-?\d+(?:\.\d+)? ){5}-?\d+(?:\.\d+)?)*Z?$/;

function seeded(seed) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let value = state;
    value = Math.imul(value ^ (value >>> 15), value | 1);
    value ^= value + Math.imul(value ^ (value >>> 7), value | 61);
    return ((value ^ (value >>> 14)) >>> 0) / 4294967296;
  };
}

function parsePaths(data) {
  return (data.match(/M[^M]+/g) ?? []).map((segment) => {
    const numbers = segment.match(/-?\d+(?:\.\d+)?/g).map(Number);
    const points = [[numbers[0], numbers[1]]];
    for (let index = 2; index + 5 < numbers.length; index += 6) {
      points.push([numbers[index + 4], numbers[index + 5]]);
    }
    return { points, closed: segment.endsWith('Z') };
  });
}

test('topography is deterministic per seed and varies across seeds', () => {
  const first = createTopography(seeded(42));
  const second = createTopography(seeded(42));
  const other = createTopography(seeded(43));

  assert.deepEqual(first, second);
  assert.notDeepEqual(first, other);
});

test('random terrain can produce both enclosed peaks and open contours', () => {
  const paths = [];
  for (let seed = 1; seed <= 5; seed += 1) {
    const { minor, major } = createTopography(seeded(seed));
    paths.push(...parsePaths(minor + major));
  }
  assert.ok(paths.some((path) => path.closed));
  assert.ok(paths.some((path) => !path.closed));
});

test('topography emits valid contour paths within the viewBox', () => {
  for (let seed = 1; seed <= 80; seed += 1) {
    const topography = createTopography(seeded(seed));
    const paths = parsePaths(topography.minor);
    const major = parsePaths(topography.major);

    assert.ok(paths.length > 0, `seed ${seed} has minor paths`);
    assert.ok(major.length > 0, `seed ${seed} has major paths`);

    for (const data of [topography.minor, topography.major]) {
      assert.doesNotMatch(data, /NaN|Infinity/);

      for (const segment of data.match(/M[^M]+/g) ?? []) {
        assert.match(segment, PATH_PATTERN);

        for (const [x, y] of parsePaths(segment)[0].points) {
          assert.ok(x >= 0 && x <= 1440, `seed ${seed} x=${x}`);
          assert.ok(y >= 0 && y <= 900, `seed ${seed} y=${y}`);
        }
      }
    }
  }
});

test('topography is random, fills the frame, and reaches every corner', () => {
  const fields = new Set();

  for (let seed = 1; seed <= 80; seed += 1) {
    const topography = createTopography(seeded(seed));
    const paths = [...parsePaths(topography.minor), ...parsePaths(topography.major)];
    fields.add(`${topography.minor}|${topography.major}`);

    assert.ok(paths.length >= 20 && paths.length <= 100, `seed ${seed} path count`);

    const cells = new Set();
    const corners = new Set();
    for (const { points } of paths) {
      for (const [x, y] of points) {
        const col = Math.min(11, Math.floor((x / 1440) * 12));
        const row = Math.min(3, Math.floor((y / 900) * 4));
        cells.add(`${col},${row}`);
        if ((col <= 1 || col >= 10) && (row === 0 || row === 3)) {
          corners.add(`${col <= 1 ? 'l' : 'r'}${row === 0 ? 't' : 'b'}`);
        }
      }
    }

    assert.ok(cells.size >= 40, `seed ${seed} covers the viewport (${cells.size}/48 tiles)`);
    assert.ok(corners.size >= 3, `seed ${seed} reaches the corners`);
  }

  assert.ok(fields.size >= 10, 'topography varies across seeds');
});

test('the noise cover is random per seed and spans the whole fade', () => {
  const noise = createFadeNoise(seeded(7));
  assert.equal(noise.length, FADE_WIDTH * FADE_HEIGHT);
  assert.equal(Math.min(...noise), 0);
  assert.equal(Math.max(...noise), 1);
  assert.deepEqual(noise, createFadeNoise(seeded(7)));
  assert.notDeepEqual(noise, createFadeNoise(seeded(8)));
});

test('the noise cover is smooth, so it dissolves in patches and not as static', () => {
  const noise = createFadeNoise(seeded(7));
  for (let index = 1; index < noise.length; index += 1) {
    if (index % FADE_WIDTH === 0) continue;
    assert.ok(Math.abs(noise[index] - noise[index - 1]) < 0.15);
  }
});

test('the cover hides everything at the start and nothing at the end', () => {
  for (const noise of [0, 0.5, 1]) {
    assert.equal(coverOpacity(noise, 0), 1);
    assert.equal(coverOpacity(noise, 1), 0);
  }
  assert.ok(coverOpacity(0.2, 0.5) < coverOpacity(0.8, 0.5));
});
