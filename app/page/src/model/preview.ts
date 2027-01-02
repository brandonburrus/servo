/** How high a page in a reply is at least and at most, in points. What is longer scrolls. */
const [LEAST, MOST] = [64, 480];
/** So many heights are kept, so that a page that is shown again has its height at once. */
const KEPT = 100;

interface Hears {
  isHigh(height: number): void;
  opens(url: string): void;
}

class Previewed {
  private heights = new Map<string, number>();

  heightOf = (code: string) => this.heights.get(code) ?? 160;

  /** Give the page `code` to its frame, which takes one. With `isStill`, none of its scripts run. Returns what ends the talk with it. */
  gives(frame: HTMLIFrameElement, code: string, isStill: boolean, { isHigh, opens }: Hears): () => void {
    const { port1, port2 } = new MessageChannel();
    // The page can say anything here, and only these two count.
    port1.onmessage = ({ data }: MessageEvent<{ height?: unknown; opens?: unknown } | null>) => {
      if (typeof data?.height === "number" && Number.isFinite(data.height)) {
        const height = Math.round(Math.min(Math.max(data.height, LEAST), MOST));
        if (this.heights.size >= KEPT) this.heights.delete(this.heights.keys().next().value!);
        this.heights.set(code, height);
        isHigh(height);
      } else if (typeof data?.opens === "string" && /^https?:\/\//.test(data.opens) && data.opens.length <= 4000) opens(data.opens);
    };
    // It has no origin that could be named. Only the document that the app put there is listening.
    frame.contentWindow?.postMessage({ html: code, styles: null, drawings: {}, saved: null, data: null, theme: "light", isPlugin: false, measures: true, isStill }, "*", [port2]);
    return () => port1.close();
  }
}
export const previewed = new Previewed();

const INK = "#e6e8ea";
/** Whether `source` names a color that can't be seen on a dark window. */
function hasDark(source: string): boolean {
  if (/[:"'\s](?:black|navy|midnightblue|darkslategray|darkblue)[;"'\s}]/i.test(source)) return true;
  for (const [, it] of source.matchAll(/#([\da-f]{3}|[\da-f]{6})\b/gi)) {
    const [r, g, b] = (it!.length === 3 ? [...it!].map((one) => one + one) : it!.match(/../g)!).map((one) => parseInt(one, 16)) as [number, number, number];
    if (r * 0.3 + g * 0.59 + b * 0.11 < 80) return true;
  }
  return false;
}

/** So many parts a drawing has at most, counting one each time that it is used. */
const PARTS = 20_000;
/** A part can be made of others that are used twice, and those again, which a few lines bring to millions. */
function sizeOf(page: Document): number {
  const known = new Map<Element, number>();
  const of = (it: Element): number => {
    const was = known.get(it);
    if (was !== undefined) return was;
    known.set(it, 0);
    let size = 1;
    for (const one of it.children) size += of(one);
    const name = it.localName === "use" && (it.getAttribute("href") ?? it.getAttributeNS("http://www.w3.org/1999/xlink", "href"));
    const used = name && name.startsWith("#") ? page.getElementById(name.slice(1)) : null;
    if (used) size += of(used);
    known.set(it, size);
    return size;
  };
  return of(page.documentElement);
}

/** A drawing that can be shown, and its size. Nothing when it can't be read. */
export function drawingOf(code: string, isLight: boolean): { source: string; width: number; height: number; real: { width: number; height: number }; isDark: boolean } | null {
  const named = /<svg[^>]*\sxmlns\s*=/.test(code) ? code : code.replace(/<svg(?=[\s>])/, '<svg xmlns="http://www.w3.org/2000/svg"');
  const page = new DOMParser().parseFromString(named.trim(), "image/svg+xml");
  const root = page.documentElement;
  if (root.localName !== "svg" || page.querySelector("parsererror")) return null;
  const sized = (name: string) => (/^[\d.]+(?:px)?$/.test(root.getAttribute(name)?.trim() ?? "") ? parseFloat(root.getAttribute(name)!) : 0);
  const [, , boxWidth = 0, boxHeight = 0] = (root.getAttribute("viewBox") ?? "").trim().split(/[\s,]+/).map(Number);
  if (sizeOf(page) > PARTS) return null;
  const ratio = boxWidth > 0 && boxHeight > 0 ? boxWidth / boxHeight : 2;
  let width = sized("width") || (sized("height") ? sized("height") * ratio : boxWidth || 300);
  let height = sized("height") || width / ratio;
  if (!(width > 0 && height > 0)) return null;
  const real = { width: Math.round(width), height: Math.round(height) };
  // A small one, such as an icon, gets large enough to see, and a high one fits.
  const scale = Math.min(MOST / height, Math.max(1, 96 / Math.max(width, height)));
  [width, height] = [width * scale, height * scale];
  const isDark = !isLight && hasDark(named);
  // What has no color is black, and nobody would see that in a dark window.
  if (!isLight && !isDark) {
    if (!root.hasAttribute("fill")) root.setAttribute("fill", INK);
    if (!root.hasAttribute("color")) root.setAttribute("color", INK);
  }
  if (!boxWidth) root.setAttribute("viewBox", `0 0 ${sized("width") || 300} ${sized("height") || 150}`);
  return { source: new XMLSerializer().serializeToString(root), width: Math.round(width), height: Math.round(height), real, isDark };
}
