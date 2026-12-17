// Trace contours through a fresh random height map on each page load.

export interface TopographyPaths {
  minor: string;
  major: string;
}

type Point = readonly [number, number];
type RandomSource = () => number;

interface RawPolyline {
  points: Point[];
  closed: boolean;
}

const WIDTH = 1440;
const HEIGHT = 900;
const COLS = 200;
const ROWS = 125;
const CELL_X = WIDTH / COLS;
const CELL_Y = HEIGHT / ROWS;
const STRIDE = COLS + 1;
const VERTICAL_OFFSET = (ROWS + 1) * STRIDE;
const LEVEL_COUNT = 20;
const MIN_FEATURE_DISTANCE = HEIGHT * 0.45;
const SIMPLIFY_TOLERANCE = 0.15;
const RESAMPLE_STEP = 26;
const MIN_PATH_LENGTH = 42;

const OPEN_CASES: Record<number, readonly number[]> = {
  1: [3, 0],
  2: [0, 1],
  3: [3, 1],
  4: [1, 2],
  6: [0, 2],
  7: [2, 3],
  8: [2, 3],
  9: [0, 2],
  11: [1, 2],
  12: [3, 1],
  13: [0, 1],
  14: [3, 0],
};

// Cubic B-splines blend four neighboring heights without seams between cells.
function interpolate(heights: number[], position: number): number {
  const i = Math.floor(position);
  const t = position - i;
  const s = 1 - t;
  return (
    heights[i] * s ** 3 +
    heights[i + 1] * (4 - 6 * t ** 2 + 3 * t ** 3) +
    heights[i + 2] * (4 - 6 * s ** 2 + 3 * s ** 3) +
    heights[i + 3] * t ** 3
  ) / 6;
}

function edgePoint(
  values: Float32Array,
  edge: number,
  row: number,
  col: number,
  level: number,
): { id: number; point: Point } {
  const index = row * STRIDE + col;
  switch (edge) {
    case 0: {
      const a = values[index];
      const b = values[index + 1];
      const t = (level - a) / (b - a);
      return {
        id: row * STRIDE + col,
        point: [(col + t) * CELL_X, row * CELL_Y],
      };
    }
    case 1: {
      const a = values[index + 1];
      const b = values[index + STRIDE + 1];
      const t = (level - a) / (b - a);
      return {
        id: VERTICAL_OFFSET + row * STRIDE + col + 1,
        point: [(col + 1) * CELL_X, (row + t) * CELL_Y],
      };
    }
    case 2: {
      const a = values[index + STRIDE];
      const b = values[index + STRIDE + 1];
      const t = (level - a) / (b - a);
      return {
        id: (row + 1) * STRIDE + col,
        point: [(col + t) * CELL_X, (row + 1) * CELL_Y],
      };
    }
    default: {
      const a = values[index];
      const b = values[index + STRIDE];
      const t = (level - a) / (b - a);
      return {
        id: VERTICAL_OFFSET + row * STRIDE + col,
        point: [col * CELL_X, (row + t) * CELL_Y],
      };
    }
  }
}

function addSegment(
  adjacency: Map<number, number[]>,
  points: Map<number, Point>,
  a: { id: number; point: Point },
  b: { id: number; point: Point },
): void {
  if (!points.has(a.id)) points.set(a.id, a.point);
  if (!points.has(b.id)) points.set(b.id, b.point);

  const aNeighbors = adjacency.get(a.id);
  if (aNeighbors) aNeighbors.push(b.id);
  else adjacency.set(a.id, [b.id]);

  const bNeighbors = adjacency.get(b.id);
  if (bNeighbors) bNeighbors.push(a.id);
  else adjacency.set(b.id, [a.id]);
}

function tracePolylines(
  adjacency: Map<number, number[]>,
  points: Map<number, Point>,
): RawPolyline[] {
  const polylines: RawPolyline[] = [];
  const visited = new Set<number>();

  const traceOpen = (start: number) => {
    const chain: Point[] = [];
    let previous = -1;
    let current = start;
    while (current !== -1) {
      visited.add(current);
      chain.push(points.get(current)!);
      const neighbors = adjacency.get(current)!;
      let next = -1;
      for (const candidate of neighbors) {
        if (candidate !== previous && !visited.has(candidate)) {
          next = candidate;
          break;
        }
      }
      previous = current;
      current = next;
    }
    polylines.push({ points: chain, closed: false });
  };

  for (const [node, neighbors] of adjacency) {
    if (neighbors.length === 1 && !visited.has(node)) traceOpen(node);
  }

  for (const [node, neighbors] of adjacency) {
    if (visited.has(node) || neighbors.length === 0) continue;
    const loop: Point[] = [];
    let previous = -1;
    let current = node;
    while (current !== -1) {
      visited.add(current);
      loop.push(points.get(current)!);
      const next = adjacency
        .get(current)!
        .find((candidate) => candidate !== previous && !visited.has(candidate));
      previous = current;
      current = next ?? -1;
    }
    if (loop.length >= 3) polylines.push({ points: loop, closed: true });
  }

  return polylines;
}

