import type { Shape } from "./drawing";

/**
 * What a text of a diagram is, as the terminal has it (`Part` in `plugins/tui/src/diagram/outline.rs`): boxes and
 * lines are quiet, and the kind of a node is in the color of its name. `reading.css` has the color of each `t-` class.
 */
export type Tone =
  | "step" | "decision" | "terminal" | "store" | "other" | "group" | "line" | "good" | "bad" | "caution" | "info"
  | "type" | "function" | "variable" | "constant" | "delimiter" | `s${number}`;
/** From where to where a text has a tone. */
export type Toned = [from: number, to: number, tone: Tone];

/** How many colors tell things apart that are of one kind. */
const SERIES = 6;
const series = (at: number): Tone => `s${at % SERIES}`;

// Words that say something by themselves

/** They count in capitals only: `delete` is a word like any other. */
const REQUESTS: Record<string, Tone> = {
  GET: "info", HEAD: "info", OPTIONS: "info", SELECT: "info", POST: "good", INSERT: "good",
  PUT: "caution", PATCH: "caution", UPDATE: "caution", DELETE: "bad", DROP: "bad",
};
const WORDS = new Map<string, Tone>(([
  ["good", "accept accepted allow allowed approve approved authenticated authorized available complete completed correct granted healthy ok pass passed passes ready resolved succeed succeeded succeeds success successful valid validated verified yes"],
  ["bad", "abort aborted blocked broken conflict crash crashed declined denied deny error errors exception expired fail failed fails failure forbidden incorrect invalid missing no refused reject rejected rejects timeout unauthenticated unauthorized unavailable unhealthy wrong"],
  ["caution", "deprecated pending retries retry retrying skip skipped slow warning warnings"],
] as const).flatMap(([tone, words]) => words.split(" ").map((it): [string, Tone] => [it, tone])));
/** The answers of HTTP that are written out in diagrams. Any other number is a number. */
const ANSWERS = new Set([
  200, 201, 202, 204, 206, 301, 302, 303, 304, 307, 308, 400, 401, 402, 403, 404, 405, 406, 408, 409, 410, 412, 413, 415, 418, 422, 423, 425, 428,
  429, 431, 451, 500, 501, 502, 503, 504, 511,
]);

