import type { Bytes } from "./bytes";

/**
 * What is in an archive, as a list. Nothing of it is written anywhere or opened, so an archive in an archive is one more name. What an
 * archive says of itself can be made to harm who believes it, so every number has a limit, and none decides how much memory is taken.
 */
export interface Listed {
  files: Packed[];
  format: string;
  /** There are more than are listed, for this reason. */
  isCut: boolean;
}
export interface Packed {
  path: string;
  /** What the archive says. Nothing where it says nothing. */
  bytes: number | null;
}

/** More names are not listed. */
export const FILES_MOST = 20_000;
/** A list in a zip that is longer is not read. */
const INDEX_MOST = 16 * 1024 * 1024;
/** So much is unpacked to find the names, and then thrown away. */
export const UNPACKED_MOST = 512 * 1024 * 1024;
/** And for so long, in milliseconds. */
const PATIENCE = 5000;
const NAME_MOST = 4096;

const words = new TextDecoder();
/** The name as it can stand in a list. A name can have signs in it that turn it around or break the line. */
const named = (bytes: Uint8Array) => words.decode(bytes.subarray(0, NAME_MOST)).replace(/^(?:\.\/)+/, "");

export async function listed(it: Bytes, isOver: () => boolean = () => false): Promise<Listed> {
  const head = await it.read(0, 512);
  if (head[0] === 0x50 && head[1] === 0x4b) return ofZip(it);
  if (head[0] === 0x1f && head[1] === 0x8b) return ofGzip(it, head, isOver);
  const names = new Names();
  // Only the heads are read, and not what stands between them.
  const ends = performance.now() + PATIENCE;
  for (let at = 0; at + 512 <= it.size;) {
    if (isOver() || names.isFull || performance.now() > ends) return { files: names.files, format: "TAR", isCut: true };
    const step = names.takes(await it.read(at, at + 512));
    if (step === null) break;
    const { skip, reads } = step;
    if (reads) names.told(reads, await it.read(at + 512, at + 512 + Math.min(reads === "x" ? skip : NAME_MOST, skip, META_MOST)));
    at += 512 + skip;
  }
  if (!names.hasAny) throw new Error("It is no archive that can be read");
  return { files: names.files, format: "TAR", isCut: false };
}

// Zip: the list stands at its end

const END = 22;
async function ofZip(it: Bytes): Promise<Listed> {
  const damaged = () => new Error("The list at its end is damaged");
  const from = Math.max(0, it.size - 65_536 - END);
  const tail = await it.read(from, it.size);
  const view = new DataView(tail.buffer, tail.byteOffset, tail.length);
  let at = tail.length - END;
  while (at >= 0 && view.getUint32(at, true) !== 0x06054b50) at -= 1;
  if (at < 0) throw damaged();
  let [count, size, start] = [view.getUint16(at + 10, true), view.getUint32(at + 12, true), view.getUint32(at + 16, true)];
  if ((count === 0xffff || size === 0xffffffff || start === 0xffffffff) && at >= 20 && view.getUint32(at - 20, true) === 0x07064b50) {
    const far = Number(view.getBigUint64(at - 12, true));
    const more = await it.read(far, far + 56);
    const own = new DataView(more.buffer, more.byteOffset, more.length);
    if (more.length < 56 || own.getUint32(0, true) !== 0x06064b50) throw damaged();
    [count, size, start] = [Number(own.getBigUint64(32, true)), Number(own.getBigUint64(40, true)), Number(own.getBigUint64(48, true))];
  }
  if (start + size > it.size) throw damaged();
  const index = await it.read(start, start + Math.min(size, INDEX_MOST));
  const own = new DataView(index.buffer, index.byteOffset, index.length);
  const files: Packed[] = [];
  let isCut = size > INDEX_MOST;
  for (let to = 0; to + 46 <= index.length;) {
    if (own.getUint32(to, true) !== 0x02014b50) throw damaged();
    if (files.length >= FILES_MOST) {
      isCut = true;
      break;
    }
    const [name, extra, note] = [own.getUint16(to + 28, true), own.getUint16(to + 30, true), own.getUint16(to + 32, true)];
    if (to + 46 + name > index.length) break;
    const path = named(index.subarray(to + 46, to + 46 + name));
    const bytes = own.getUint32(to + 24, true);
    // A folder ends in a slash, and shows by the files in it. Zip64 keeps the size elsewhere.
    if (path && !path.endsWith("/")) files.push({ path, bytes: bytes === 0xffffffff ? null : bytes });
    to += 46 + name + extra + note;
  }
  return { files, format: "ZIP", isCut: isCut || (count > files.length && count > FILES_MOST) };
}

