import { readFileSync } from "node:fs";
import mermaid from "mermaid";
import { expect, test } from "vitest";
import spaces from "../src/design/spaces.json";
import { canvasLook, svgOf, widthOf } from "../src/model/canvas-look";
import { drawingOf } from "../src/model/drawing";
import { toned } from "../src/model/drawing-tones";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
const css = read("../../../plugins/canvas/style/servo.css");
const draw = async (text: string, width = 500) => {
  const it = await mermaid.render("a", text, { config: canvasLook(width) });
  const drawing = drawingOf(it.svg, it.width, it.height)!;
  return svgOf({ ...drawing, root: toned(drawing.root) }, "d1-");
};

test("a drawing for a canvas has the colors of the canvas, so it is right in light and in dark", async () => {
  for (const text of ['pie\n  "A" : 3\n  "B" : 1', "xychart-beta\n  x-axis [a, b]\n  bar [1, 2]\n  line [2, 1]", "flowchart LR\n  A --> B{Ok?}", "gantt\n  section A\n  One : a, 2026-01-01, 2d"]) {
    const svg = await draw(text);
    expect(svg, text).toMatch(/^<svg .*<\/svg>$/s);
    expect(svg.match(/#(46a3e3|84bd5e|eab053|a078e1|5cb2aa|e57c54|e6e8ea|121315|a2a5a9)/gi), text).toBeNull();
    for (const [, name] of svg.matchAll(/var\(--([\w-]+)\)/g)) if (!name!.startsWith("_")) expect(css, `${text}: ${name}`).toContain(`--${name}:`);
  }
  expect(await draw('pie\n  "A" : 3')).toContain("var(--s4)");
});

test("a chart is as wide as its place, within reason", async () => {
  expect([0, undefined, "a", 10, 500.4, 5000].map(widthOf)).toEqual([560, 560, 560, 320, 500, 960]);
  expect(await draw("xychart-beta\n  bar [1, 2]", 700)).toMatch(/^<svg [^>]*viewBox="0 0 700 220"/);
});

test("its text stays text, and its names are its own", () => {
  const at = { attributes: {}, style: {}, inside: [] };
  const root = { ...at, name: "svg", inside: [
    { ...at, name: "marker", attributes: { id: "end" } },
    { ...at, name: "path", attributes: { "marker-end": "url(#end)", d: '"><script>' }, style: { stroke: '#46A3E3"' } },
    { ...at, name: "text", inside: ["<img> & #46a3e3"] },
  ] };
  expect(svgOf({ root, width: 1, height: 2 }, "d1-")).toBe(
    '<svg width="1" height="2" role="img" style="--w:1px"><marker id="d1-end"></marker><path marker-end="url(#d1-end)" d="&quot;>&lt;script>" style="stroke:var(--s0)&quot;"></path><text>&lt;img> &amp; #46a3e3</text></svg>',
  );
});

test("what the model reads of icons and classes is there", () => {
  const help = read("../../../plugins/canvas/src/pages.rs");
  const list = (from: string, to: string) => help.split(from)[1]!.split(to)[0]!.split(/\s+/).filter(Boolean);
  const listed = new Set(spaces.flatMap((it) => Object.keys(it.icons)));
  const own = [...css.matchAll(/\.icon-([\w-]+) \{/g)].map((it) => it[1]!);
  expect(list("Icons: ", "Icons for the tab").sort()).toEqual(own.sort());
  expect(list("Icons for the tab: ", "Mermaid:").filter((it) => !listed.has(it))).toEqual([]);
  for (const it of ["main", "plain", "danger", "small", "card", "rows", "bar", "grid", "stack", "grow", "segs", "stat", "tag", "note", "ok", "need", "bad", "work", "empty", "dim", "num", "columns", "share", "axis", "key"])
    expect(css, it).toMatch(new RegExp(`\\.${it}\\b`));
});
