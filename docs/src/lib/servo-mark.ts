/**
 * The Servo mark that stands behind an empty conversation in the terminal, drawn in the dots
 * of braille cells. The shape and the pose are those of `plugins/tui/src/logo.rs`.
 */

const STROKES = [
  [63, 0, 309, 0],
  [178.84, 150.07, 236.71, 198.62],
  [40.54, 229.92, 53.66, 304.31],
  [-31.5, 54.56, -154.5, 267.6],
  [-219.38, 79.85, -290.37, 105.68],
  [-219.38, -79.85, -290.37, -105.68],
  [-31.5, -54.56, -154.5, -267.6],
  [40.54, -229.92, 53.66, -304.31],
  [178.84, -150.07, 236.71, -198.62],
] as const;
const RINGS = [233.46, 63];
const HALF_STROKE = 22;
const REACH = 354;
const DEPTH = 64;
const SLICES = 10;
const EYE = 2600;
const SWAY = 0.593;
const LEAN = 0.244;
const SWAY_MS = 16_000;
const TURN_MS = 60_000;
/** How long a pose holds. */
export const POSE_MS = 99;
export const SHORTEST = 12;
export const TALLEST = 24;

function onMark(u: number, v: number): boolean {
  const out = Math.hypot(u, v);
  if (out > REACH) return false;
  if (RINGS.some((ring) => Math.abs(out - ring) <= HALF_STROKE)) return true;
  return STROKES.some(([x1, y1, x2, y2]) => {
    const [dx, dy] = [x2 - x1, y2 - y1];
    const part = Math.min(1, Math.max(0, ((u - x1) * dx + (v - y1) * dy) / (dx * dx + dy * dy)));
    return Math.hypot(u - x1 - part * dx, v - y1 - part * dy) <= HALF_STROKE;
  });
}

/**
 * The mark as it stands after `ms`, in `rows` rows of four dots each: the dots of its face
 * and of its depth, as SVG paths that a round line cap makes visible. One unit is one dot.
 */
export function markPaths(rows: number, ms: number): { face: string; side: string } {
  const sway = -SWAY * Math.cos((ms / SWAY_MS) * 2 * Math.PI);
  const turn = (ms / TURN_MS) * 2 * Math.PI;
  const [sinSway, cosSway] = [Math.sin(sway), Math.cos(sway)];
  const [sinLean, cosLean] = [Math.sin(LEAN), Math.cos(LEAN)];
  const [sinTurn, cosTurn] = [Math.sin(turn), Math.cos(turn)];
  const meets = (x: number, y: number): 'face' | 'side' | null => {
    const atEye = sinSway * x - cosSway * sinLean * y;
    const perStep = atEye / EYE + cosSway * cosLean;
    for (let slice = 0; slice <= SLICES; slice += 1) {
      const along = ((DEPTH * slice) / SLICES - atEye) / perStep;
      const spread = 1 + along / EYE;
      const [across, down] = [x * spread, y * spread];
      const u = cosSway * across + sinSway * sinLean * down - sinSway * cosLean * along;
      const v = cosLean * down + sinLean * along;
      if (onMark(u * cosTurn + v * sinTurn, v * cosTurn - u * sinTurn)) {
        return slice === 0 ? 'face' : 'side';
      }
    }
    return null;
  };

  const dots = rows * 4;
  const unit = (2 * REACH) / dots;
  const paths = { face: '', side: '' };
  for (let row = 0; row < dots; row += 1) {
    for (let column = 0; column < dots; column += 1) {
      const met = meets((column + 0.5 - dots / 2) * unit, (row + 0.5 - dots / 2) * unit);
      if (!met || (met === 'side' && (row + column) % 2 === 1)) continue;
      paths[met] += `M${column + 0.5} ${row + 0.5}h0`;
    }
  }
  return paths;
}
