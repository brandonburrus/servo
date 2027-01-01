import type { Drawing, Shape } from "./drawing";
import { all, has, number, shapes, textOf } from "./drawing-tones";

/** The name that mermaid makes up for a commit that the text gives none. */
const MADE_UP = /^\d+-[\da-f]{7}$/;
/** The place that a name has below its commit, which stand 50 apart. */
const UNDER_COMMIT = 52;
/** The width of a character of an axis, at most, and the gap to the next label. */
const AXIS = { character: 5.6, gap: 10 };
/** The head of a person, and the largest name in a treemap. */
const HEAD = 24;
const LEAF = 15;

const set = (it: Shape, values: Record<string, number>) => Object.assign(it.attributes, Object.fromEntries(Object.entries(values).map(([name, value]) => [name, `${value}`])));

/** Without so much of the empty room above and below. */
function trimmed(it: Drawing, above: number, below: number): Drawing {
  const [x, y, width, height] = (it.root.attributes.viewBox ?? "").split(/\s+/).map(Number) as [number, number, number, number];
  if (!(height > above + below)) return it;
  it.root.attributes.viewBox = `${x} ${y + above} ${width} ${height - above - below}`;
  return { ...it, height: it.height * ((height - above - below) / height) };
}

/** Puts right what mermaid draws in a way that no setting changes. */
export function fixed(drawing: Drawing): Drawing {
  const { root } = drawing;
  const kind = /(?:^|\s)m-mermaid-([\w-]+)/.exec(root.attributes.class ?? "")?.[1] ?? "";
  const those = (name: string) => all(root).filter((it) => has(it, name));

  switch (kind) {
    case "sankey": {
      // The names come last, or the flows are drawn over them.
      const isName = (it: Shape | string) => typeof it !== "string" && has(it, "node-labels");
      root.inside = [...root.inside.filter((it) => !isName(it)), ...root.inside.filter(isName)];
      break;
    }
    case "gitGraph":
      for (const labels of those("commit-labels")) {
        labels.inside = labels.inside.filter((it) => !MADE_UP.test(textOf(it).trim()));
        const isSlanted = shapes(labels).some((it) => shapes(it).some((one) => number(one, "width") > UNDER_COMMIT));
        // Without the turn a name is centered below its commit.
        if (!isSlanted) for (const it of shapes(labels)) delete it.attributes.transform;
        else labels.attributes.class += " m-slanted";
        if (!labels.inside.length) return trimmed(drawing, 0, 40);
      }
      break;
    case "gantt": {
      const ticks = those("tick").flatMap((it) => shapes(it).filter((one) => one.name === "text"));
      let free = -Infinity;
      for (const it of ticks) {
        const half = (textOf(it).length * AXIS.character) / 2;
        if (number(it, "x") - half < free) it.inside = [];
        else free = number(it, "x") + half + AXIS.gap;
      }
      return trimmed(drawing, 0, 22);
    }
    case "timeline":
      for (const node of those("timeline-node")) {
        const [box, text] = [shapes(node).find((it) => has(it, "node-bkg")), shapes(node).find((it) => it.name === "text")];
        const ends = /^M([-\d.]+),([-\d.]+)L[-\d.]+,[-\d.]+Q[-\d.]+,([-\d.]+) .*L([-\d.]+),[-\d.]+Z$/.exec(box?.attributes.d ?? "");
        if (!box || !ends) continue;
        // Mermaid leaves the lower corners square, and the text near the top.
        const [left, bottom, top, right] = ends.slice(1).map(Number) as [number, number, number, number];
        box.name = "rect";
        box.attributes = { class: box.attributes.class!, x: `${left}`, y: `${top}`, width: `${right - left}`, height: `${bottom - top}`, rx: "9" };
        if (text && text.inside.every((it) => typeof it === "string")) text.attributes.y = `${(top + bottom) / 2 + 4.6}`;
      }
      return trimmed(drawing, 24, 30);
    case "er":
      // The first line around the table has square corners, and its box has one already.
      for (const it of those("divider")) it.attributes.d = it.attributes.d?.replace(/^M[^MZ]*Z/, "") ?? "";
      break;
    case "journey":
      // Whoever takes part stands below the step, where no text can be.
      for (const task of those("task")) {
        const box = shapes(task).find((it) => it.name === "rect");
        const people = shapes(task).filter((it) => /(?:^|\s)m-actor-/.test(it.attributes.class ?? ""));
        if (box) people.forEach((it, at) => set(it, { cx: number(box, "x") + 8 + at * 12, cy: number(box, "y") + number(box, "height") + 11 }));
      }
      return trimmed(drawing, 0, 14);
    case "c4":
      for (const person of those("c4-person")) {
        const box = shapes(person).find((it) => it.name === "rect");
        const head = shapes(person).find((it) => it.name === "circle");
        if (box && head) set(head, { r: HEAD, cy: number(box, "y") - HEAD + 4 });
      }
      break;
    case "treemap":
      // Mermaid makes a name as large as its box lets it be.
      for (const node of those("treemapNode")) {
        const [name, value] = ["treemapLabel", "treemapValue"].map((it) => shapes(node).find((one) => has(one, it)));
        if (name && number(name, "font-size") > LEAF) {
          set(name, { "font-size": LEAF });
          if (value) set(value, { "font-size": LEAF - 2, y: number(name, "y") + 11 });
        }
      }
      break;
    case "pie":
      return { ...drawing, width: drawing.width * 0.75, height: drawing.height * 0.75 };
  }
  return drawing;
}
