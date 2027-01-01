import type { InitializeConfig } from "mermaid";
import widths from "../design/geist-widths.json";

/** The colors that tell things apart, in the order of the terminal, as `--s0` to `--s5` of `reading.css` have them. */
const DARK = { ink: "#e6e8ea", paper: "#121315", line: "#a2a5a9", tones: ["#46a3e3", "#84bd5e", "#eab053", "#a078e1", "#5cb2aa", "#e57c54"] };
const LIGHT = { ink: "#26221b", paper: "#fffcf4", line: "#655e52", tones: ["#006dc7", "#2b7c0e", "#a35200", "#6d3be8", "#037d71", "#c23c00"] };

/**
 * How mermaid draws. The colors of lines, boxes, and texts are the variables that `reading.css` sets on `.dia`, so they
 * follow the page. Its lists of colors can't be variables, so they are given for light or dark.
 */
export function lookOf(isLight: boolean): InitializeConfig {
  const { ink, paper, line, tones } = isLight ? LIGHT : DARK;
  const pie = Object.fromEntries(Array.from({ length: 12 }, (_, at) => [`pie${at + 1}`, tones[at % tones.length]]));
  return {
    theme: "base",
    darkMode: !isLight,
    securityLevel: "strict",
    deterministic: true,
    fontTables: [widths as NonNullable<InitializeConfig["fontTables"]>[number]],
    fontFamily: "Geist",
    themeVariables: {
      fontFamily: "Geist", fontSize: "13px", strokeWidth: "1.4px", radius: "9px", background: paper, primaryColor: paper, primaryTextColor: ink, lineColor: line,
      cScale: tones, cScaleLabel: tones.map(() => ink), ...pie,
      // A chart begins with the two that are furthest apart.
      plotColorArray: [0, 5, 1, 3, 2, 4].map((at) => tones[at]!),
    },
    // A diagram says what is in it, and the app how it looks.
    secure: ["secure", "securityLevel", "startOnLoad", "maxTextSize", "maxEdges", "suppressErrorRendering", "theme", "themeVariables", "themeCSS", "darkMode", "look", "fontFamily", "altFontFamily", "fontSize", "handDrawnSeed"],
    sequence: { mirrorActors: false, height: 36, width: 110, actorMargin: 60 },
    flowchart: { minNodeWidth: 0, nodeSpacing: 34, rankSpacing: 42, padding: 12 },
    // As large as they are read well, and no wider than a conversation where that can be said.
    gantt: { useWidth: 780, barHeight: 24, barGap: 6, leftPadding: 110, rightPadding: 30, fontSize: 12, sectionFontSize: 12 },
    journey: { width: 130, height: 44, taskMargin: 30, leftMargin: 110 },
    sankey: { width: 640, height: 320, nodePadding: 18 },
    xyChart: { width: 620, height: 360 },
    quadrantChart: { chartWidth: 420, chartHeight: 420 },
    radar: { width: 320, height: 320 },
    packet: { bitWidth: 25 },
    architecture: { iconSize: 56 },
    treemap: { nodeWidth: 82, nodeHeight: 28 },
  };
}
