import type { Drawing } from "./drawing";

// As in `diagram-worker.ts`: the text is anybody's, and what reads it has nothing at hand that could reach outside.
for (const it of ["fetch", "XMLHttpRequest", "WebSocket", "EventSource", "WebTransport", "importScripts", "indexedDB", "caches", "BroadcastChannel", "Worker"])
  Object.defineProperty(self, it, { value: undefined, configurable: false, writable: false });

type Draws = (text: string, isLight: boolean) => Promise<string>;
/** More than this would take the page long to draw. */
const MOST = 1_500_000;

async function graphviz(): Promise<Draws> {
  const viz = await (await import("@viz-js/viz")).instance();
  return async (text, isLight) => {
    const [ink, line] = isLight ? ["#26221b", "#877f70"] : ["#e6e8ea", "#8d9197"];
    const own = { color: line, fontcolor: ink, fontname: "Helvetica" };
    const { status, output, errors } = viz.render(text, {
      format: "svg", graphAttributes: { ...own, bgcolor: "transparent" }, nodeAttributes: own, edgeAttributes: { ...own, fontsize: 12 },
    });
    if (status !== "success") throw new Error(errors.map((it) => it.message).join("\n") || "It can't be drawn.");
    return output!;
  };
}
async function plantuml(): Promise<Draws> {
  await import("./worker-page");
  Object.assign(globalThis, { PLANTUML_VIZ: await import("@viz-js/viz") });
  const { renderToString } = await import("@plantuml/core");
  return (text, isLight) => new Promise((done, fails) => {
    const whole = /^\s*@start/m.test(text) ? text : `@startuml\n${text}\n@enduml`;
    renderToString(whole.split("\n"), (svg) => {
      // It draws what is wrong, too.
      const wrong = /\[From [^\]<]*\(line \d+\)/.test(svg);
      if (wrong) fails(new Error([...svg.matchAll(/<text[^>]*>([^<]*)/g)].at(-1)?.[1]?.trim() || "It can't be drawn."));
      else done(svg);
    }, (problem) => fails(new Error(problem)), { dark: !isLight });
  });
}
const parts = Promise.all([self.name === "dot" ? graphviz() : plantuml(), import("./drawing")]);

/** Colors that somebody chose are for a white ground. */
const hasOwn = (text: string) => (self.name === "dot" ? /\b(?:fillcolor|bgcolor)\s*=|\bfilled\b/ : /#[A-Za-z]{3,}|#[\da-f]{6}\b|\b(?:\w*Color|BackGround\w*)\b/i).test(text);

self.onmessage = async ({ data }: MessageEvent<{ id: number; text: string; isLight: boolean }>) => {
  const { id, text, isLight } = data;
  try {
    const [draw, { drawingOf }] = await parts;
    // Their classes would get the looks of mermaid's.
    const isWhite = !isLight && hasOwn(text);
    const svg = (await draw(text, isLight || isWhite)).replace(/^[^]*?(?=<svg[\s>])/, "").replace(/<!--[^]*?-->|<\?[^]*?\?>| class="[^"]*"/g, "");
    if (svg.length > MOST) throw new Error("It is too large.");
    const [x = 0, y = 0, width = 0, height = 0] = (/\sviewBox="([^"]*)"/.exec(svg)?.[1] ?? "").split(/\s+/).map(Number);
    const drawing: Drawing | null = drawingOf(svg.trim(), width, height);
    if (drawing && isWhite) {
      const ground = { x: x - 10, y: y - 10, width: width + 20, height: height + 20 };
      drawing.root.attributes.viewBox = Object.values(ground).join(" ");
      [drawing.width, drawing.height] = [ground.width, ground.height];
      drawing.root.inside.unshift({ name: "rect", attributes: { ...Object.fromEntries(Object.entries(ground).map(([name, value]) => [name, String(value)])), rx: "8", fill: "#fff" }, style: {}, inside: [] });
    }
    self.postMessage({ id, drawing });
  } catch (error) {
    self.postMessage({ id, drawing: null, problem: error instanceof Error ? error.message.slice(0, 1000) : null });
  }
};
