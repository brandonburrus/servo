import type { Talk, Told } from "./cdp";

/** Something on the page, in the order that a screen reader goes through it. */
export interface Row {
  /** Its element, as `nodeIn` numbers it. */
  node: number;
  depth: number;
  role: string;
  name: string;
  /** What is in it or true of it, such as `= "a@b.c"` and `disabled`. */
  more: string[];
  /** Whether it can be used, and so has a short name. */
  isUsable: boolean;
}
/** A frame of another site, which is only named. */
export interface Skipped {
  address: string;
}
export interface Reading {
  rows: (Row | Skipped)[];
}

const USABLE = new Set([
  "button", "link", "textbox", "searchbox", "combobox", "listbox", "option", "checkbox", "radio", "switch", "slider", "spinbutton", "tab",
  "menuitem", "menuitemcheckbox", "menuitemradio", "treeitem", "gridcell", "columnheader", "DisclosureTriangle", "PopUpButton",
  "Date", "DateTime", "InputTime", "ColorWell", "Canvas", "Video", "Audio",
]);
/** These say nothing by themselves, and what is in them stands for them. */
const PLAIN = new Set([
  "none", "generic", "RootWebArea", "InlineTextBox", "LayoutTable", "LayoutTableRow", "LayoutTableCell", "Section", "paragraph", "LabelText",
  "strong", "emphasis", "rowgroup", "Pre", "Abbr", "SvgRoot", "Iframe", "IframePresentational", "code", "mark", "time", "DescriptionList",
  "DescriptionListTerm", "DescriptionListDetail", "ListMarker", "superscript", "subscript", "insertion", "deletion", "Figcaption",
]);
/** What is in these is their name already. */
const WHOLE = new Set([
  "button", "link", "heading", "option", "checkbox", "radio", "switch", "tab", "menuitem", "menuitemcheckbox", "menuitemradio", "textbox",
  "searchbox", "slider", "spinbutton", "clickable", "PopUpButton", "image", "DisclosureTriangle",
]);
const STATES: Record<string, (value: Told) => string | false> = {
  disabled: (it) => it === true && "disabled",
  checked: (it) => (it === "mixed" ? "partly checked" : it === "true" || it === true ? "checked" : "not checked"),
  pressed: (it) => it === "true" && "pressed",
  selected: (it) => it === true && "selected",
  expanded: (it) => (it ? "open" : "closed"),
  required: (it) => it === true && "required",
  invalid: (it) => it !== "false" && it !== false && "invalid",
  readonly: (it) => it === true && "read only",
  focused: (it) => it === true && "has the focus",
  level: (it) => `level ${it}`,
};
const SECRET = /(^|\s)(current-password|new-password|one-time-code|cc-\S+)(\s|$)/i;
/** What is said of a field that only the owner may see. */
export const FILLED = "filled in, which only the owner sees";
const VALUE_MOST = 200;

const flat = (text: string) => text.replace(/\s+/g, " ").trim();

interface Facts {
  /** Elements that take a click and are not of a kind that says so. */
  clickable: Set<number>;
  secret: Set<number>;
  /** By the frame's element. */
  frames: Map<number, string>;
}

/** What the accessibility tree does not have. */
function factsOf({ documents, strings }: Told): Facts {
  const facts: Facts = { clickable: new Set(), secret: new Set(), frames: new Map() };
  for (const { nodes, layout } of documents) {
    const cursor = new Map<number, string>();
    layout.nodeIndex.forEach((node: number, at: number) => cursor.set(node, strings[layout.styles[at]?.[0]] ?? ""));
    const listens = new Set<number>(nodes.isClickable?.index);
    nodes.backendNodeId.forEach((id: number, at: number) => {
      const tag = strings[nodes.nodeName[at]];
      // A list that hears the clicks of all that is in it is not one thing to click.
      const parent = cursor.get(nodes.parentIndex[at]);
      if (cursor.get(at) === "pointer" && (listens.has(at) || parent !== "pointer") && nodes.nodeType[at] === 1) facts.clickable.add(id);
      if (tag !== "INPUT" && tag !== "TEXTAREA") return;
      const own: number[] = nodes.attributes[at] ?? [];
      for (let i = 0; i < own.length; i += 2) {
        const [name, value] = [strings[own[i]!], strings[own[i + 1]!]];
        if ((name === "type" && /^password$/i.test(value)) || (name === "autocomplete" && SECRET.test(value))) facts.secret.add(id);
      }
    });
  }
  return facts;
}

/** A part of the tab with a process of its own: the page, or a frame of another site with what is in it. */
export interface Part {
  talk: Talk;
  /** Its number in the tab. */
  n: number;
  /** The frame that it begins with. */
  root: string;
  /** The part that has that frame's element, or null for the page. */
  above: Part | null;
}

export interface FrameOf {
  id: string;
  address: string;
  part: Part;
}

const NODES = 2 ** 32;
/** Each part numbers its elements from the start, so an element's number has that of its part in it. */
export const nodeIn = (part: Part, backendNodeId: number) => part.n * NODES + backendNodeId;
export const partOf = (node: number) => Math.floor(node / NODES);
export const within = (node: number) => node % NODES;

/**
 * Read a tab. `allowed` says whether a frame is of a site that may be read, and `found` hears in which
 * frame each element is.
 */
