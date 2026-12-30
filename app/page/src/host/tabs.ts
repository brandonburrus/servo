type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

const isObject = (it: Json | undefined): it is { [key: string]: Json } => typeof it === "object" && it !== null && !Array.isArray(it);
const isSame = (one: Json | undefined, other: Json | undefined) => JSON.stringify(one) === JSON.stringify(other);

/**
 * What this tab and another one made of `base` since both read it. Lists are of names, so each keeps
 * what the other added and removed. Where both changed the same thing, `mine` counts.
 */
export function merged(base: Json | undefined, mine: Json | undefined, theirs: Json | undefined): Json | undefined {
  if (isSame(theirs, base) || isSame(theirs, mine)) return mine;
  if (isSame(mine, base)) return theirs;
  if (Array.isArray(mine) && Array.isArray(theirs)) {
    const was = Array.isArray(base) ? base : [];
    return [...theirs.filter((it) => mine.includes(it) || !was.includes(it)), ...mine.filter((it) => !was.includes(it) && !theirs.includes(it))];
  }
  if (!isObject(mine) || !isObject(theirs)) return mine;
  const was = isObject(base) ? base : {};
  const all: { [key: string]: Json } = {};
  for (const key of new Set([...Object.keys(theirs), ...Object.keys(mine)])) {
    const it = merged(was[key], mine[key], theirs[key]);
    if (it !== undefined) all[key] = it;
  }
  return all;
}

/** What the tabs of one address keep together, each of which holds what it read. */
export class Shared {
  /** What this tab knows of each, as the text that stood there. */
  private readonly known = new Map<string, string | null>();

  constructor(private readonly storage: Pick<Storage, "getItem" | "setItem">) {}

  read(name: string): string | null {
    const text = this.storage.getItem(name);
    this.known.set(name, text);
    return text;
  }

  /** Keep `text`, with what another tab changed since this one looked. */
  write(name: string, text: string) {
    const now = this.storage.getItem(name);
    const next = now === null || now === this.known.get(name) ? text : JSON.stringify(this.joined(name, text, now));
    // What another tab changed is not in what this one holds, so `text` is what it knows.
    this.known.set(name, text);
    this.storage.setItem(name, next);
  }

  /** What this tab has to hold after another one wrote, when it holds `text`. */
  heard(name: string, text: string): string {
    const now = this.storage.getItem(name) ?? text;
    const next = JSON.stringify(this.joined(name, text, now));
    this.known.set(name, now);
    return next;
  }

  private joined(name: string, mine: string, theirs: string) {
    const parsed = (it: string | null | undefined): Json | undefined => {
      try {
        return it == null ? undefined : (JSON.parse(it) as Json);
      } catch {
        return undefined;
      }
    };
    return merged(parsed(this.known.get(name)), parsed(mine), parsed(theirs));
  }
}
