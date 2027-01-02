/** More dots than these are not drawn: a small file can ask for more memory than there is. */
export const DOTS_MOST = 120_000_000;
/** So much from the beginning of a picture says how large it is. A camera puts its own notes before that. */
export const HEAD = 256 * 1024;

/** How large a picture says it is, before any of it is drawn. Nothing where its format is not known here. */
export function sizeIn(it: Uint8Array): { width: number; height: number } | null {
  const view = new DataView(it.buffer, it.byteOffset, it.length);
  const has = (text: string, at = 0) => [...text].every((one, n) => it[at + n] === one.charCodeAt(0));
  const of = (width: number, height: number) => (width > 0 && height > 0 ? { width, height } : null);
  if (it.length < 30) return null;
  if (has("\x89PNG")) return of(view.getUint32(16), view.getUint32(20));
  if (has("GIF8")) return of(view.getUint16(6, true), view.getUint16(8, true));
  if (has("BM")) return of(Math.abs(view.getInt32(18, true)), Math.abs(view.getInt32(22, true)));
  if (has("RIFF") && has("WEBP", 8)) {
    if (has("VP8X", 12)) return of((view.getUint32(24, true) & 0xffffff) + 1, (view.getUint32(26, true) >>> 8) + 1);
    if (has("VP8L", 12)) {
      const bits = view.getUint32(21, true);
      return of((bits & 0x3fff) + 1, ((bits >>> 14) & 0x3fff) + 1);
    }
    return of(view.getUint16(26, true) & 0x3fff, view.getUint16(28, true) & 0x3fff);
  }
  if (it[0] === 0xff && it[1] === 0xd8)
    for (let at = 2; at + 9 < it.length;) {
      if (it[at] !== 0xff) return null;
      const kind = it[at + 1]!;
      if (kind === 0xff) at += 1;
      // The frame, apart from what only looks like one.
      else if (kind >= 0xc0 && kind <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(kind)) return of(view.getUint16(at + 7), view.getUint16(at + 5));
      else at += 2 + Math.max(2, view.getUint16(at + 2));
    }
  // AVIF and HEIC have it in a box of its own.
  if (has("ftyp", 4)) {
    let best: { width: number; height: number } | null = null;
    for (let at = 8; at + 16 <= it.length; at += 1)
      if (it[at] === 0x69 && has("ispe", at)) {
        const one = of(view.getUint32(at + 8), view.getUint32(at + 12));
        if (one && (!best || one.width * one.height > best.width * best.height)) best = one;
      }
    return best;
  }
  return null;
}