// Tar: a head of 512 bytes before each file

const META_MOST = 64 * 1024;
/** The names that the heads of a tar say. */
class Names {
  readonly files: Packed[] = [];
  hasAny = false;
  private long: string | null = null;
  private longSize: number | null = null;

  get isFull() {
    return this.files.length >= FILES_MOST;
  }
  /** What a head says: how many bytes to leave out, and whether they are about the next file. Null at the end. */
  takes(head: Uint8Array): { skip: number; reads: "x" | "L" | null } | null {
    if (head.length < 512 || head.every((it) => it === 0)) return null;
    let sum = 0;
    for (let at = 0; at < 512; at += 1) sum += at >= 148 && at < 156 ? 32 : head[at]!;
    if (sum !== octal(head.subarray(148, 156))) {
      if (!this.hasAny) return null;
      throw new Error("A part of it is damaged");
    }
    this.hasAny = true;
    const kind = String.fromCharCode(head[156]!);
    const size = octal(head.subarray(124, 136));
    const bytes = this.longSize ?? size;
    const skip = Math.ceil(bytes / 512) * 512;
    // One that leads back would be read for ever.
    if (!Number.isSafeInteger(skip) || skip < 0) throw new Error("A part of it is damaged");
    if (kind === "x" || kind === "L") return { skip, reads: kind };
    const prefix = head[257] === 0x75 ? until(head.subarray(345, 500)) : "";
    const path = this.long ?? `${prefix ? `${prefix}/` : ""}${until(head.subarray(0, 100))}`;
    this.long = this.longSize = null;
    if ((kind === "0" || kind === "\0" || kind === "7") && !path.endsWith("/")) this.files.push({ path: path.replace(/^(?:\.\/)+/, ""), bytes });
    // A link has no bytes of its own, whatever its head says.
    return { skip: /[1-6]/.test(kind) ? 0 : skip, reads: null };
  }
  /** What stands between two heads and is about the next file. */
  told(kind: "x" | "L", bytes: Uint8Array) {
    if (kind === "L") {
      this.long = until(bytes);
      return;
    }
    for (let at = 0; at < bytes.length;) {
      const space = bytes.indexOf(0x20, at);
      const length = Number(words.decode(bytes.subarray(at, Math.max(at, space))));
      if (space < 0 || !Number.isInteger(length) || length <= space - at + 1) return;
      const [, key, value] = /^([^=]*)=([^]*)\n?$/.exec(words.decode(bytes.subarray(space + 1, at + length))) ?? [];
      if (key === "path") this.long = value!.replace(/\n$/, "").slice(0, NAME_MOST);
      if (key === "size" && /^\d{1,15}\n?$/.test(value!)) this.longSize = Number(value);
      at += length;
    }
  }
}
const until = (bytes: Uint8Array) => {
  const end = bytes.indexOf(0);
  return named(end < 0 ? bytes : bytes.subarray(0, end));
};
/** A number of a tar, which is written in eights, or in bytes when it is large. */
function octal(bytes: Uint8Array): number {
  if (bytes[0]! & 0x80) return bytes.subarray(1).reduce((all, it) => all * 256 + it, 0);
  const text = words.decode(bytes).replace(/[\0 ]+/g, " ").trim();
  return /^[0-7]*$/.test(text) ? parseInt(text || "0", 8) : NaN;
}

// Gzip: it has to be unpacked to be looked into

