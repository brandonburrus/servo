import type * as Servo from "servo-protocol";

/** Some parts under a heading. */
export interface Section {
  head: Servo.PagePartHeading | null;
  parts: Servo.PagePart[];
}
export interface Details {
  /** What is at the top, before all else. */
  facts: Servo.PagePartField[];
  sections: Section[];
  /** How the step went out of what the model is sent, and the row that did it. */
  gone: { text: string; row: number } | null;
}

const heading = (text: string): Servo.PagePartHeading => ({ type: "heading", text });

export function sectionsOf(parts: Servo.PagePart[]): Section[] {
  const sections: Section[] = [{ head: null, parts: [] }];
  for (const it of parts) {
    if (it.type === "heading") sections.push({ head: it, parts: [] });
    else sections.at(-1)!.parts.push(it);
  }
  return sections.filter((it) => it.head || it.parts.length);
}

/** The details of a step in the order of the app, which has the facts first and the forms of a step in a row of their own. */
export function detailsOf(parts: Servo.PagePart[]): Details {
  let gone: Details["gone"] = null;
  const [first, second] = parts;
  if (first?.type === "note" && first.text.startsWith("No longer sent") && second?.type === "link" && second.row != null) {
    gone = { text: `${second.text.replace(/ at [\d:]+ ›$/, "").replace(/ ›$/, "")}.`, row: second.row };
    parts = parts.slice(2);
  }
  const facts: Servo.PagePartField[] = [];
  const sections: Section[] = [];
  for (const { head, parts: own } of sectionsOf(parts)) {
    // The other forms have a button each.
    let rest = own.filter((it) => !(it.type === "link" && it.sheet && it.row == null));
    let title = head;
    if (head?.text === "Cost and time" || !head) {
      facts.push(...rest.filter((it) => it.type === "field"));
      rest = rest.filter((it) => it.type !== "field");
      if (head && rest.length) {
        // Why a figure is missing is said below the figures.
        sections.unshift({ head: null, parts: rest });
        continue;
      }
    }
    if (head?.text === "Size" && rest.every((it) => it.type === "bar") && rest.some((it) => it.type === "bar" && it.name === "Before")) {
      facts.push(...rest.flatMap((it): Servo.PagePartField[] => (it.type === "bar" ? [{ type: "field", name: it.name, value: it.value, tone: "prose" }] : [])));
      continue;
    }
    const [begins] = rest;
    if (!head && begins?.type === "command") title = heading("Command");
    if (!head && begins?.type === "note" && begins.text.startsWith("The model now gets this instead")) {
      title = heading("What the model gets instead");
      rest = rest.slice(1);
    }
    if (rest.length || (title && (title.note || title.tone !== "prose"))) sections.push({ head: title, parts: rest });
  }
  return { facts, sections, gone };
}

const FIGURES = ["Took", "Cost", "Before", "After", "Context after", "Added", "Model", "Tokens in", "From cache", "Tokens out"];

/** The figures of a step in the order of the app, with one thing in each. Those of anything else are as they came. */
export function figuresOf(facts: Servo.PagePartField[], step: { took: string; cost: string; isCompaction: boolean; isTold: boolean }): Servo.PagePartField[] {
  if (!step.isCompaction && !facts.some((it) => it.name === "Started")) return facts;
  const all = new Map<string, Servo.PagePartField>();
  const put = (name: string, value: string) => value && all.set(name, { type: "field", name, value, tone: "prose" });
  put("Took", step.took || (step.isTold && !facts.some((it) => it.name === "Ran for") ? "Not run" : ""));
  put("Cost", step.cost);
  for (const it of facts) {
    const [first, rest] = it.value.split(/, (.*)/s) as [string, string?];
    if (it.name === "Started") continue; // It stands beside the title.
    if (it.name === "Model" && rest?.startsWith("answered in ")) {
      put("Model", first);
      if (rest !== `answered in ${step.took}`) put("Answered in", rest.slice(12));
    } else if (it.name === "Tokens in" && rest) {
      put("Tokens in", first);
      put("From cache", rest.replace(/ from cache$/, ""));
    } else if (it.name === "Ran for" && first === step.took) {
      const most = /^of (\S+) allowed$/.exec(rest ?? "")?.[1];
      if (most) put("Time limit", most);
    } else all.set(it.name, it);
  }
  const placeOf = (name: string) => (FIGURES.indexOf(name) + FIGURES.length + 1) % (FIGURES.length + 1);
  return [...all.values()].sort((a, b) => placeOf(a.name) - placeOf(b.name));
}

