import type * as Servo from "servo-protocol";
import { bytesOf } from "./pictures";
import { Problem, type Server } from "./server";

/** What is in a file that is not read as text. Parts of it are asked for, so that a large one takes no longer to open than a small one. */
export interface Bytes {
  readonly size: number;
  /** The bytes from `from` up to `to`, or to the end of the file. */
  read(from: number, to: number): Promise<Uint8Array>;
}

/** The most that Servo hands out at once. */
const PART = 2 * 1024 * 1024;
/** A file as it came whole. */
export const held = (all: Uint8Array): Bytes => ({ size: all.length, read: (from, to) => Promise.resolve(all.slice(from, to)) });

/** The file at `path`, as it is now. Once it is another one, reading goes on with an error, and never with parts of both. */
export async function opened(server: Pick<Server, "ask">, root: string, path: string): Promise<Bytes & { version: string }> {
  const part = (offset: number, limit: number, version: string | null) => server.ask("files.part", { root, path, offset, limit, version });
  const first = await part(0, 4096, null);
  const head = bytesOf(first.data_b64);
  const { bytes: size, version } = first;
  return {
    size, version,
    async read(from, to) {
      const end = Math.min(to, size);
      if (from >= end) return new Uint8Array();
      if (end <= head.length) return head.slice(from, end);
      const all = new Uint8Array(end - from);
      for (let at = from; at < end;) {
        const some = bytesOf((await part(at, Math.min(PART, end - at), version)).data_b64);
        if (!some.length) throw new Problem("The file ended while it was read", "Open it again.", "warning");
        all.set(some, at - from);
        at += some.length;
      }
      return all;
    },
  };
}

/** One state of a file that changed. `ask` reads from an offset on. */
export async function before(ask: (offset: number) => Promise<Servo.BlobPart>): Promise<Bytes> {
  const first = await ask(0);
  const all = new Uint8Array(first.bytes);
  let part = first;
  for (let at = 0; ;) {
    const some = bytesOf(part.data_b64);
    all.set(some.subarray(0, all.length - at), at);
    at += some.length;
    if (part.next == null || !some.length) return held(all.subarray(0, at));
    part = await ask(at);
  }
}

/** All of `it`, and how much of it is there so far. Nothing once `isOver`. */
export async function whole(it: Bytes, isOver: () => boolean = () => false, heard: (part: number) => void = () => {}): Promise<Uint8Array<ArrayBuffer> | null> {
  const all = new Uint8Array(it.size);
  for (let at = 0; at < it.size; at += PART) {
    const some = await it.read(at, at + PART);
    if (isOver()) return null;
    all.set(some, at);
    heard((at + some.length) / it.size);
  }
  return all;
}

/** A size as people say it. */
export function sized(bytes: number): string {
  if (bytes < 1000) return `${bytes} ${bytes === 1 ? "byte" : "bytes"}`;
  const units = ["KB", "MB", "GB", "TB"];
  let n = bytes / 1000;
  let at = 0;
  while (n >= 999.5 && at < units.length - 1) [n, at] = [n / 1000, at + 1];
  return `${n < 10 && at > 0 ? n.toFixed(1) : Math.round(n).toLocaleString("en-US")} ${units[at]}`;
}