function extractLevel(
  values: Float32Array,
  level: number,
): RawPolyline[] {
  const adjacency = new Map<number, number[]>();
  const points = new Map<number, Point>();

  for (let row = 0; row < ROWS; row += 1) {
    for (let col = 0; col < COLS; col += 1) {
      const index = row * STRIDE + col;
      const tl = values[index];
      const tr = values[index + 1];
      const br = values[index + STRIDE + 1];
      const bl = values[index + STRIDE];
      const code =
        (tl > level ? 1 : 0) |
        (tr > level ? 2 : 0) |
        (br > level ? 4 : 0) |
        (bl > level ? 8 : 0);
      if (code === 0 || code === 15) continue;

      const centerInside = (tl + tr + br + bl) / 4 > level;
      let pairs: readonly (readonly number[])[];

      if (code === 5) pairs = centerInside ? [[0, 1], [2, 3]] : [[3, 0], [1, 2]];
      else if (code === 10) pairs = centerInside ? [[3, 0], [1, 2]] : [[0, 1], [2, 3]];
      else pairs = [OPEN_CASES[code]];

      for (const pair of pairs) {
        const first = edgePoint(values, pair[0], row, col, level);
        const second = edgePoint(values, pair[1], row, col, level);
        addSegment(adjacency, points, first, second);
      }
    }
  }

  return tracePolylines(adjacency, points);
}

function squaredDistance(a: Point, b: Point): number {
  const dx = a[0] - b[0];
  const dy = a[1] - b[1];
  return dx * dx + dy * dy;
}

function pointLineDistance(point: Point, start: Point, end: Point): number {
  const dx = end[0] - start[0];
  const dy = end[1] - start[1];
  const lengthSquared = dx * dx + dy * dy;
  if (lengthSquared === 0) return Math.sqrt(squaredDistance(point, start));
  const t = Math.max(0, Math.min(1, ((point[0] - start[0]) * dx + (point[1] - start[1]) * dy) / lengthSquared));
  const x = start[0] + t * dx;
  const y = start[1] + t * dy;
  return Math.hypot(point[0] - x, point[1] - y);
}

function simplifyOpen(points: Point[], tolerance: number): Point[] {
  if (points.length <= 2) return points;
  const keep = new Uint8Array(points.length);
  keep[0] = 1;
  keep[points.length - 1] = 1;
  const stack: Array<[number, number]> = [[0, points.length - 1]];

  while (stack.length) {
    const [start, end] = stack.pop()!;
    let maxDistance = 0;
    let maxIndex = -1;
    for (let index = start + 1; index < end; index += 1) {
      const distance = pointLineDistance(points[index], points[start], points[end]);
      if (distance > maxDistance) {
        maxDistance = distance;
        maxIndex = index;
      }
    }
    if (maxDistance > tolerance && maxIndex !== -1) {
      keep[maxIndex] = 1;
      stack.push([start, maxIndex], [maxIndex, end]);
    }
  }

  return points.filter((_, index) => keep[index] === 1);
}

function simplify(points: Point[], closed: boolean, tolerance: number): Point[] {
  if (!closed || points.length < 4) return simplifyOpen(points, tolerance);

  let farIndex = 1;
  let farDistance = -1;
  for (let index = 1; index < points.length; index += 1) {
    const distance = squaredDistance(points[0], points[index]);
    if (distance > farDistance) {
      farDistance = distance;
      farIndex = index;
    }
  }
  if (farIndex === 0) return points;

  const first = simplifyOpen(points.slice(0, farIndex + 1), tolerance);
  const second = simplifyOpen(points.slice(farIndex).concat([points[0]]), tolerance);
  return first.concat(second.slice(1, -1));
}

function polylineLength(points: Point[], closed: boolean): number {
  let length = 0;
  for (let index = 1; index < points.length; index += 1) {
    length += Math.hypot(
      points[index][0] - points[index - 1][0],
      points[index][1] - points[index - 1][1],
    );
  }
  if (closed && points.length > 1) {
    const first = points[0];
    const last = points[points.length - 1];
    length += Math.hypot(first[0] - last[0], first[1] - last[1]);
  }
  return length;
}

