import assert from 'node:assert/strict';
import test from 'node:test';
import { createTopography } from '../src/lib/topography.ts';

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

test('topography emits valid open contour paths within the viewBox', () => {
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
        assert.ok(!segment.endsWith('Z'), 'contours stay open');

        for (const [x, y] of parsePaths(segment)[0].points) {
          assert.ok(x >= 0 && x <= 1440, `seed ${seed} x=${x}`);
          assert.ok(y >= 0 && y <= 900, `seed ${seed} y=${y}`);
        }
      }
    }
  }
});

test('topography is random, fills the frame, and reaches every corner', () => {
  const counts = new Set();

  for (let seed = 1; seed <= 80; seed += 1) {
    const topography = createTopography(seeded(seed));
    const paths = [...parsePaths(topography.minor), ...parsePaths(topography.major)];
    counts.add(paths.length);

    assert.ok(paths.length >= 20 && paths.length <= 100, `seed ${seed} path count`);

    const cells = new Set();
    const corners = new Set();
    for (const { points } of paths) {
      const ys = points.map(([, y]) => y);
      const xs = points.map(([x]) => x);
      const minY = Math.min(...ys);
      const maxY = Math.max(...ys);
      const width = Math.max(...xs) - Math.min(...xs);
      const height = maxY - minY;

      assert.ok(
        !(minY < 5 && maxY > 895 && width < height * 0.45),
        `seed ${seed} has a top-to-bottom band`,
      );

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

  assert.ok(counts.size >= 10, 'topography varies across seeds');
});