/** So little goes in at once that what comes out of it, at most a thousand times as much, has room. */
const SIP = 4096;
async function ofGzip(it: Bytes, head: Uint8Array, isOver: () => boolean): Promise<Listed> {
  const ends = performance.now() + PATIENCE;
  let at = 0;
  let some: Uint8Array = new Uint8Array();
  let used = 0;
  const source = new ReadableStream<Uint8Array<ArrayBuffer>>({
    async pull(to) {
      if (used >= some.length) {
        some = await it.read(at, at + 1024 * 1024);
        at += some.length;
        used = 0;
      }
      if (!some.length) return to.close();
      to.enqueue(some.slice(used, used + SIP) as Uint8Array<ArrayBuffer>);
      used += SIP;
    },
  }, { highWaterMark: 0 });
  const reader = source.pipeThrough(new DecompressionStream("gzip"), {}).getReader();
  const names = new Names();
  let [count, skip] = [0, 0];
  let rest = new Uint8Array();
  let reads: "x" | "L" | null = null;
  let isCut = false;
  let isTar: boolean | null = null;
  try {
    out: for (;;) {
      const { done, value } = await reader.read().catch((error: unknown) => {
        // What came before the damage is there all the same.
        if (names.hasAny) return { done: true as const, value: undefined };
        throw error;
      });
      if (done) break;
      count += value.length;
      let from = 0;
      for (;;) {
        // What stands between two heads is thrown away as it comes.
        if (skip && !reads) {
          const gone = Math.min(skip, value.length - from);
          skip -= gone;
          from += gone;
        }
        const wants = reads ? Math.min(skip, META_MOST) : 512;
        if (skip && !reads) break;
        const more = value.subarray(from, from + wants - rest.length);
        const all = new Uint8Array(rest.length + more.length);
        all.set(rest);
        all.set(more, rest.length);
        from += more.length;
        rest = all;
        if (rest.length < wants) break;
        rest = new Uint8Array();
        if (reads) {
          names.told(reads, all);
          skip -= wants;
          reads = null;
          continue;
        }
        const step = names.takes(all);
        isTar ??= step !== null;
        if (!step) break out;
        ({ skip, reads } = step);
        if (reads && !skip) reads = null;
        if (names.isFull) {
          isCut = true;
          break out;
        }
      }
      if (isOver() || names.isFull || count > UNPACKED_MOST || performance.now() > ends) {
        isCut = true;
        break;
      }
    }
  } finally {
    void reader.cancel().catch(() => {});
  }
  if (isTar) return { files: names.files, format: "TAR, gzip", isCut };
  return { files: [{ path: nameIn(head), bytes: null }], format: "Gzip", isCut: false };
}
/** The name of the one file in a gzip that is no tar. */
function nameIn(head: Uint8Array): string {
  const flags = head[3]!;
  let at = 10;
  if (flags & 4) at += 2 + head[10]! + head[11]! * 256;
  const name = flags & 8 ? until(head.subarray(at)) : "";
  return name || "One file without a name";
}

/** One row of the list: a folder, or a file in the one above it. */
export type Row = { is: "folder"; path: string } | { is: "file"; name: string; path: string; bytes: number | null; isInside: boolean };
/** The files under their folders, each in its order. */
export function rowsIn(files: Packed[]): Row[] {
  const by = new Map<string, Packed[]>();
  for (const it of files) {
    const folder = it.path.slice(0, Math.max(0, it.path.lastIndexOf("/")));
    const own = by.get(folder);
    if (own) own.push(it);
    else by.set(folder, [it]);
  }
  const order = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  const folders = [...by.keys()].sort(order);
  // What is in no folder stands last, as in the tree.
  if (folders[0] === "") folders.push(folders.shift()!);
  return folders.flatMap((folder): Row[] => [
    ...(folder ? [{ is: "folder" as const, path: folder }] : []),
    ...by.get(folder)!.sort((a, b) => order(a.path, b.path)).map((it) => ({ is: "file" as const, name: it.path.slice(folder ? folder.length + 1 : 0), path: it.path, bytes: it.bytes, isInside: !!folder })),
  ]);
}
