import { Attachments, type Remark } from "./attach";
import { spelled } from "./seen";

/** One thing of a pull request that Servo is asked to fix with a button. */
export type ToFix = { is: "comment"; remark: Remark } | { is: "check"; name: string; took?: string } | { is: "conflicts"; base: string };

/** What such a button asks for, or several of them that wait together. */
export interface Request {
  pull: number;
  all: ToFix[];
}

/** How the ID of a message starts that such a button sent. It stays with the message, so the app knows it again. */
export const ASKED = "tauri-fix-";

export const keyOf = (pull: number, it: ToFix) => JSON.stringify([pull, it.is, it.is === "comment" ? { ...it.remark } : it.is === "check" ? it.name : ""]);

/** `Fix 2 review comments and a failed check`. */
export function titleOf({ all }: Request): string {
  const count = (is: ToFix["is"]) => all.filter((it) => it.is === is).length;
  const some = (n: number, one: string, more: string) => (n > 1 ? [`${n} ${more}`] : n ? [one] : []);
  const fixes = [...some(count("comment"), "a review comment", "review comments"), ...some(count("check"), "a failed check", "failed checks")].join(" and ");
  if (!count("conflicts")) return `Fix ${fixes}`;
  return fixes ? `Fix ${fixes}, and settle the conflicts` : "Settle the conflicts";
}

const NAMED = 5;
/** A name that somebody on GitHub chose, as part of the owner's sentence. */
const quoted = (name: string) => `“${spelled(name).replace(/[“”]/g, "").replace(/\s+/g, " ").slice(0, 80)}”`;

/** The message of a request. What others wrote goes beside it, one line of JSON for each, and is never the owner's words. */
export function written({ pull, all }: Request): { text: string; beside: string } {
  // They give each comment a name that no other one has.
  const names = new Attachments(() => null as never, () => "", () => {});
  const tags: string[] = [];
  const beside = all.map((it) => {
    if (it.is === "check") return JSON.stringify({ pull, check: it.name, ...(it.took ? { took: it.took } : {}) });
    if (it.is === "conflicts") return JSON.stringify({ pull, conflicts: it.base });
    const tag = names.addRemark(it.remark);
    tags.push(tag);
    return JSON.stringify({ tag, ...it.remark });
  });
  const checks = all.flatMap((it) => (it.is === "check" ? [quoted(it.name)] : []));
  const more = checks.length > NAMED ? ` and ${checks.length - NAMED} more` : "";
  const text = [
    ...(tags.length === 1 ? [`Fix what was said in the review of #${pull}: ${tags[0]}`] : []),
    ...(tags.length > 1 ? [`Fix what was said in the review of #${pull}, each of these:`, ...tags.map((it) => `- ${it}`)] : []),
    ...(checks.length ? [`Fix the failing check${checks.length > 1 ? "s" : ""} ${checks.slice(0, NAMED).join(", ")}${more} of #${pull}.`] : []),
    ...(all.some((it) => it.is === "conflicts") ? [`Settle the conflicts of #${pull} with its base branch.`] : []),
  ].join("\n");
  return { text, beside: beside.join("\n") };
}

/** The request again from what went beside its message, or `null` when it is something else. */
export function readBack(beside: string | undefined): Request | null {
  if (!beside) return null;
  try {
    let pull: number | null = null;
    const all = beside.split("\n").map((line): ToFix => {
      const it = JSON.parse(line) as Record<string, unknown>;
      if (typeof it.pull !== "number" || (pull ??= it.pull) !== it.pull) throw new Error("not of one pull request");
      if (typeof it.check === "string") return { is: "check", name: it.check, ...(typeof it.took === "string" ? { took: it.took } : {}) };
      if (typeof it.conflicts === "string") return { is: "conflicts", base: it.conflicts };
      const { path, first, last, code, author, text } = it;
      if (typeof path !== "string" || typeof first !== "number" || typeof last !== "number" || typeof code !== "string") throw new Error("not a comment");
      return { is: "comment", remark: { pull, path, first, last, code, ...(typeof author === "string" ? { author } : {}), ...(typeof text === "string" ? { text } : {}) } };
    });
    return pull === null ? null : { pull, all };
  } catch {
    return null;
  }
}

/** Its name and lines, as a message names them. */
export const placeOf = ({ path, first, last }: Remark) => `${path.slice(path.lastIndexOf("/") + 1)}:${first === last ? last : `${first}-${last}`}`;
/** What a request says, to copy it. */
export const plainOf = (it: Request) =>
  [`${titleOf(it)} (#${it.pull})`, ...it.all.map((one) =>
    one.is === "comment" ? `- ${placeOf(one.remark)}${one.remark.author ? `, ${one.remark.author}` : ""}: ${one.remark.text ?? ""}`
    : one.is === "check" ? `- ${one.name}` : `- Conflicts with ${one.base}`)].join("\n");