function resample(points: Point[], closed: boolean): Point[] | null {
  if (points.length < 2) return null;
  const totalLength = polylineLength(points, closed);
  if (totalLength < MIN_PATH_LENGTH) return null;

  const intervals = Math.max(1, Math.round(totalLength / RESAMPLE_STEP));
  if (closed && intervals < 3) return null;

  const spacing = totalLength / intervals;
  const samples: Point[] = [];
  const targetCount = closed ? intervals : intervals + 1;
  const segmentCount = closed ? points.length : points.length - 1;

  let segmentIndex = 0;
  let walked = 0;
  const segmentLength = (index: number) => {
    const start = points[index];
    const end = points[(index + 1) % points.length];
    return Math.hypot(end[0] - start[0], end[1] - start[1]);
  };
  let currentSegmentLength = segmentLength(0);

  for (let sample = 0; sample < targetCount; sample += 1) {
    const target = sample === 0 ? 0 : sample * spacing;
    if (!closed && sample === targetCount - 1) {
      samples.push(points[points.length - 1]);
      break;
    }
    while (
      segmentIndex < segmentCount - 1 &&
      walked + currentSegmentLength < target - 1e-9
    ) {
      walked += currentSegmentLength;
      segmentIndex += 1;
      currentSegmentLength = segmentLength(segmentIndex);
    }
    const start = points[segmentIndex];
    const end = points[(segmentIndex + 1) % points.length];
    const t = currentSegmentLength === 0 ? 0 : (target - walked) / currentSegmentLength;
    samples.push([
      start[0] + (end[0] - start[0]) * t,
      start[1] + (end[1] - start[1]) * t,
    ]);
  }

  return samples;
}

function formatNumber(value: number): string {
  const rounded = Math.round(value * 10) / 10;
  const normalized = Object.is(rounded, -0) ? 0 : rounded;
  return Number.isInteger(normalized) ? String(normalized) : normalized.toFixed(1);
}

function controlPoints(p0: Point, p1: Point, p2: Point, p3: Point): [Point, Point] {
  const d1 = Math.hypot(p1[0] - p0[0], p1[1] - p0[1]) ** 0.5;
  const d2 = Math.hypot(p2[0] - p1[0], p2[1] - p1[1]) ** 0.5;
  const d3 = Math.hypot(p3[0] - p2[0], p3[1] - p2[1]) ** 0.5;

  const denominator1 = 3 * d1 * (d1 + d2);
  const denominator2 = 3 * d3 * (d3 + d2);
  const d1Squared = d1 * d1;
  const d2Squared = d2 * d2;
  const d3Squared = d3 * d3;

  const b1: Point = [
    (d1Squared * p2[0] - d2Squared * p0[0] + (2 * d1Squared + 3 * d1 * d2 + d2Squared) * p1[0]) / denominator1,
    (d1Squared * p2[1] - d2Squared * p0[1] + (2 * d1Squared + 3 * d1 * d2 + d2Squared) * p1[1]) / denominator1,
  ];
  const b2: Point = [
    (d3Squared * p1[0] - d2Squared * p3[0] + (2 * d3Squared + 3 * d3 * d2 + d2Squared) * p2[0]) / denominator2,
    (d3Squared * p1[1] - d2Squared * p3[1] + (2 * d3Squared + 3 * d3 * d2 + d2Squared) * p2[1]) / denominator2,
  ];
  return [b1, b2];
}

function reflect(anchor: Point, away: Point): Point {
  return [2 * anchor[0] - away[0], 2 * anchor[1] - away[1]];
}

function buildPath(polylines: RawPolyline[]): string {
  const parts: string[] = [];

  for (const line of polylines) {
    const { closed } = line;
    const points = line.points;
    if (points.length < 2) continue;
    if (closed && points.length < 3) continue;

    let path = `M${formatNumber(points[0][0])} ${formatNumber(points[0][1])}`;
    const count = points.length;
    const segmentCount = closed ? count : count - 1;

    for (let index = 0; index < segmentCount; index += 1) {
      const p1 = points[index];
      const p2 = points[(index + 1) % count];
      let p0: Point;
      let p3: Point;

      if (closed) {
        p0 = points[(index - 1 + count) % count];
        p3 = points[(index + 2) % count];
      } else {
        p0 = index === 0 ? reflect(p1, p2) : points[index - 1];
        p3 = index + 2 >= count ? reflect(p2, p1) : points[index + 2];
      }

      const [b1, b2] = controlPoints(p0, p1, p2, p3);
      path += `C${formatNumber(b1[0])} ${formatNumber(b1[1])} ${formatNumber(b2[0])} ${formatNumber(b2[1])} ${formatNumber(p2[0])} ${formatNumber(p2[1])}`;
    }

    if (closed) path += 'Z';
    parts.push(path);
  }

  return parts.join('');
}