export async function read(
  main: string, frames: Map<string, FrameOf>, allowed: (address: string) => boolean, found: (node: number, frame: string) => void,
): Promise<Reading> {
  const known = new Map<Part, Promise<Facts>>();
  const factsIn = (part: Part) => {
    const facts = known.get(part)
      ?? part.talk.send("DOMSnapshot.captureSnapshot", { computedStyles: ["cursor"], includePaintOrder: false }).then(factsOf);
    known.set(part, facts);
    return facts;
  };
  const rows: Reading["rows"] = [];
  const ofFrame = async ({ id, part }: FrameOf, depth: number) => {
    const facts = await factsIn(part);
    const { nodes } = await part.talk.send("Accessibility.getFullAXTree", { frameId: id });
    const all = new Map<string, Told>(nodes.map((it: Told) => [it.nodeId, it]));
    const visit = async (it: Told, depth: number): Promise<void> => {
      const role: string = it.role?.value ?? "none";
      const node: number = it.backendDOMNodeId ?? 0;
      const name = flat(String(it.name?.value ?? ""));
      const children = (it.childIds ?? []).map((id: string) => all.get(id)).filter(Boolean);
      const inner = async (depth: number) => {
        for (const child of children) await visit(child, depth);
      };
      if (/^Iframe/.test(role)) {
        const { node: described } = await part.talk.send("DOM.describeNode", { backendNodeId: node });
        const frame = frames.get(described.frameId);
        if (frame && allowed(frame.address)) return ofFrame(frame, depth);
        if (frame || described.frameId) rows.push({ address: frame?.address ?? "" });
        return;
      }
      if (role === "StaticText") {
        if (name) rows.push({ node: nodeIn(part, node), depth, role: "", name, more: [], isUsable: false });
        return;
      }
      const isClickable = facts.clickable.has(node) && !USABLE.has(role) && !it.ignored;
      if ((it.ignored || PLAIN.has(role)) && !isClickable) return inner(depth);
      const own = PLAIN.has(role) ? "clickable" : role;
      const more = moreOf(it, facts.secret.has(node));
      const before = rows.length;
      const row: Row = {
        node: nodeIn(part, node), depth, role: own, name: name || (own === "clickable" || own === "listitem" ? textIn(children, all) : ""), more,
        isUsable: isClickable || USABLE.has(role) || it.properties?.some((it: Told) => it.name === "editable"),
      };
      rows.push(row);
      found(row.node, id);
      if (WHOLE.has(own) && row.name) {
        // What can be used inside of it is still there, such as a button in a card that takes clicks too.
        await inner(depth + 1);
        const inside = rows.splice(before + 1).filter((it) => "address" in it || it.isUsable);
        rows.push(...inside);
        return;
      }
      await inner(depth + 1);
      // A list or a table says nothing without what is in it, and an item is its text.
      const inside = rows.slice(before + 1);
      if (own === "listitem") {
        const isText = inside.every((it) => "role" in it && !it.role);
        if (isText) rows.splice(before + 1);
        else row.name = name;
      }
      if (!row.isUsable && !row.name && !inside.length && own !== "image") rows.splice(before, 1);
    };
    const root = nodes.find((it: Told) => !it.parentId);
    if (root) await visit(root, depth);
  };
  const page = frames.get(main);
  if (page) await ofFrame(page, 0);
  return { rows: joined(rows) };
}

function textIn(children: Told[], all: Map<string, Told>): string {
  const found: string[] = [];
  const visit = (it: Told) => {
    if (it.role?.value === "StaticText") found.push(String(it.name?.value ?? ""));
    else for (const id of it.childIds ?? []) if (all.has(id)) visit(all.get(id));
  };
  children.forEach(visit);
  return flat(found.join(" ")).slice(0, VALUE_MOST);
}

function moreOf(it: Told, isSecret: boolean): string[] {
  const more: string[] = [];
  const value = it.value?.value;
  const properties: Told[] = it.properties ?? [];
  if (isSecret) more.push(value ? FILLED : "for the owner");
  else if (value !== undefined && value !== "" && flat(String(value)) !== flat(String(it.name?.value ?? ""))) {
    const text = flat(String(value));
    more.push(`= ${JSON.stringify(text.length > VALUE_MOST ? `${text.slice(0, VALUE_MOST)}…` : text)}`);
  }
  for (const { name, value } of properties) {
    const said = STATES[name]?.(value?.value);
    if (said) more.push(said);
  }
  return more;
}

/** Text that is in several elements, such as a word in bold, is one line. */
function joined(rows: Reading["rows"]): Reading["rows"] {
  const all: Reading["rows"] = [];
  for (const it of rows) {
    const last = all.at(-1);
    if ("role" in it && !it.role && last && "role" in last && !last.role && last.depth === it.depth) {
      last.name = `${last.name} ${it.name}`.replace(/ ([,.;:!?)])/g, "$1");
    } else all.push(it);
  }
  return all;
}

/** A row in words. `ref` gives its short name when it has one. */
export function lineOf(it: Row | Skipped, ref: (it: Row) => string): string {
  if ("address" in it) return `[a frame of ${siteOf(it.address) || "another site"}, which is not read]`;
  const own = it.isUsable ? ` ${ref(it)}` : "";
  const start = "  ".repeat(Math.min(it.depth, 8));
  if (!it.role) return start + it.name;
  const more = it.more.length ? ` (${it.more.join(", ")})` : "";
  return `${start}${it.role}${it.name ? ` ${JSON.stringify(it.name)}` : ""}${own}${more}`;
}

/** The site of an address: its host with its port. */
export function siteOf(address: string): string {
  try {
    const it = new URL(address);
    return /^https?:$/.test(it.protocol) ? it.host : "";
  } catch {
    return "";
  }
}
