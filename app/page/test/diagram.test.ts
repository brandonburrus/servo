import mermaid from "mermaid";
import { describe, expect, test } from "vitest";
import { Diagrams, isClosed } from "../src/model/diagram";
import { lookOf } from "../src/model/diagram-look";
import { type Drawing, type Shape, drawingOf } from "../src/model/drawing";

const svg = (inside: string) => drawingOf(`<svg xmlns="http://www.w3.org/2000/svg">${inside}</svg>`, 10, 10);
const all = (it: Shape | string): Shape[] => (typeof it === "string" ? [] : [it, ...it.inside.flatMap(all)]);
const textOf = (it: Shape | string): string => (typeof it === "string" ? it : it.inside.map(textOf).join(" "));

describe("the picture of a diagram", () => {
  test("has only what draws", () => {
    const it = svg(
      `<script>alert(1)</script><style>*{display:none}</style><foreignObject><div>x</div></foreignObject><image href="data:image/png;base64,x"/><use href="#a"/>`
      + `<a href="javascript:alert(1)" xlink:href="https://x.y" target="_top"><rect x="1" onclick="alert(1)" onload='x' data-a="b"/></a><animate attributeName="x"/>`,
    )!;
    expect(it.root.inside).toEqual([{ name: "g", attributes: {}, style: {}, inside: [{ name: "rect", attributes: { x: "1" }, style: {}, inside: [] }] }]);
  });
  test("names nothing outside of it", () => {
    const [one, two, three, four] = svg(
      `<path fill="url(https://x.y/a)" clip-path="url(#b)"/><path style="fill:url(//x.y);stroke:red;position:fixed;background:blue;--_a:var(--b);--other:1"/>`
      + `<path fill="u\\72l(https://x.y)"/><path mask="URL( &quot;http://x.y#a&quot; )" stroke="image-set('x')"/>`,
    )!.root.inside as Shape[];
    expect(one!.attributes).toEqual({ "clip-path": "url(#b)" });
    expect(two!.style).toEqual({ stroke: "red", "--_a": "var(--b)" });
    expect(three!.attributes).toEqual({});
    expect(four!.attributes).toEqual({});
  });
  test("has its text as text, and classes that are not the page's", () => {
    const it = svg(`<g class="node sheet"><text>a &lt;b&gt; &amp;amp; &#65;</text></g>`)!.root.inside[0] as Shape;
    expect(it.attributes.class).toBe("m-node m-sheet");
    expect(textOf(it)).toBe("a <b> &amp; A");
  });
  test("is nothing when the markup is not whole", () => {
    for (const it of ["<g>", "</g>", "<g></rect>", "<g x=1/>", "<!-- a -->", "<g x='<'/>", "<"]) expect(svg(it), it).toBeNull();
  });
  test("is that of the text, in the look of the app whatever the text says", async () => {
    const draw = async (text: string) => {
      const it = await mermaid.render("a", text, { config: lookOf(false) });
      return drawingOf(it.svg, it.width, it.height)!;
    };
    const plain = "flowchart LR\n  A[Test signs in] -->|Yes| B";
    const it = await draw(plain);
    expect(textOf(it.root)).toMatch(/Yes.*Test signs in.*B/);
    expect(all(it.root).filter((shape) => shape.name === "path" && shape.attributes.d).length).toBeGreaterThan(0);
    expect(await draw(`%%{init: {"theme": "forest", "themeVariables": {"mainBkg": "#ff0000"}, "fontFamily": "Papyrus"}}%%\n${plain}`)).toEqual(it);
    const linked = await draw(`${plain}\n  click A "https://x.y" _blank\n  style A fill:#f00`);
    expect(JSON.stringify(linked)).not.toContain("x.y");
  });
});

describe("a fence", () => {
  test("is closed by its last line", () => {
    expect(["```mermaid\na\n```", "```mermaid\na\n```\n\n", "~~~mermaid\na\n~~~"].every(isClosed)).toBe(true);
    expect(["```mermaid", "```mermaid\na", "```mermaid\na\n``"].some(isClosed)).toBe(false);
  });
});

/** A worker that answers when the test lets it. */
class Slow {
  static made: Slow[] = [];
  asked: { id: number; text: string }[] = [];
  isOver = false;
  onmessage: ((it: { data: unknown }) => void) | null = null;
  onerror: (() => void) | null = null;
  constructor() {
    Slow.made.push(this);
  }
  postMessage(it: { id: number; text: string }) {
    this.asked.push(it);
  }
  terminate() {
    this.isOver = true;
  }
  answer(drawing: Drawing | null) {
    this.onmessage!({ data: { id: this.asked.at(-1)!.id, drawing } });
  }
}

describe("the diagrams of a page", () => {
  const some = svg("<g/>")!;
  const begin = () => {
    Slow.made = [];
    return new Diagrams(() => new Slow() as unknown as Worker);
  };
  test("are drawn one by one, each once, and kept", async () => {
    const diagrams = begin();
    const [a, again, b] = [diagrams.draw("a", false), diagrams.draw("a", false), diagrams.draw("b", false)];
    const [worker] = Slow.made;
    expect(worker!.asked.map((it) => it.text)).toEqual(["a"]);
    expect(diagrams.drawn("a", false)).toBeUndefined();
    worker!.answer(some);
    worker!.answer(null);
    expect(await Promise.all([a, again, b])).toEqual([some, some, null]);
    expect(diagrams.drawn("a", false)).toBe(some);
    expect(diagrams.drawn("b", false)).toBeNull();
    expect(diagrams.drawn("a", true)).toBeUndefined();
    expect(Slow.made.length).toBe(1);
  });
  test("go on in a new worker when one breaks", async () => {
    const diagrams = begin();
    const [a, b] = [diagrams.draw("a", false), diagrams.draw("b", false)];
    Slow.made[0]!.onerror!();
    expect(await a).toBeNull();
    expect(Slow.made[0]!.isOver).toBe(true);
    Slow.made[1]!.answer(some);
    expect(await b).toBe(some);
  });
  test("are not drawn with characters that can't be seen", async () => {
    const diagrams = begin();
    expect(await diagrams.draw("flowchart LR\n\tA[pay \u202etxt]", false)).toBeNull();
    expect(Slow.made.length).toBe(0);
  });
});
