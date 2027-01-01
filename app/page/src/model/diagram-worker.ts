// The text of a diagram is anybody's, so it is drawn apart from the page, with nothing at hand that could
// reach outside. This goes before the rest is loaded.
for (const it of ["fetch", "XMLHttpRequest", "WebSocket", "EventSource", "WebTransport", "importScripts", "indexedDB", "caches", "BroadcastChannel", "Worker"])
  Object.defineProperty(self, it, { value: undefined, configurable: false, writable: false });

const parts = Promise.all([import("mermaid"), import("./diagram-look"), import("./drawing"), import("./drawing-tones"), import("./drawing-fixed"), import("./canvas-look")]);

self.onmessage = async ({ data }: MessageEvent<{ id: number; text: string; isLight: boolean; width: number | null }>) => {
  const { id, text, isLight, width: place } = data;
  try {
    const [{ default: mermaid }, { lookOf }, { drawingOf }, { toned }, { fixed }, { canvasLook }] = await parts;
    const { svg, width, height } = await mermaid.render(`dia${id}`, text, { config: place === null ? lookOf(isLight) : canvasLook(place) });
    const drawn = drawingOf(svg, width, height);
    const drawing = drawn && fixed(drawn);
    self.postMessage({ id, drawing: drawing && { ...drawing, root: toned(drawing.root) } });
  } catch (error) {
    // It does not parse, or is of a kind that is not known. The page shows its text.
    self.postMessage({ id, drawing: null, problem: error instanceof Error ? error.message.slice(0, 1000) : null });
  }
};
