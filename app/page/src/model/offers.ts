import type * as Servo from "servo-protocol";

/** What a menu lists. A long one shows only what most look for, and the rest once it is asked for. */
export interface Listing {
  id: string;
  name: string;
  /** What it stands under, with the others that have the same. */
  group?: string | undefined;
  /** It is shown only by a search, or once its group is opened. */
  isRare?: boolean;
}
export interface OfferedChoice extends Listing {
  /** The provider's name in the config. */
  provider: string;
  model: Servo.OfferedModel;
}
/** Hiding fewer than these isn't worth a line that says so, as in the terminal's list. */
const WORTH_HIDING = 3;

/** The models that sessions can use. Without tools, or with a small window, none can. */
export const usable = (it: Servo.ProviderOffers) => it.models.filter((model) => !model.unusable);

/** Every model there is to choose, with `current` even when nothing can use it. */
export function choicesOf(providers: Servo.ProviderOffers[], current: string | null, called: (it: Servo.ProviderOffers) => string): OfferedChoice[] {
  return providers.flatMap((it) => {
    const all = it.models.map((model) => ({ model, id: `${it.name}/${model.id}` }))
      .filter((one) => !one.model.unusable || one.id === current);
    const isRare = (one: (typeof all)[number]) => !one.model.featured && one.id !== current;
    const hides = all.filter(isRare).length >= WORTH_HIDING;
    return all.map((one) => ({
      ...one, name: one.model.display_name ?? one.model.id, provider: it.name, group: called(it), isRare: hides && isRare(one),
    }));
  });
}

export type Line<T> = { it: T; group: string | undefined } | { more: number; of: string };

/** The lines of a menu: what `words` finds, or what is shown before a search, with a line for the rest of each group. */
export function linesOf<T extends Listing>(all: T[], words: string, open: ReadonlySet<string>): Line<T>[] {
  const wanted = words.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const isFound = (it: T) => {
    const text = `${it.group ?? ""} ${it.name} ${it.id}`.toLowerCase();
    return wanted.every((word) => text.includes(word));
  };
  const lines: Line<T>[] = [];
  const groups = new Map<string, T[]>();
  for (const it of all) {
    const at = it.group ?? "";
    if (!groups.has(at)) groups.set(at, []);
    groups.get(at)!.push(it);
  }
  for (const [group, items] of groups) {
    const shown = wanted.length ? items.filter(isFound) : open.has(group) ? items : items.filter((it) => !it.isRare);
    lines.push(...shown.map((it, n) => ({ it, group: n ? undefined : group || undefined })));
    const more = wanted.length ? 0 : items.length - shown.length;
    if (more) lines.push({ more, of: group });
  }
  return lines;
}

/** So many choices are easier to search than to scroll through. */
export const wantsSearch = (all: Listing[]) => all.length > 12;
