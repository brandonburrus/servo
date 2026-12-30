/** An SVG picture as plain data: only elements and attributes that draw, and no way to run, load, or lead anywhere. */
export interface Shape {
  name: string;
  attributes: Record<string, string>;
  style: Record<string, string>;
  inside: (Shape | string)[];
}
export interface Drawing {
  width: number;
  height: number;
  root: Shape;
}

/** The elements that are drawn, by the name they are drawn with. A link is only a group. */
const ELEMENTS: Record<string, string> = Object.fromEntries([
  ...["svg", "g", "path", "rect", "circle", "ellipse", "line", "polygon", "polyline", "text", "tspan", "defs", "clipPath", "linearGradient",
    "radialGradient", "stop", "marker", "pattern", "mask", "symbol", "title", "desc"].map((it) => [it, it]),
  ["a", "g"],
]);
/** Those that hold no text of their own on the page. */
const TOLD = ["title", "desc"];
const ATTRIBUTES = new Set([
  "id", "d", "x", "y", "x1", "y1", "x2", "y2", "cx", "cy", "r", "rx", "ry", "dx", "dy", "fx", "fy", "width", "height", "points", "transform", "viewBox", "preserveAspectRatio",
  "fill", "fill-opacity", "fill-rule", "clip-rule", "clip-path", "mask", "opacity", "stroke", "stroke-width", "stroke-opacity", "stroke-dasharray", "stroke-dashoffset",
  "stroke-linecap", "stroke-linejoin", "stroke-miterlimit", "paint-order", "vector-effect", "font-family", "font-size", "font-style", "font-weight", "letter-spacing",
  "text-anchor", "text-decoration", "dominant-baseline", "alignment-baseline", "textLength", "lengthAdjust", "rotate",
  "offset", "stop-color", "stop-opacity", "gradientUnits", "gradientTransform", "spreadMethod", "clipPathUnits", "maskUnits", "maskContentUnits",
  "patternUnits", "patternContentUnits", "patternTransform", "marker-start", "marker-mid", "marker-end", "markerWidth", "markerHeight", "markerUnits", "refX", "refY", "orient",
]);
/** What of a style can be on an element. Nothing in it can move the element out of the picture. */
const STYLES = new Set([
  "fill", "fill-opacity", "stroke", "stroke-width", "stroke-opacity", "stroke-dasharray", "stroke-linecap", "stroke-linejoin", "opacity", "color",
  "font-family", "font-size", "font-style", "font-weight", "text-decoration", "text-anchor", "letter-spacing", "white-space", "paint-order", "stop-color", "stop-opacity",
]);

const NAMED: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };
const plainOf = (text: string) =>
  text.replace(/&(?:#x([\da-f]+)|#(\d+)|(\w+));/gi, (all, hex?: string, number?: string, name?: string) => {
    if (name) return NAMED[name] ?? all;
    const code = hex ? parseInt(hex, 16) : Number(number);
    return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "";
  });

/** Whether a value names nothing but a part of the picture itself. An escape could hide what it names. */
const isOwn = (value: string) => !value.includes("\\") && !/(?:image|image-set|src|element)\s*\(|@import|expression/i.test(value)
  && [...value.matchAll(/url\s*\(([^)]*)/gi)].every((it) => /^\s*["']?#[\w-]+["']?\s*$/.test(it[1]!));

/** The parts of a style, apart at the semicolons that are not in quotes or brackets. */
function styleOf(text: string): Record<string, string> {
  const style: Record<string, string> = {};
  for (const [part] of text.matchAll(/(?:"[^"]*"|'[^']*'|[^;"'])+/g)) {
    const at = part.indexOf(":");
    const name = part.slice(0, at).trim();
    const value = part.slice(at + 1).trim();
    if (at > 0 && value && (STYLES.has(name) || /^--_\w+$/.test(name)) && isOwn(value)) style[name] = value;
  }
  return style;
}

/**
 * Reads the SVG that mermaid wrote. It is made from text that anybody can have written, so what is not known
 * here is left out, and markup that is not as mermaid writes it gives nothing at all.
 */
export function drawingOf(svg: string, width: number, height: number): Drawing | null {
  const top: Shape = { name: "", attributes: {}, style: {}, inside: [] };
  /** What is open, with `null` for an element that is left out. */
  const open: { name: string; shape: Shape | null }[] = [{ name: "", shape: top }];
  const mark = /<(\/?)([A-Za-z][\w:-]*)((?:\s+[\w:-]+\s*=\s*(?:"[^"<]*"|'[^'<]*'))*)\s*(\/?)>|([^<]+)/y;
  let at = 0;
  while (at < svg.length) {
    mark.lastIndex = at;
    const found = mark.exec(svg);
    if (!found) return null;
    at = mark.lastIndex;
    const [, isEnd, name, written, isWhole, text] = found;
    const { shape: into } = open.at(-1)!;
    if (text !== undefined) {
      if (into && ["text", "tspan", ...TOLD].includes(into.name)) into.inside.push(plainOf(text));
      continue;
    }
    if (isEnd) {
      if (open.length < 2 || open.pop()!.name !== name) return null;
      continue;
    }
    const known = Object.hasOwn(ELEMENTS, name!) ? ELEMENTS[name!]! : null;
    const shape: Shape | null = into && known ? { name: known, attributes: {}, style: {}, inside: [] } : null;
    if (shape) {
      for (const [, key, double, single] of written!.matchAll(/([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g)) {
        const value = plainOf(double ?? single ?? "");
        if (key === "style") shape.style = styleOf(value);
        else if (key === "class") {
          // The page has classes of its own.
          const own = value.split(/\s+/).filter((it) => /^[\w-]+$/.test(it)).map((it) => `m-${it}`).join(" ");
          if (own) shape.attributes.class = own;
        } else if (ATTRIBUTES.has(key!) && isOwn(value)) shape.attributes[key!] = value;
      }
      into!.inside.push(shape);
    }
    if (!isWhole) open.push({ name: name!, shape });
  }
  const [root] = top.inside;
  if (open.length !== 1 || top.inside.length !== 1 || typeof root !== "object" || root.name !== "svg") return null;
  return width > 0 && height > 0 ? { width, height, root } : null;
}