/** The words of a text beside the lines that have a tone of their own, as `words.rs` of the terminal finds them. */
export function wordsOf(text: string): Toned[] {
  // `error_code`, `is-valid` and `user.valid` are names and not words.
  const words = [...text.matchAll(/[\p{L}\p{N}_\-./']+/gu)].map((it) => ({ at: it.index, text: it[0].replace(/\.+$/, "") }));
  return words.flatMap(({ at, text: word }, n): Toned[] => {
    const [before, after] = [words[n - 1]?.text.toLowerCase(), words[n + 1]?.text];
    const tone = toneOf(word, before, after, words.length);
    return tone ? [[at, at + word.length, tone]] : [];
  });
}

function toneOf(word: string, before: string | undefined, after: string | undefined, count: number): Tone | null {
  if (Object.hasOwn(REQUESTS, word)) return REQUESTS[word]!;
  if (/^\d+$/.test(word)) {
    // `200 OK` and `404 not found` are answers, and `200 users` is a count.
    const isSaid = after === undefined || after === "not" || /^(\p{Lu}|[^\p{L}\p{N}]|$)/u.test(after);
    if (!isSaid || !ANSWERS.has(Number(word))) return null;
    return word < "300" ? "good" : word < "400" ? "info" : word < "500" ? "caution" : "bad";
  }
  const tone = WORDS.get(word.toLowerCase());
  if (!tone || tone === "caution") return tone ?? null;
  // `no` is an answer by itself, and only says something about the next word otherwise.
  if (/^(yes|no)$/i.test(word) && count > 1) return null;
  const isNot = before !== undefined && (["not", "no", "never", "without"].includes(before) || before.endsWith("n't"));
  return isNot ? (tone === "good" ? "bad" : "good") : tone;
}

// Members of a class

/** Where `wanted` is between `from` and `to`, outside of any brackets. */
function outside(text: string, from: number, to: number, wanted: string): number[] {
  const found: number[] = [];
  for (let at = from, depth = 0; at < to; at += 1) {
    const it = text[at]!;
    if ("<[{(".includes(it)) depth += 1;
    else if (">]})".includes(it)) depth = Math.max(depth - 1, 0);
    if (it === wanted && !depth) found.push(at);
  }
  return found;
}

/** `name: Type`, `Type name`, or a name alone. */
function declared(text: string, from: number, to: number): Toned[] {
  // The two colons of a path are part of a type.
  const colon = outside(text, from, to, ":").find((at) => text[at + 1] !== ":" && text[at - 1] !== ":");
  if (colon !== undefined) return [[from, colon, "variable"], [colon, to, "type"]];
  const end = from + text.slice(from, to).trimEnd().length;
  const name = outside(text, from, end, " ").at(-1) ?? from;
  return [[from, name, "type"], [name, to, "variable"]];
}

/** `+name: Type`, `+Type name = value`, or `+name(Type name) : Type`, in the colors that code has. */
export function memberOf(text: string): Toned[] {
  const sign = /^\s*[+\-#~]?/.exec(text)![0].length;
  const open = text.indexOf("(");
  const parts: Toned[] = sign ? [[0, sign, "delimiter"]] : [];
  if (open < 0) {
    const value = text.includes("=") ? text.indexOf("=") : text.length;
    parts.push(...declared(text, sign, value), [value, text.length, "constant"]);
  } else {
    const name = Math.max(text.lastIndexOf(" ", open - 1) + 1, sign);
    const last = text.lastIndexOf(")");
    const close = last > open ? last : text.length;
    parts.push([sign, name, "type"], [name, open, "function"]);
    let from = open;
    for (const to of [...outside(text, open + 1, close, ","), close]) {
      parts.push([from, from + 1, "delimiter"], ...declared(text, from + 1, to));
      from = to;
    }
    parts.push([close, close + 1, "delimiter"], [close + 1, text.length, "type"]);
  }
  return parts.filter(([a, b]) => b > a && text.slice(a, b).trim());
}

// The parts of a drawing

const isShape = (it: Shape | string): it is Shape => typeof it !== "string";
export const shapes = (it: Shape) => it.inside.filter(isShape);
export const all = (it: Shape): Shape[] => [it, ...shapes(it).flatMap(all)];
export const has = (it: Shape, name: string) => ` ${it.attributes.class ?? ""} `.includes(` m-${name} `);
export const textOf = (it: Shape | string): string => (isShape(it) ? it.inside.map(textOf).join("") : it);

function give(it: Shape, tone: Tone) {
  it.attributes.class = `${it.attributes.class ?? ""} t-${tone}`.trim();
}

/** Give parts of each run of text in `it` their tones. */
function split(it: Shape, tonesOf: (text: string) => Toned[]) {
  it.inside = it.inside.flatMap((one): (Shape | string)[] => {
    if (isShape(one)) {
      split(one, tonesOf);
      return [one];
    }
    const parts: (Shape | string)[] = [];
    let at = 0;
    for (const [from, to, tone] of tonesOf(one)) {
      if (from > at) parts.push(one.slice(at, from));
      parts.push({ name: "tspan", attributes: { class: `t-${tone}` }, style: {}, inside: [one.slice(from, to)] });
      at = to;
    }
    return at < one.length || !parts.length ? [...parts, one.slice(at)] : parts;
  });
}

export const number = (it: Shape, name: string) => Number(it.attributes[name] ?? 0);

/** What a node of a flowchart is by its shape, as the terminal reads it. */
function kindOf(node: Shape): Tone {
  const [outline, ...others] = shapes(node).filter((it) => it.name !== "text");
  const isLined = others.some((it) => it.name === "path");
  switch (outline?.name) {
    case "circle": case "ellipse": return "terminal";
    case "path": return isLined ? "store" : "other";
    case "polygon": {
      const points = (outline.attributes.points ?? "").trim().split(/\s+/).map((it) => it.split(",").map(Number));
      const middle = points.filter(([x]) => Math.abs(x!) < 0.5).length;
      return points.length === 4 && middle === 2 ? "decision" : "other";
    }
    case "rect":
      if (isLined) return "other";
      return number(outline, "height") > 0 && number(outline, "rx") >= number(outline, "height") / 2 - 0.5 ? "terminal" : "step";
    default: return "step";
  }
}

function toneNode(node: Shape, kind: string) {
  const texts = all(node).filter((it) => it.name === "text");
  if (has(node, "note")) return texts.forEach((it) => split(it, wordsOf));
  for (const it of texts) {
    if (["annotation", "kind"].some((one) => has(it, one))) give(it, "line");
    else if (has(it, "member")) split(it, memberOf);
    else if (has(it, "attribute-type")) give(it, "type");
    else if (has(it, "attribute-name")) give(it, "variable");
    else if (kind === "requirement" && !has(it, "name")) split(it, fieldOf);
    else if (kind === "requirement") give(it, texts.some((one) => has(one, "kind") && /element/i.test(textOf(one))) ? "store" : "step");
    else give(it, kind === "flowchart" ? kindOf(node) : "step");
  }
}

/** `Risk: High` of a requirement. */
function fieldOf(text: string): Toned[] {
  const at = text.indexOf(":");
  if (at < 0) return [];
  const risk = /^risk:\s*(\w+)/i.exec(text)?.[1]?.toLowerCase();
  const tone = risk && ({ high: "bad", medium: "caution", low: "good" } as const)[risk];
  // WebKit leaves an uneven gap before a colon that is a part of its own.
  return [[0, at + 1, "variable"], ...(tone ? [[at + 1, text.length, tone] as Toned] : [])];
}

/** The colors that mermaid gives the nodes of a sankey diagram, which no setting changes. */
const FLOWS = ["#4e79a7", "#f28e2c", "#e15759", "#76b7b2", "#59a14f", "#edc949", "#af7aa1", "#ff9da7", "#9c755f", "#bab0ab"];

/** Gives the parts of a drawing the classes that color them. */
export function toned(root: Shape): Shape {
  const kind = /(?:^|\s)m-mermaid-([\w-]+)/.exec(root.attributes.class ?? "")?.[1] ?? "";
  const parts = all(root);
  const those = (name: string) => parts.filter((it) => has(it, name));
  const count = (them: Shape[]) => them.forEach((it, at) => give(it, series(at)));

  if (["flowchart", "class", "state", "er", "requirement"].includes(kind)) those("node").forEach((it) => toneNode(it, kind));
  for (const it of [...those("edgeLabel"), ...those("messageText"), ...those("noteText"), ...those("loopText"), ...those("sectionTitle")]) split(it, wordsOf);
  switch (kind) {
    case "sequence":
      for (const it of those("actor-box")) give(it, "step");
      break;
    case "c4":
      for (const it of those("c4-shape")) {
        const about = textOf(all(it).find((one) => has(one, "c4-type")) ?? it).toLowerCase();
        const tone = has(it, "c4-person") ? "terminal" : /database|db/.test(about) ? "store" : /queue/.test(about) ? "other" : "step";
        for (const one of all(it)) if (has(one, "c4-name")) give(one, tone);
      }
      for (const it of those("edgeLabel").flatMap(all)) if (it.name === "tspan" && /^\[.*\]$/.test(textOf(it))) give(it, "line");
      break;
    case "journey":
      for (const it of those("task")) {
        const face = shapes(it).find((one) => has(one, "face"));
        // The height of a face is its score, from 0 to 5.
        const score = 5 - (number(face ?? it, "cy") - 300) / 30;
        give(it, score > 3.5 ? "good" : score > 1.5 ? "caution" : "bad");
      }
      break;
    case "treemap": {
      const colors: string[] = [];
      for (const it of [...those("treemapSection"), ...those("treemapNode")].filter((one) => one.name === "g")) {
        const { fill } = (all(it).find((one) => one.name === "rect" && one.attributes.fill?.startsWith("#")) ?? it).attributes;
        if (fill && !colors.includes(fill)) colors.push(fill);
        for (const one of shapes(it)) if (has(one, "treemapSectionLabel") || has(one, "treemapLabel")) give(one, series(colors.includes(fill ?? "") ? colors.indexOf(fill!) : colors.length));
      }
      break;
    }
    case "sankey":
      for (const { attributes } of parts)
        for (const name of ["fill", "stop-color", "stroke"]) {
          const at = FLOWS.indexOf(attributes[name]?.toLowerCase() ?? "");
          if (at >= 0) attributes[name] = `var(--s${at % SERIES})`;
        }
      break;
    case "packet": count(those("packetLabel")); break;
    case "kanban": count(those("cluster-label")); break;
  }
  return root;
}
