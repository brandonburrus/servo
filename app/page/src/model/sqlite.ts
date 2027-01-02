import type { Bytes } from "./bytes";

/**
 * Reads a SQLite database as its format is written down (sqlite.org/fileformat.html), and only looks: no SQL runs and nothing is locked or
 * written. The file is anybody's, so each page is followed once at most, and rows and bytes have a limit.
 */
export interface Table {
  name: string;
  columns: Column[];
  root: number;
  /** It has no numbers for its rows, and its rows stand in an index. */
  isIndexed: boolean;
}
interface Column {
  name: string;
  /** Its value is the number of the row. */
  isRow: boolean;
  /** What a row has that was written before the column came. */
  other: string | null;
}
export interface Rows {
  rows: (string | null)[][];
  /** There are more than were read. */
  hasMore: boolean;
}

export const ROWS_MOST = 1000;
/** A longer value is cut. */
const VALUE_MOST = 2000;
const TABLES_MOST = 2000;
const PAGES_MOST = 20_000;
const BLOCK = 256 * 1024;
const BLOCKS_MOST = 64;
/** So many columns are shown, and values of one row read. */
const COLUMNS_MOST = 500;
/** A walk ends after so many rows and milliseconds, since many rows can stand in one place of a small file. */
const WALK = { rows: 100_000, time: 3000 };
/** Lets the page draw and hear. */
const breathes = () => new Promise<void>((done) => setTimeout(done));

type Value = null | number | bigint | string | Uint8Array;
const wrong = () => new Error("The database is damaged, or it is being written");

export class Database {
  private blocks = new Map<number, Promise<Uint8Array>>();
  private constructor(private readonly file: Bytes, private readonly size: number, private readonly usable: number, private readonly words: TextDecoder) {}

  static async open(file: Bytes): Promise<Database> {
    const head = await file.read(0, 100);
    if (head.length < 100) throw wrong();
    const view = new DataView(head.buffer, head.byteOffset, 100);
    const said = view.getUint16(16);
    const size = said === 1 ? 65_536 : said;
    const usable = size - head[20]!;
    if (size < 512 || size & (size - 1) || usable < 480) throw wrong();
    return new Database(file, size, usable, new TextDecoder(({ 2: "utf-16le", 3: "utf-16be" } as Record<number, string>)[view.getUint32(56)] ?? "utf-8"));
  }

  private async page(n: number): Promise<Uint8Array> {
    if (!Number.isInteger(n) || n < 1 || n * this.size > this.file.size) throw wrong();
    const at = (n - 1) * this.size;
    const block = Math.floor(at / BLOCK);
    let held = this.blocks.get(block);
    if (!held) {
      held = this.file.read(block * BLOCK, (block + 1) * BLOCK);
      this.blocks.set(block, held);
      if (this.blocks.size > BLOCKS_MOST) this.blocks.delete(this.blocks.keys().next().value!);
    }
    const from = at - block * BLOCK;
    return (await held).subarray(from, from + this.size);
  }

  /** The cells of the tree at `root`, in their order, until `heard` says that it is enough. False when a limit ended it before. */
  private async cells(root: number, isOver: () => boolean, heard: (row: number | bigint, values: Value[]) => boolean): Promise<boolean> {
    const ends = performance.now() + WALK.time;
    let [rows, breath] = [0, performance.now()];
    /** Whether one more row may be read. */
    const goes = async () => {
      rows += 1;
      if (performance.now() - breath > 12) {
        await breathes();
        breath = performance.now();
      }
      return !isOver() && rows <= WALK.rows && performance.now() < ends;
    };
    let isCut = false;
    const seen = new Set<number>();
    /** The pages to go to, the next one last. A cell of an index stands between two of them. */
    const todo: (number | (() => Promise<boolean>))[] = [root];
    while (todo.length) {
      const next = todo.pop()!;
      if (typeof next === "function") {
        if (!(await next())) return !isCut;
        continue;
      }
      if (seen.has(next) || seen.size >= PAGES_MOST) throw wrong();
      seen.add(next);
      const page = await this.page(next);
      const view = new DataView(page.buffer, page.byteOffset, page.length);
      const head = next === 1 ? 100 : 0;
      const kind = page[head]!;
      const count = view.getUint16(head + 3);
      const isInner = kind === 2 || kind === 5;
      if (![2, 5, 10, 13].includes(kind) || head + 12 + count * 2 > page.length) throw wrong();
      const cells = Array.from({ length: count }, (_, n) => view.getUint16(head + (isInner ? 12 : 8) + n * 2));
      if (cells.some((at) => at + 4 > page.length)) throw wrong();
      if (isInner) {
        const inside: typeof todo = cells.flatMap((at) => [view.getUint32(at), ...(kind === 2 ? [async () => ((await goes()) ? heard(0, (await this.record(page, at + 4, true)).values) : ((isCut = true), false))] : [])]);
        todo.push(...[...inside, view.getUint32(head + 8)].reverse());
        continue;
      }
      for (const at of cells) {
        if (!(await goes())) return false;
        const { row, values } = await this.record(page, at, kind === 10);
        if (!heard(row, values)) return true;
      }
    }
    return true;
  }