function finalizePolylines(raw: RawPolyline[]): RawPolyline[] {
  const paths: RawPolyline[] = [];

  for (const { points, closed } of raw) {
    const simplified = simplify(points, closed, SIMPLIFY_TOLERANCE);
    const sampled = resample(simplified, closed);
    if (!sampled) continue;
    paths.push({ points: sampled, closed });
  }

  return paths;
}

function sampleGrid(rand: RandomSource): Float32Array {
  const spacing = 260 + rand() * 160;
  const columns = Array.from({ length: Math.floor(WIDTH / spacing) + 4 }, () =>
    Array.from({ length: Math.floor(HEIGHT / spacing) + 4 }, () => rand() * 2 - 1),
  );
  const values = new Float32Array(STRIDE * (ROWS + 1));
  for (let row = 0; row <= ROWS; row += 1) {
    const heights = columns.map((column) => interpolate(column, (row * CELL_Y) / spacing));
    for (let col = 0; col <= COLS; col += 1) {
      values[row * STRIDE + col] = interpolate(heights, (col * CELL_X) / spacing);
    }
  }
  return values;
}

function hasSeparatedFeatures(values: Float32Array): boolean {
  const marginX = Math.floor(COLS / 8);
  const marginY = Math.floor(ROWS / 8);
  const features: Point[] = [];
  let hasPeak = false;
  let hasValley = false;
  for (let row = 1; row < ROWS; row += 1) {
    for (let col = 1; col < COLS; col += 1) {
      const i = row * STRIDE + col;
      const h = values[i];
      if (h > values[i - 1] && h < values[i + 1]) continue;
      if (h < values[i - 1] && h > values[i + 1]) continue;
      const neighbors = [
        values[i - STRIDE - 1], values[i - STRIDE], values[i - STRIDE + 1],
        values[i - 1], values[i + 1],
        values[i + STRIDE - 1], values[i + STRIDE], values[i + STRIDE + 1],
      ];
      const peak = h >= Math.max(...neighbors);
      const valley = h <= Math.min(...neighbors);
      if (!peak && !valley) continue;
      if (
        row >= marginY && row <= ROWS - marginY &&
        col >= marginX && col <= COLS - marginX
      ) return false;
      const point: Point = [col * CELL_X, row * CELL_Y];
      if (features.some((other) => squaredDistance(point, other) < MIN_FEATURE_DISTANCE ** 2)) {
        return false;
      }
      features.push(point);
      hasPeak ||= peak;
      hasValley ||= valley;
    }
  }
  return hasPeak && hasValley;
}

function chooseTerrain(rand: RandomSource): Float32Array {
  for (let attempt = 0; attempt < 32; attempt += 1) {
    const candidate = sampleGrid(rand);
    if (hasSeparatedFeatures(candidate)) return candidate;
  }

  // Bound retries without flattening the terrain: place a pair on opposite edges.
  const horizontal = rand() < 0.5;
  const edge = (inset: number): Point => {
    const along = 0.1 + rand() * 0.8;
    return horizontal ? [inset * WIDTH, along * HEIGHT] : [along * WIDTH, inset * HEIGHT];
  };
  const peak = edge(0.08 + rand() * 0.03);
  const valley = edge(0.89 + rand() * 0.03);
  const radius = 75 + rand() * 70;
  return Float32Array.from({ length: STRIDE * (ROWS + 1) }, (_, i) => {
    const point: Point = [(i % STRIDE) * CELL_X, Math.floor(i / STRIDE) * CELL_Y];
    return Math.log(
      (radius ** 2 + squaredDistance(point, valley)) /
      (radius ** 2 + squaredDistance(point, peak)),
    );
  });
}

export function createTopography(rand: RandomSource = Math.random): TopographyPaths {
  const values = chooseTerrain(rand);
  const low = values.reduce((a, b) => Math.min(a, b));
  const high = values.reduce((a, b) => Math.max(a, b));
  const minor: RawPolyline[] = [];
  const major: RawPolyline[] = [];

  for (let index = 1; index <= LEVEL_COUNT; index += 1) {
    const level = low + ((high - low) * index) / (LEVEL_COUNT + 1);
    const paths = finalizePolylines(extractLevel(values, level));
    if (index % 5 === 0) major.push(...paths);
    else minor.push(...paths);
  }

  return {
    minor: buildPath(minor),
    major: buildPath(major),
  };
}
