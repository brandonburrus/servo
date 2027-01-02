import type { PhrasingContent } from "mdast";
import type * as Servo from "servo-protocol";
import { type Tone, countOf, isPending, nameIn, peopleOf } from "./pulls";
import { plain } from "./rich";

/** Links to pull requests in what was said, which show as more than their address. */

export interface PullLink {
  /** `owner/name`. */
  repository: string;
  number: number;
  url: string;
}

export const ADDRESS = String.raw`https://github\.com/([\w-]+/[\w.-]+)/pull/(\d+)/?`;
const WHOLE = new RegExp(`^${ADDRESS}$`);
/** One with more after the number leads to a part of the pull request, so it stays as it is. */
const WITHIN = new RegExp(`${ADDRESS}(?![\\w/]|[?#&=-]\\w)`, "g");

/** The pull request that `it` leads to, when it says nothing but its address or its number. */
export function pullOf(it: PhrasingContent): PullLink | null {
  if (it.type !== "link") return null;
  const [, repository, digits] = WHOLE.exec(it.url) ?? [];
  const number = Number(digits);
  if (!repository || !Number.isSafeInteger(number)) return null;
  const said = plain(it);
  return said === it.url || said === `#${number}` || said === `${repository}#${number}` ? { repository, number, url: it.url } : null;
}

/** What the owner wrote, which is no Markdown, with its links to pull requests. */
export function spansOf(text: string): PhrasingContent[] {
  const all: PhrasingContent[] = [];
  let at = 0;
  const words = (to: number) => to > at && all.push({ type: "text", value: text.slice(at, to) });
  for (const it of text.matchAll(WITHIN)) {
    words(it.index);
    all.push({ type: "link", url: it[0], children: [{ type: "text", value: it[0] }] });
    at = it.index + it[0].length;
  }
  words(text.length);
  return joined(all);
}

/** `#12: https://…/pull/12` names one pull request twice. The link says its number, so the words before it need not. */
export function joined(all: PhrasingContent[]): PhrasingContent[] {
  if (!all.some(pullOf)) return all;
  const next = [...all];
  next.forEach((it, n) => {
    const link = pullOf(it);
    const before = next[n - 1];
    if (!link || before?.type !== "text") return;
    const found = new RegExp(String.raw`(^|[^\w/])#${link.number}(?:[ \t]*[:–—-][ \t]*|[ \t]*(\()|[ \t]+)$`).exec(before.value);
    if (!found) return;
    const after = next[n + 1];
    if (found[2]) {
      if (after?.type !== "text" || !after.value.startsWith(")")) return;
      next[n + 1] = { ...after, value: after.value.slice(1) };
    }
    next[n - 1] = { ...before, value: before.value.slice(0, found.index) + found[1]! };
  });
  return next.filter((it) => it.type !== "text" || it.value !== "");
}

/** Lines of a text: words, or links that each have a line for themselves. */
export type Lines = { links: PullLink[]; words: PhrasingContent[] };

/** The lines of a paragraph, or nothing when no link has one for itself. */
export function apart(all: PhrasingContent[]): Lines[] | null {
  if (!all.some(pullOf)) return null;
  const lines: PhrasingContent[][] = [[]];
  for (const it of joined(all)) {
    if (it.type === "break") lines.push([]);
    else if (it.type !== "text") lines.at(-1)!.push(it);
    else it.value.split("\n").forEach((value, n) => {
      if (n) lines.push([]);
      if (value) lines.at(-1)!.push({ ...it, value });
    });
  }
  const parts: Lines[] = [];
  for (const line of lines) {
    const said = line.filter((it) => it.type !== "text" || it.value.trim());
    if (!said.length) continue;
    const link = said.length === 1 ? pullOf(said[0]!) : null;
    const last = parts.at(-1);
    if (link) {
      if (last?.links.length) last.links.push(link);
      else parts.push({ links: [link], words: [] });
    } else if (last && !last.links.length) last.words.push({ type: "text", value: "\n" }, ...line);
    else parts.push({ links: [], words: line });
  }
  return parts.some((it) => it.links.length) ? parts : null;
}

/** How one stands, in the few words that a row has room for. */
export function standingOf({ state, checks }: Pick<Servo.OpenPull, "state" | "checks">): { text: string; isBad: boolean } {
  const { all, done } = countOf(checks);
  if (state === "merged" || state === "closed") return { text: state === "merged" ? "Merged" : "Closed", isBad: false };
  if (checks.failed) return { text: `${checks.failed} failed`, isBad: true };
  return { text: checks.running ? `${done} of ${all} checks` : all ? "Passed" : "", isBad: false };
}

/** What its reviewers said, in one line. What stands in the way is first. */
export function reviewOf(pull: Servo.Pull, me: string | null): string | null {
  const people = peopleOf(pull);
  const of = (tone: Tone) => people.find((it) => it.tone === tone);
  const [no, yes, waits] = [of("bad"), of("ok"), of("wait")];
  if (no) return `${nameIn(no.who, me)} asked for changes`;
  if (!isPending(pull.summary.state)) return yes ? `${nameIn(yes.who, me)} approved` : null;
  if (pull.summary.asks_me) return "Waits for your review";
  if (waits) return `Waits for ${nameIn(waits.who, me)}`;
  return yes ? `${nameIn(yes.who, me)} approved` : null;
}
