import { capital } from "./words";

/** What a step of a workflow gave its agent beside its task. */
export interface Given {
  name: string;
  text: string;
  /** The same by its fields, when it is made of such. */
  fields: [name: string, value: string][] | null;
}

/** The task of an agent of a workflow, as `task::write` in the workflows plugin writes it, in its parts. */
export interface Told { words: string; given: Given[]; /** What stands below all that was given. */ after: string }

const INTRODUCTION = "What is between the lines below came from earlier steps";
const nameOf = (name: string) => capital(name.replaceAll(".", ": ").replaceAll(/[-_]/gu, " "));

function fieldsOf(text: string): Given["fields"] {
  if (!/^\{[\s\S]*\}$/u.test(text)) return null;
  try {
    return Object.entries(JSON.parse(text) as Record<string, unknown>).map(([name, value]) => [nameOf(name), typeof value === "string" ? value : JSON.stringify(value)]);
  } catch {
    return null;
  }
}

/** Every value stands between two lines with a token that none of them can know, so nothing in a value ends it early. */
export function toldIn(text: string): Told {
  const plain: Told = { words: text.trim(), given: [], after: "" };
  const first = /\n\n--- ([0-9a-f]{16}) \S[^\n]* ---\n/u.exec(text);
  if (!first) return plain;
  const token = first[1]!;
  const given: Given[] = [];
  const one = new RegExp(`\\n\\n--- ${token} (\\S[^\\n]*) ---\\n([\\s\\S]*?)\\n--- ${token} end ---(?=\\n|$)`, "uy");
  let end = first.index;
  for (;;) {
    one.lastIndex = end;
    const it = one.exec(text);
    if (!it) break;
    given.push({ name: nameOf(it[1]!), text: it[2]!, fields: fieldsOf(it[2]!.trim()) });
    end = one.lastIndex;
  }
  // What is not as Servo writes it stays as it is.
  if (!given.length) return plain;
  const before = text.slice(0, first.index);
  const last = before.lastIndexOf(INTRODUCTION);
  const isIntroduced = last >= 0 && !before.slice(last).includes("\n");
  return { words: (isIntroduced ? before.slice(0, last) : before).trim(), given, after: text.slice(end).trim() };
}
