import type * as Servo from "servo-protocol";
import { needsYear } from "./words";

/** What one model used, or all of them. */
export interface Used {
  name: string;
  requests: number;
  input: number;
  output: number;
  cached: number;
  /** In trillionths of a dollar. Null when a price is not known. */
  cost: number | null;
}

export interface Usage {
  models: Used[];
  all: Used;
  /** The newest day first. */
  days: { day: string; cost: number | null }[];
}

export const RANGES = [["Last 7 days", 7], ["Last 30 days", 30], ["Last 90 days", 90], ["All time", null]] as const;

const nothing = (name: string): Used => ({ name, requests: 0, input: 0, output: 0, cached: 0, cost: 0 });
const add = (a: number | null, b: number | null | undefined) => (a === null || b == null ? null : a + b);

type Entry = { model: string; requests: number; usage: Servo.Usage; cost?: number | null; day?: string };

/** The day in UTC, as Servo counts them. */
export const dayOf = (at: number) => new Date(at).toISOString().slice(0, 10);

export function usageOf(entries: Entry[], since: string | null = null): Usage {
  const models = new Map<string, Used>();
  const days = new Map<string, number | null>();
  const all = nothing("All");
  for (const it of entries) {
    if (since && it.day && it.day < since) continue;
    const model = models.get(it.model) ?? nothing(it.model);
    models.set(it.model, model);
    for (const one of [model, all]) {
      one.requests += it.requests;
      one.input += it.usage.input_tokens;
      one.output += it.usage.output_tokens;
      one.cached += it.usage.cached_tokens ?? 0;
      one.cost = add(one.cost, it.cost);
    }
    if (it.day) days.set(it.day, add(days.get(it.day) ?? (days.has(it.day) ? null : 0), it.cost));
  }
  return {
    models: [...models.values()].sort((a, b) => (b.cost ?? -1) - (a.cost ?? -1) || b.input - a.input), all,
    days: [...days].map(([day, cost]) => ({ day, cost })).sort((a, b) => b.day.localeCompare(a.day)),
  };
}

/** `28.9M`, `421k`, or `90`. */
export function tokens(count: number): string {
  if (count < 1000) return String(count);
  const [part, unit] = count < 999_500 ? [count / 1000, "k"] : count < 999_500_000 ? [count / 1e6, "M"] : [count / 1e9, "B"];
  return `${unit !== "k" && part < 100 ? part.toFixed(1).replace(/\.0$/, "") : Math.round(part)}${unit}`;
}

/** The same with a tenth, where sizes stand under each other. */
export function tokensFine(count: number): string {
  if (count < 1000 || count >= 999_950) return tokens(count);
  return `${(count / 1000).toFixed(1).replace(/\.0$/, "")}k`;
}

/** A part of a whole in percent, with a tenth. Something is never `0%`. */
export const shareOf = (part: number, whole: number) => (part > 0 && part / whole < 0.0005 ? "<0.1%" : `${((part / whole) * 100).toFixed(1)}%`);

export const share = (it: Used) => (it.input ? `${Math.round((it.cached / it.input) * 100)}%` : "0%");

/** `Today`, `Yesterday`, or `Dec 24`. */
export function dayName(day: string, now = Date.now()): string {
  if (day === dayOf(now)) return "Today";
  if (day === dayOf(now - 86_400_000)) return "Yesterday";
  return new Date(`${day}T12:00:00Z`).toLocaleDateString("en-US", {
    month: "short", day: "numeric", timeZone: "UTC", ...(needsYear((now - Date.parse(day)) / 86_400_000) ? { year: "numeric" } : {}),
  });
}
