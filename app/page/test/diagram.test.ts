import mermaid from "mermaid";
import { describe, expect, test } from "vitest";
import { Diagrams, isClosed } from "../src/model/diagram";
import { lookOf } from "../src/model/diagram-look";
import { type Drawing, type Shape, drawingOf } from "../src/model/drawing";
import { fixed } from "../src/model/drawing-fixed";
import { type Toned, memberOf, toned, wordsOf } from "../src/model/drawing-tones";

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

describe("what mermaid draws wrong", () => {
  const draw = async (text: string) => {
    const it = await mermaid.render("a", text, { config: lookOf(false) });
    return fixed(drawingOf(it.svg, it.width, it.height)!);
  };
  const those = (it: Drawing, name: string) => all(it.root).filter((one) => ` ${one.attributes.class ?? ""} `.includes(` m-${name} `));
  test("the names of a sankey diagram are over its flows", async () => {
    const it = await draw("sankey-beta\n\nFarm,Shop,10\nShop,People,8");
    expect((it.root.inside.at(-1) as Shape).attributes.class).toBe("m-node-labels");
  });
  test("a commit has the name that it was given, and none that was made up", async () => {
    const it = await draw('gitGraph\n  commit\n  commit id: "Start"\n  branch b\n  commit');
    const [labels] = those(it, "commit-labels");
    expect(textOf(labels!).trim()).toBe("Start");
    expect((labels!.inside[0] as Shape).attributes.transform).toBeUndefined();
    const long = await draw('gitGraph\n  commit id: "Add the limiter"');
    expect((those(long, "commit-labels")[0]!.inside[0] as Shape).attributes.transform).toContain("rotate");
  });
  test("the days of a plan don't run into each other, and all of it fits", async () => {
    const it = await draw("gantt\n  dateFormat YYYY-MM-DD\n  section Build\n  Design :a, 2024-01-01, 5d\n  Code :after a, 7d");
    const at = those(it, "tick").flatMap((one) => all(one).filter((text) => text.name === "text" && text.inside.length)).map((text) => Number(text.attributes.x));
    expect(at.length).toBeGreaterThan(3);
    expect(Math.min(...at.slice(1).map((x, n) => x - at[n]!))).toBeGreaterThan(60);
    expect(it.width).toBeLessThanOrEqual(832);
  });
  test("people of a journey stand below the step and apart", async () => {
    const it = await draw("journey\n  section Work\n    Meet: 2: Me, Team");
    const [task] = those(it, "task");
    const box = (task!.inside as Shape[]).find((one) => one.name === "rect")!.attributes;
    const people = (task!.inside as Shape[]).filter((one) => one.attributes.class?.includes("m-actor-")).map((one) => one.attributes);
    expect(people).toHaveLength(2);
    expect(Number(people[0]!.cy)).toBeGreaterThan(Number(box.y) + Number(box.height));
    expect(Number(people[1]!.cx) - Number(people[0]!.cx)).toBe(12);
  });
  test("a table has one line around it", async () => {
    const it = await draw("erDiagram\n  A {\n    int id\n  }");
    expect(those(it, "divider").map((one) => one.attributes.d).join()).not.toMatch(/Z|^$/);
  });
});

describe("the colors of a diagram, which are those of the terminal", () => {
  const said = (text: string, parts: Toned[]) => parts.map(([from, to, tone]) => `${text.slice(from, to).trim()}: ${tone}`).join(", ");
  const words = (text: string) => said(text, wordsOf(text));
  const members = (text: string) => said(text, memberOf(text));
  /** Each text with a tone, by what it says. */
  const tones = async (text: string) => {
    const it = await mermaid.render("a", text, { config: lookOf(false) });
    const parts = all(toned(drawingOf(it.svg, it.width, it.height)!.root));
    return Object.fromEntries(parts.flatMap((one) => {
      const tone = /(?:^| )t-(\S+)/.exec(one.attributes.class ?? "")?.[1];
      return tone ? [[one.inside.map(textOf).join(""), tone]] : [];
    }));
  };
  test("words beside the lines say how something went", () => {
    expect(["alt [valid]", "[Invalid token]", "Yes", "No", "then retry.", "no change"].map(words)).toEqual(["valid: good", "Invalid: bad", "Yes: good", "No: bad", "retry: caution", ""]);
    expect(["not valid", "isn't ready", "no errors"].map(words)).toEqual(["valid: bad", "ready: bad", "errors: good"]);
    expect(["POST /login", "GET /delete", "DELETE FROM users", "get the post"].map(words)).toEqual(["POST: good", "GET: info", "DELETE: bad", ""]);
    expect(["200 OK", "404 not found", "302", "HTTP 503", "200 users", "250"].map(words)).toEqual(["200: good, OK: good", "404: caution", "302: info", "503: bad", "", ""]);
    expect(words("error_code is-valid /error a.valid constructor")).toBe("");
  });
  test("members of a class are colored as code", () => {
    expect(members("+int tokens")).toBe("+: delimiter, int: type, tokens: variable");
    expect(members("name: std::String")).toBe("name: variable, : std::String: type");
    expect(members("+take(key, Map<a, b> all) : bool")).toBe("+: delimiter, take: function, (: delimiter, key: variable, ,: delimiter, Map<a, b>: type, all: variable, ): delimiter, : bool: type");
    expect(members("int most = 3")).toBe("int: type, most: variable, = 3: constant");
  });
  test("a node is told by its shape, whatever colors it brings along", async () => {
    expect(await tones("flowchart LR\n a[Box] --> b(Round) -->|valid key| c{Ask} --> d([End]) --> e[(Store)] --> f[[Sub]] --> g{{Hex}} --> h((Circle))\n style a fill:#f00,color:#fff")).toEqual({
      Box: "step", Round: "step", valid: "good", Ask: "decision", End: "terminal", Store: "store", Sub: "other", Hex: "other", Circle: "terminal",
    });
  });
  test("other kinds have theirs", async () => {
    expect(await tones("sequenceDiagram\n Client->>Router: GET /\n Router-->>Client: 429")).toEqual({ Client: "step", Router: "step", GET: "info", 429: "caution" });
    expect(await tones("erDiagram\n KEY {\n string id\n }")).toEqual({ KEY: "step", string: "type", id: "variable" });
    expect(Object.values(await tones("journey\n title A\n section S\n a: 5: C\n b: 2: C\n c: 1: C"))).toEqual(["good", "caution", "bad"]);
    expect(await tones("treemap-beta\n\"A\"\n  \"x\": 10\n\"B\"\n  \"z\": 4")).toEqual({ A: "s0", x: "s0", B: "s1", z: "s1" });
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
