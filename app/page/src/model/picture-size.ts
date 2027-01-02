import type { Bytes } from "./bytes";

/** More dots than these are not drawn: a small file can ask for more memory than there is. */
export const DOTS_MOST = 120_000_000;
/** So much from the beginning of a picture says how large it is. A camera puts its own notes before that. */
export const HEAD = 256 * 1024;

/** The same of a whole file: a camera can put a lot before the size, and some formats have it further in. */
export async function sizeOf(file: Bytes): Promise<{ width: number; height: number } | null> {
  const head = await file.read(0, HEAD);
  const known = sizeIn(head);
  if (known || head.length < 30) return known;
  const view = (it: Uint8Array) => new DataView(it.buffer, it.byteOffset, it.length);
  if (head[0] === 0xff && head[1] === 0xd8) {
    // Each part says how long it is, and the size stands in one of the first.
    for (let at = 2, parts = 0; parts < 2000 && at + 9 < file.size; parts += 1) {
      const it = await file.read(at, at + 9);
      if (it.length < 9 || it[0] !== 0xff) return null;
      const kind = it[1]!;
      if (kind === 0xff) at += 1;
      else if (kind >= 0xc0 && kind <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(kind)) return { width: view(it).getUint16(7), height: view(it).getUint16(5) };
      else at += 2 + Math.max(2, view(it).getUint16(2));
    }
    return null;
  }
  const isLittle = head[0] === 0x49 && head[1] === 0x49 && head[2] === 42;
  if (isLittle || (head[0] === 0x4d && head[1] === 0x4d && head[3] === 42)) {
    const from = view(head).getUint32(4, isLittle);
    const list = await file.read(from, from + 2 + 12 * 200);
    if (list.length < 2) return null;
    const said = new Map<number, number>();
    for (let n = 0; n < view(list).getUint16(0, isLittle) && 2 + n * 12 + 12 <= list.length; n += 1) {
      const at = 2 + n * 12;
      said.set(view(list).getUint16(at, isLittle), view(list).getUint16(at + 2, isLittle) === 3 ? view(list).getUint16(at + 8, isLittle) : view(list).getUint32(at + 8, isLittle));
    }
    const [width, height] = [said.get(256), said.get(257)];
    return width && height ? { width, height } : null;
  }
  // An icon has several pictures, and each is a whole PNG or a BMP without its first bytes.
  if (head[0] === 0 && head[1] === 0 && head[2] === 1 && head[3] === 0) {
    let best: { width: number; height: number } | null = null;
    for (let n = 0; n < Math.min(64, view(head).getUint16(4, true)) && 22 + n * 16 <= head.length; n += 1) {
      const from = view(head).getUint32(6 + n * 16 + 12, true);
      const it = await file.read(from, from + 40);
      if (it.length < 30) return null;
      const one = sizeIn(it) ?? { width: Math.abs(view(it).getInt32(4, true)), height: Math.abs(view(it).getInt32(8, true)) / 2 };
      if (!best || one.width * one.height > best.width * best.height) best = one;
    }
    return best;
  }
  return null;
}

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
