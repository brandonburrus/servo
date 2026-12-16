// Procedural topography for the home-page backdrop. Each page load draws a
// fresh smooth field, extracts contours with marching squares, and renders them
// as centripetal Catmull-Rom curves in a 1440x900 viewBox.

export interface TopographyPaths {
  minor: string;
  major: string;
}

type Point = readonly [number, number];
type RandomSource = () => number;

interface Feature {
  cx: number;
  cy: number;
  rx: number;
  ry: number;
  cos: number;
  sin: number;
  amplitude: number;
}

interface Wave {
  amplitude: number;
  fx: number;
  fy: number;
  phase: number;
}

interface Warp {
  amplitude: number;
  detail: number;
  fx: number;
  fy: number;
  gx: number;
  gy: number;
  phaseA: number;
  phaseB: number;
  phaseC: number;
  phaseD: number;
}

interface Field {
  features: Feature[];
  waves: Wave[];
  warp: Warp;
}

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
const ASPECT = WIDTH / HEIGHT;
const STRIDE = COLS + 1;
const VERTICAL_OFFSET = (ROWS + 1) * STRIDE;
const TAU = Math.PI * 2;
const LEVEL_COUNT = 19;
const LEVEL_LOW = 0.03;
const LEVEL_HIGH = 0.95;
const SIMPLIFY_TOLERANCE = 1.15;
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

function range(rand: RandomSource, min: number, max: number): number {
  return min + (max - min) * rand();
}

function createFeature(
  cx: number,
  cy: number,
  rx: number,
  ry: number,
  amplitude: number,
  angle = 0,
): Feature {
  return {
    cx,
    cy,
    rx,
    ry,
    cos: Math.cos(angle),
    sin: Math.sin(angle),
    amplitude,
  };
}

function createWarp(
  rand: RandomSource,
  amplitudeMin: number,
  amplitudeMax: number,
  detailMin: number,
  detailMax: number,
): Warp {
  return {
    amplitude: range(rand, amplitudeMin, amplitudeMax),
    detail: range(rand, detailMin, detailMax),
    fx: range(rand, 0.5, 1),
    fy: range(rand, 0.5, 1),
    gx: range(rand, 0.7, 1.3),
    gy: range(rand, 0.7, 1.3),
    phaseA: range(rand, 0, TAU),
    phaseB: range(rand, 0, TAU),
    phaseC: range(rand, 0, TAU),
    phaseD: range(rand, 0, TAU),
  };
}

function createWave(rand: RandomSource): Wave {
  // Keep the wave vector away from horizontal so contour bands stay
  // horizontal-to-diagonal instead of running top edge to bottom edge.
  const normalAngle = range(rand, 0.74, Math.PI - 0.74);
  const frequency = range(rand, 0.8, 1.7);
  return {
    amplitude: range(rand, 0.06, 0.12),
    fx: Math.cos(normalAngle) * frequency,
    fy: Math.sin(normalAngle) * frequency,
    phase: range(rand, 0, TAU),
  };
}

function createField(rand: RandomSource): Field {
  const flipX = rand() < 0.5;
  const flipY = rand() < 0.5;
  const placeX = (x: number) => (flipX ? 1 - x : x);
  const placeY = (y: number) => (flipY ? 1 - y : y);

  const primaryStronger = rand() < 0.5;
  const primaryAmp = range(rand, 0.86, 1.18) * (primaryStronger ? 1 : 0.9);
  const secondaryAmp = range(rand, 0.74, 1.08) * (primaryStronger ? 0.88 : 1);

  const features: Feature[] = [
    createFeature(
      placeX(range(rand, -0.18, -0.04)),
      placeY(range(rand, -0.15, -0.02)),
      range(rand, 0.28, 0.44),
      range(rand, 0.32, 0.52),
      primaryAmp,
      range(rand, -0.22, 0.22),
    ),
    createFeature(
      placeX(range(rand, 1.04, 1.18)),
      placeY(range(rand, 1.02, 1.15)),
      range(rand, 0.26, 0.4),
      range(rand, 0.3, 0.46),
      secondaryAmp,
      range(rand, -0.22, 0.22),
    ),
  ];

  const waves: Wave[] = [createWave(rand), createWave(rand)];
  if (rand() < 0.5) waves.push(createWave(rand));

  return {
    features,
    waves,
    warp: createWarp(rand, 0.016, 0.036, 0.006, 0.014),
  };
}

function sampleField(field: Field, x: number, y: number): number {
  const { warp, features, waves } = field;
  const u =
    x +
    warp.amplitude * Math.sin(TAU * (warp.fx * y + 0.15 * x) + warp.phaseA) +
    warp.detail * Math.sin(TAU * (warp.gy * y - warp.gx * x) + warp.phaseB);
  const v =
    y +
    warp.amplitude * Math.sin(TAU * (warp.fy * x + 0.12 * y) + warp.phaseC) +
    warp.detail * Math.sin(TAU * (warp.gx * x + warp.gy * y) + warp.phaseD);

  let height = 0;
  for (const feature of features) {
    const dx = u - feature.cx;
    const dy = v - feature.cy;
    const localX = dx * feature.cos + dy * feature.sin;
    const localY = -dx * feature.sin + dy * feature.cos;
    const distance = (localX / feature.rx) ** 2 + (localY / feature.ry) ** 2;
    if (distance < 26) height += feature.amplitude * Math.exp(-0.5 * distance);
  }
  const px = (u - 0.5) * ASPECT;
  const py = v - 0.5;
  for (const wave of waves) {
    height += wave.amplitude * Math.sin(TAU * (wave.fx * px + wave.fy * py) + wave.phase);
  }
  return height;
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

  for (const { points, closed } of polylines) {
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

  for (const polyline of raw) {
    if (polyline.closed) continue;
    const simplified = simplify(polyline.points, false, SIMPLIFY_TOLERANCE);
    const sampled = resample(simplified, false);
    if (!sampled) continue;
    paths.push({ points: sampled, closed: false });
  }

  return paths;
}

function sampleGrid(field: ReturnType<typeof createField>): Float32Array {
  const values = new Float32Array(STRIDE * (ROWS + 1));
  for (let row = 0; row <= ROWS; row += 1) {
    const y = row / ROWS;
    for (let col = 0; col <= COLS; col += 1) {
      values[row * STRIDE + col] = sampleField(field, col / COLS, y);
    }
  }
  return values;
}

function quantileLevels(values: Float32Array): Array<{ value: number; major: boolean }> {
  const sorted = Array.from(values).sort((a, b) => a - b);
  const levels: Array<{ value: number; major: boolean }> = [];

  for (let index = 0; index < LEVEL_COUNT; index += 1) {
    const quantile = LEVEL_LOW + ((LEVEL_HIGH - LEVEL_LOW) * index) / (LEVEL_COUNT - 1);
    const value = sorted[Math.round(quantile * (sorted.length - 1))];
    levels.push({ value, major: index % 5 === 2 });
  }

  return levels;
}

export function createTopography(rand: RandomSource = Math.random): TopographyPaths {
  const field = createField(rand);
  const values = sampleGrid(field);
  const minor: RawPolyline[] = [];
  const major: RawPolyline[] = [];

  for (const level of quantileLevels(values)) {
    const paths = finalizePolylines(extractLevel(values, level.value));
    if (level.major) major.push(...paths);
    else minor.push(...paths);
  }

  return {
    minor: buildPath(minor),
    major: buildPath(major),
  };
}
