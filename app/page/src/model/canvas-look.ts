import type { InitializeConfig } from "mermaid";
import { lookOf } from "./diagram-look";
import type { Drawing, Shape } from "./drawing";

/** So wide a chart is drawn when its place does not say how wide it is, and the least and most that it is drawn for. */
const WIDTH = { usual: 560, least: 320, most: 960 };
export const widthOf = (place: unknown) => (typeof place === "number" && place > 0 ? Math.round(Math.min(WIDTH.most, Math.max(WIDTH.least, place))) : WIDTH.usual);

/**
 * How mermaid draws for a canvas. It is the look of the conversation, but a chart is as wide as its place, has axes without
 * lines, and begins with the color of the app.
 */
export function canvasLook(width: number): InitializeConfig {
  const look = lookOf(false);
  const tones = [4, 2, 0, 3, 1, 5].map((at) => (look.themeVariables.cScale as string[])[at]!);
  const axis = { showTick: false, showAxisLine: false, labelFontSize: 12, titleFontSize: 12, labelPadding: 8 };
  return {
    ...look,
    themeVariables: { ...look.themeVariables, plotColorArray: tones, ...Object.fromEntries(tones.map((it, at) => [`pie${at + 1}`, it])) },
    xyChart: { width, height: 220, xAxis: axis, yAxis: axis },
    gantt: { ...look.gantt, useWidth: width },
    quadrantChart: { chartWidth: 236, chartHeight: 236, xAxisLabelFontSize: 12, yAxisLabelFontSize: 12, pointLabelFontSize: 12 },
  };
}

/** The colors that `lookOf` gives mermaid as values, by what `servo.css` of a canvas calls them, which is right in light and in dark. */
const NAMES: Record<string, string> = {
  "#46a3e3": "s0", "#84bd5e": "s1", "#eab053": "s2", "#a078e1": "s3", "#5cb2aa": "s4", "#e57c54": "s5", "#e6e8ea": "ink", "#121315": "under", "#a2a5a9": "dim",
};
const escaped = (text: string) => text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/"/g, "&quot;");

/** A drawing as the text of an SVG, for a page that has `servo.css`. The names in it begin with `id`. */
export function svgOf({ root, width, height }: Drawing, id: string): string {
  const own = (value: string) =>
    escaped(value.replace(/#[\da-f]{6}\b/gi, (it) => (NAMES[it.toLowerCase()] ? `var(--${NAMES[it.toLowerCase()]})` : it)).replace(/(url\(\s*["']?#)/g, `$1${id}`));
  const draw = (it: Shape | string): string => {
    if (typeof it === "string") return escaped(it);
    const attributes: Record<string, string> = { ...it.attributes, ...(it === root ? { width: `${width}`, height: `${height}`, role: "img" } : {}) };
    const all = Object.entries(attributes).map(([name, value]) => ` ${name}="${name === "id" ? id + escaped(value) : own(value)}"`).join("");
    // Its styles shrink it from there where its place is narrow.
    const style = Object.entries({ ...it.style, ...(it === root ? { "--w": `${width}px` } : {}) }).map(([name, value]) => `${name}:${own(value)}`).join(";");
    return `<${it.name}${all}${style && ` style="${style}"`}>${it.inside.map(draw).join("")}</${it.name}>`;
  };
  return draw(root);
}