/** One thing that went to a model, on a line that opens. */
export interface Sent {
  role: string;
  tone: string;
  head: string;
  /** How it begins, when it has a name of its own. */
  about?: string;
  size: string;
  isNew: boolean;
  isOpen: boolean;
  parts: Servo.PagePart[];
}

const ROLES: [RegExp, string, string, string?][] = [
  [/^System prompt/, "System", "--blue"], [/^Tool definition: (.*)/, "Tools", "--blue"], [/^(\d+ earlier messages?)/, "Earlier", "--dim"],
  [/^You$/, "You", "--ok"], [/^The agent$/, "Model", "--accent"], [/^Result of: (.*)/, "Tool", "--accent"], [/^Result/, "Tool", "--accent"],
  [/^Summary (.*)/, "Summary", "--blue"], [/^Agent's answer/, "Agent", "--c3"], [/^Hook (.*)/, "Hook", "--dim"], [/^From (.*)/, "Message", "--c3"],
];

/** A message of a request, with who it is from in one word. */
export function sentOf(it: Servo.PagePartFold): Sent {
  const name = /earlier message/.test(it.name) ? it.name : it.name.replace(/^\d+ /, "");
  const line = it.preview ?? "";
  const rest = { size: (it.size ?? "").replace(/ tokens$/, ""), isNew: !!it.new, isOpen: !!it.open, parts: it.parts };
  for (const [is, role, tone] of ROLES) {
    const found = is.exec(name);
    if (!found) continue;
    const named = found[1];
    return { role, tone, ...(named ? { head: named, about: line } : { head: line }), ...rest };
  }
  // A question to a reviewer is from nobody.
  return { role: "", tone: "--ink", head: name, about: line, ...rest };
}

/** What a reviewer was sent, and what it was asked, in the words of the app. */
export function reviewOf(parts: Servo.PagePart[]): { model: string; notes: string[]; sent: Sent[] } {
  const sent: Sent[] = [];
  const notes: string[] = [];
  let model = "";
  for (const { head, parts: own } of sectionsOf(parts)) {
    for (const it of own) {
      if (it.type === "field" && it.name === "Model") model = it.value;
      else if (it.type === "note") notes.push(it.text);
    }
    if (!head) continue;
    const rest = own.filter((it) => it.type !== "field" && it.type !== "note");
    const line = { size: "", isNew: false, parts: rest };
    if (head.text === "What it was shown") sent.push({ role: "Shown", tone: "--ok", head: "The command, and what it could see", isOpen: true, ...line });
    else if (head.text === "What it was asked") sent.push({ role: "Asked", tone: "--accent", head: `${rest.length} questions`, isOpen: true, ...line, parts: rest.map(unnumbered) });
    else sent.push({ role: "System", tone: "--blue", head: head.text, isOpen: false, ...line });
  }
  return { model, notes, sent };
}

/** A question without its id, which repeats its name. The raw request has it. */
function unnumbered(it: Servo.PagePart): Servo.PagePart {
  if (it.type !== "fold") return it;
  const { size: _, ...rest } = it;
  return rest;
}

/** What came of a review, from the details of its command. */
export function verdictOf(details: Servo.PagePart[]): { is: "allowed" | "held" | "other"; said: string; took: string } | null {
  for (const { head, parts } of sectionsOf(details)) {
    const how = parts.find((it) => it.type === "field" && it.name === "Reviewer") as Servo.PagePartField | undefined;
    if (!head || !/^(Reviewed|Held back|Flagged|The review failed)/.test(head.text)) continue;
    const is = head.text.startsWith("Reviewed") ? "allowed" : head.text.startsWith("Held") ? "held" : "other";
    return { is, said: head.text, took: /answered in ([^,]+)/.exec(how?.value ?? "")?.[1] ?? "" };
  }
  return null;
}