  private async record(page: Uint8Array, from: number, isIndex: boolean): Promise<{ row: number | bigint; values: Value[] }> {
    let at = from;
    const [length, one] = varint(page, at);
    at += one;
    let row: number | bigint = 0;
    if (!isIndex) {
      const [it, more] = varint(page, at);
      row = it;
      at += more;
    }
    const size = Number(length);
    if (size > this.file.size) throw wrong();
    const most = isIndex ? Math.floor(((this.usable - 12) * 64) / 255) - 23 : this.usable - 35;
    let bytes = page.subarray(at, at + size);
    if (size > most) {
      const least = Math.floor(((this.usable - 12) * 32) / 255) - 23;
      const some = least + ((size - least) % (this.usable - 4));
      const here = some <= most ? some : least;
      if (at + here + 4 > page.length) throw wrong();
      // The rest is in pages of its own. Long values are cut, so what is far behind is never read.
      const wants = Math.min(size, 64 * 1024);
      const all = new Uint8Array(wants);
      all.set(page.subarray(at, at + Math.min(here, wants)));
      let filled = Math.min(here, wants);
      let next = new DataView(page.buffer, page.byteOffset + at + here, 4).getUint32(0);
      while (filled < wants) {
        const more = await this.page(next);
        const part = more.subarray(4, Math.min(this.usable, 4 + wants - filled));
        all.set(part, filled);
        filled += part.length;
        next = new DataView(more.buffer, more.byteOffset, 4).getUint32(0);
      }
      bytes = all;
    } else if (bytes.length < size) throw wrong();
    return { row, values: this.values(bytes) };
  }

  private values(bytes: Uint8Array): Value[] {
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
    const [end, one] = varint(bytes, 0);
    const kinds: number[] = [];
    for (let at = one; at < Number(end) && at < bytes.length && kinds.length < COLUMNS_MOST;) {
      const [kind, more] = varint(bytes, at);
      kinds.push(Number(kind));
      at += more;
    }
    let at = Number(end);
    return kinds.map((kind): Value => {
      const from = at;
      const size = kind >= 12 ? (kind - (kind % 2 ? 13 : 12)) / 2 : [0, 1, 2, 3, 4, 6, 8, 8, 0, 0][kind] ?? 0;
      at += size;
      if (kind === 0) return null;
      if (kind === 8 || kind === 9) return kind - 8;
      if (kind >= 12) {
        const own = bytes.subarray(from, Math.min(from + size, from + VALUE_MOST * 4));
        return kind % 2 ? this.words.decode(own) : bytes.slice(from, Math.min(from + size, from + 16));
      }
      if (from + size > bytes.length) return null;
      switch (kind) {
        case 1: return view.getInt8(from);
        case 2: return view.getInt16(from);
        case 3: return view.getInt8(from) * 65_536 + view.getUint16(from + 1);
        case 4: return view.getInt32(from);
        case 5: return view.getInt16(from) * 2 ** 32 + view.getUint32(from + 2);
        case 6: return view.getBigInt64(from);
        case 7: return view.getFloat64(from);
        default: return null;
      }
    });
  }

  /** The tables that somebody made, without those that SQLite keeps for itself. */
  async tables(isOver: () => boolean = () => false): Promise<Table[]> {
    const all: Table[] = [];
    await this.cells(1, isOver, (_, [kind, name, , root, sql]) => {
      if (kind === "table" && typeof name === "string" && typeof root === "number" && root > 0 && typeof sql === "string" && !name.startsWith("sqlite_")) {
        const { columns, isIndexed } = columnsIn(sql);
        all.push({ name, root, columns: columns.slice(0, COLUMNS_MOST), isIndexed });
      }
      return all.length < TABLES_MOST;
    });
    return all;
  }

  /** The first rows of `table`. */
  async rows(table: Table, most = ROWS_MOST, isOver: () => boolean = () => false): Promise<Rows> {
    const rows: (string | null)[][] = [];
    let hasMore = false;
    const isWhole = await this.cells(table.root, isOver, (row, values) => {
      if (rows.length >= most) {
        hasMore = true;
        return false;
      }
      rows.push(table.columns.map((it, n) => (it.isRow && (values[n] ?? null) === null ? String(row) : n >= values.length ? it.other : shown(values[n]!))));
      return true;
    });
    return { rows, hasMore: hasMore || !isWhole };
  }
}

