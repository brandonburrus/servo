/**
 * Servo's mark with a little depth, in dots, as the terminal draws it behind an empty conversation
 * (`plugins/tui/src/logo.rs`). It sways about its upright axis and turns in its own plane.
 */
export const DOTS = 96;
export const SWAY_TIME = 16;
export const TURN_TIME = 60;

const REACH = 354;
const HALF_STROKE = 22;
const DEPTH = 64;
const SLICES = 10;
const EYE = 2600;
const SWAY = 0.593;
const LEAN = 0.244;
const RINGS = [233.46, 63];
/** The spokes and teeth, from its center: where each starts, and how far it goes. */
const STROKES = [
  [63, 0, 309, 0], [178.84, 150.07, 236.71, 198.62], [40.54, 229.92, 53.66, 304.31],
  [-31.5, 54.56, -154.5, 267.6], [-219.38, 79.85, -290.37, 105.68],
  [-219.38, -79.85, -290.37, -105.68], [-31.5, -54.56, -154.5, -267.6],
  [40.54, -229.92, 53.66, -304.31], [178.84, -150.07, 236.71, -198.62],
].map(([x, y, toX, toY]) => [x!, y!, toX! - x!, toY! - y!] as const);

const NONE = 0;
export const FRONT = 1;
export const SIDE = 2;

/** How it stands `time` seconds after it began, a byte for each dot, row by row. */
export function facesAt(time: number, out = new Uint8Array(DOTS * DOTS)): Uint8Array {
  const part = (whole: number) => ((time % whole) / whole) * 2 * Math.PI;
  const sway = -SWAY * Math.cos(part(SWAY_TIME));
  const turn = part(TURN_TIME);
  const [sinSway, cosSway, sinTurn, cosTurn, sinLean, cosLean] = [
    Math.sin(sway), Math.cos(sway), Math.sin(turn), Math.cos(turn), Math.sin(LEAN), Math.cos(LEAN),
  ];
  const unit = (2 * REACH) / DOTS;
  for (let row = 0; row < DOTS; row += 1) {
    for (let column = 0; column < DOTS; column += 1) {
      const x = (column + 0.5 - DOTS / 2) * unit;
      const y = (row + 0.5 - DOTS / 2) * unit;
      let face = NONE;
      if (x * x + y * y <= REACH * REACH) {
        const atEye = sinSway * x - cosSway * sinLean * y;
        const perStep = atEye / EYE + cosSway * cosLean;
        for (let slice = 0; slice <= SLICES; slice += 1) {
          const along = ((DEPTH * slice) / SLICES - atEye) / perStep;
          const spread = 1 + along / EYE;
          const across = x * spread;
          const down = y * spread;
          const u = cosSway * across + sinSway * sinLean * down - sinSway * cosLean * along;
          const v = cosLean * down + sinLean * along;
          // The turn is undone, so the mark itself never moves.
          if (isOn(u * cosTurn + v * sinTurn, v * cosTurn - u * sinTurn)) {
            face = slice === 0 ? FRONT : SIDE;
            break;
          }
        }
      }
      // Every other dot, so the side is the darker of the two.
      out[row * DOTS + column] = face === SIDE && (column + row) % 2 ? NONE : face;
    }
  }
  return out;
}

/** Whether `(u, v)`, from the center of the flat mark, is on one of its lines. */
function isOn(u: number, v: number): boolean {
  const out = Math.sqrt(u * u + v * v);
  if (out > REACH) return false;
  for (const ring of RINGS) if (Math.abs(out - ring) <= HALF_STROKE) return true;
  for (const [x, y, alongX, alongY] of STROKES) {
    const length = alongX * alongX + alongY * alongY;
    const near = Math.min(Math.max(((u - x) * alongX + (v - y) * alongY) / length, 0), 1);
    const dx = u - x - near * alongX;
    const dy = v - y - near * alongY;
    if (dx * dx + dy * dy <= HALF_STROKE * HALF_STROKE) return true;
  }
  return false;
}
