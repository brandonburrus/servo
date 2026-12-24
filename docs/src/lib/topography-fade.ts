// The cover over the contours, which dissolves along Perlin noise to reveal them.

export const FADE_WIDTH = 160;
export const FADE_HEIGHT = 100;
export const FADE_MS = 2200;

const CELLS_ACROSS = 5;
const OCTAVES = 3;
/** How much of the fade one point takes. Lower is a harder edge. */
const SOFTNESS = 0.45;

function perlin(rand: () => number, columns: number, rows: number): (x: number, y: number) => number {
  const stride = columns + 1;
  const angles = Float32Array.from({ length: stride * (rows + 1) }, () => rand() * Math.PI * 2);
  const ease = (t: number) => t * t * t * (t * (t * 6 - 15) + 10);
  return (x, y) => {
    const column = Math.min(Math.floor(x), columns - 1);
    const row = Math.min(Math.floor(y), rows - 1);
    const dx = x - column;
    const dy = y - row;
    const corner = (right: number, down: number) => {
      const angle = angles[(row + down) * stride + column + right];
      return Math.cos(angle) * (dx - right) + Math.sin(angle) * (dy - down);
    };
    const across = ease(dx);
    const top = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * across;
    const bottom = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * across;
    return top + (bottom - top) * ease(dy);
  };
}

/** Fractal Perlin noise over the cover, stretched to fill 0 to 1. */
export function createFadeNoise(rand: () => number = Math.random): Float32Array {
  const values = new Float32Array(FADE_WIDTH * FADE_HEIGHT);
  for (let octave = 0; octave < OCTAVES; octave += 1) {
    const cell = FADE_WIDTH / (CELLS_ACROSS * 2 ** octave);
    const noise = perlin(rand, Math.ceil(FADE_WIDTH / cell), Math.ceil(FADE_HEIGHT / cell));
    for (let index = 0; index < values.length; index += 1) {
      const x = (index % FADE_WIDTH) / cell;
      const y = Math.floor(index / FADE_WIDTH) / cell;
      values[index] += noise(x, y) / 2 ** octave;
    }
  }
  const low = values.reduce((a, b) => Math.min(a, b));
  const high = values.reduce((a, b) => Math.max(a, b));
  return values.map((value) => (value - low) / (high - low));
}

/** Cover opacity where the noise is `noise`: 1 everywhere at progress 0, and 0 everywhere at 1. */
export function coverOpacity(noise: number, progress: number): number {
  const t = Math.min(1, Math.max(0, (noise - progress) / SOFTNESS + 1 - progress));
  return t * t * (3 - 2 * t);
}