function varint(bytes: Uint8Array, at: number): [number | bigint, number] {
  let all = 0;
  for (let n = 0; n < 8; n += 1) {
    const it = bytes[at + n];
    if (it === undefined) throw wrong();
    // Up to here it is no longer than what a number holds.
    if (n === 7) break;
    all = all * 128 + (it & 127);
    if (it < 128) return [all, n + 1];
  }
  let long = BigInt(all);
  for (let n = 7; n < 9; n += 1) {
    const it = bytes[at + n];
    if (it === undefined) throw wrong();
    long = n === 8 ? (long << 8n) | BigInt(it) : (long << 7n) | BigInt(it & 127);
    if (n === 8 || it < 128) {
      const own = BigInt.asIntN(64, long);
      return [own >= -9007199254740991n && own <= 9007199254740991n ? Number(own) : own, n + 1];
    }
  }
  throw wrong();
}

function shown(it: Value): string | null {
  if (it === null) return null;
  if (it instanceof Uint8Array) return `x'${[...it].map((one) => one.toString(16).padStart(2, "0")).join("")}${it.length === 16 ? "…" : ""}'`;
  const text = String(it);
  return text.length > VALUE_MOST ? `${text.slice(0, VALUE_MOST)}…` : text;
}

/** The columns in the order that the rows have them, from the words that made the table. */
export function columnsIn(sql: string): Pick<Table, "columns" | "isIndexed"> {
  const words = [...sql.matchAll(/--[^\n]*|\/\*[^]*?\*\/|'(?:[^']|'')*'|"(?:[^"]|"")*"|`(?:[^`]|``)*`|\[[^\]]*\]|[A-Za-z_\u0080-\uffff][\w$\u0080-\uffff]*|[\d.]+|\S/g)].map((it) => it[0]).filter((it) => !/^(?:--|\/\*)/.test(it));
  const from = words.indexOf("(");
  const parts: string[][] = [[]];
  let depth = 0;
  let to = from + 1;
  for (; to < words.length; to += 1) {
    const it = words[to]!;
    if (it === ")" && depth === 0) break;
    depth += it === "(" ? 1 : it === ")" ? -1 : 0;
    if (it === "," && depth === 0) parts.push([]);
    else parts.at(-1)!.push(it);
  }
  const plain = (it: string) => (/^["`[]/.test(it) || /^'/.test(it) ? it.slice(1, -1).replace(/""/g, '"').replace(/``/g, "`") : it);
  const isIndexed = /\bwithout\s+rowid\b/i.test(words.slice(to + 1).join(" "));
  const keys: string[] = [];
  const columns: (Column & { isVirtual: boolean })[] = [];
  for (const part of parts) {
    const line = part.join(" ");
    if (/^(?:constraint|primary|unique|check|foreign)\b/i.test(line)) {
      const inside = /\bprimary\s+key\s*\(([^)]*)\)/i.exec(line)?.[1];
      if (inside) keys.push(...inside.split(",").map((it) => plain(it.trim().replace(/\s+(?:asc|desc|collate\b.*)$/i, "")).toLowerCase()));
      if (inside && keys.length === 1) for (const it of columns) if (it.name.toLowerCase() === keys[0] && it.isRow === null) it.isRow = true;
      continue;
    }
    if (!part.length) continue;
    const name = plain(part[0]!);
    const isKey = /\bprimary\s+key\b/i.test(line);
    if (isKey) keys.push(name.toLowerCase());
    const isInteger = /^integer$/i.test(part[1] ?? "") && (part.length === 2 || !/^\($/.test(part[2]!));
    const other = /\bdefault\s+(-?\s*[\d.]+|'(?:[^']|'')*')/i.exec(line)?.[1] ?? null;
    columns.push({
      name, other: other && (other.startsWith("'") ? other.slice(1, -1).replace(/''/g, "'") : other.replace(/\s/g, "")),
      // `null` while a key that is named later can still make it one.
      isRow: (isInteger ? (isKey && !/\bprimary\s+key\s+desc\b/i.test(line) ? true : null) : false) as boolean,
      isVirtual: /\bas\s*\(/i.test(line) && !/\bstored\b/i.test(line),
    });
  }
  const own = columns.filter((it) => !it.isVirtual).map(({ name, isRow, other }) => ({ name, isRow: isRow === true && !isIndexed, other }));
  if (!isIndexed) return { columns: own, isIndexed };
  const at = (it: Column) => (keys.indexOf(it.name.toLowerCase()) + keys.length + 1) % (keys.length + 1);
  // First what the rows are found by, and then the rest.
  const first = own.filter((it) => keys.includes(it.name.toLowerCase())).sort((a, b) => at(a) - at(b));
  return { columns: [...first, ...own.filter((it) => !first.includes(it))], isIndexed };
}
