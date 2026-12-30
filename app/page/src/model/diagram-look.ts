import type { InitializeConfig } from "mermaid";
import widths from "../design/geist-widths.json";

const DARK = { ink: "#e6e4ea", paper: "#100e14", tones: ["#5cb2aa", "#46a3e3", "#a078e1", "#eab053", "#84bd5e", "#de5dba", "#e57c54", "#e3625e"] };
const LIGHT = { ink: "#241f2e", paper: "#fffdf6", tones: ["#049a8b", "#0089fa", "#9747ff", "#d27400", "#369c11", "#f20dbd", "#f64e06", "#f01b0f"] };

/** `one` with `share` of it over `ground`. Mermaid takes only whole colors for its lists. */
function over(one: string, ground: string, share: number): string {
  const part = (it: string, at: number) => parseInt(it.slice(at, at + 2), 16);
  return `#${[1, 3, 5].map((at) => Math.round(part(one, at) * share + part(ground, at) * (1 - share)).toString(16).padStart(2, "0")).join("")}`;
}

/**
 * How mermaid draws. The colors of lines, boxes, and texts are the variables that `reading.css` sets on `.dia`, so they
 * follow the page. Its lists of colors can't be variables, so they are given for light or dark.
 */
export function lookOf(isLight: boolean): InitializeConfig {
  const { ink, paper, tones } = isLight ? LIGHT : DARK;
  const quiet = tones.map((it) => over(it, paper, isLight ? 0.16 : 0.24));
  const solid = tones.map((it) => over(it, paper, isLight ? 0.55 : 0.62));
  const inks = tones.map(() => ink);
  return {
    theme: "base",
    darkMode: !isLight,
    securityLevel: "strict",
    deterministic: true,
    fontTables: [widths as NonNullable<InitializeConfig["fontTables"]>[number]],
    fontFamily: "Geist",
    themeVariables: {
      fontFamily: "Geist", fontSize: "13px", strokeWidth: "1.4px", radius: "9px", background: paper, primaryColor: quiet[0], primaryTextColor: ink, lineColor: isLight ? "#655f66" : "#aaa6b2",
      cScale: quiet, cScaleLabel: inks, cScaleInv: solid, git: solid, gitInv: quiet, gitBranchLabel: inks,
      pie1: solid[0], pie2: solid[1], pie3: solid[2], pie4: solid[3], pie5: solid[4], pie6: solid[5], pie7: solid[6], pie8: solid[7],
      seriesColorArray: solid, plotColorArray: [solid[0], tones[1], tones[3], tones[2], tones[4], tones[5]], bkgColorArray: quiet, borderColorArray: tones,
    },
    // A diagram says what is in it, and the app how it looks.
    secure: ["secure", "securityLevel", "startOnLoad", "maxTextSize", "maxEdges", "suppressErrorRendering", "theme", "themeVariables", "themeCSS", "darkMode", "look", "fontFamily", "altFontFamily", "fontSize", "handDrawnSeed"],
    sequence: { mirrorActors: false, height: 36, width: 110, actorMargin: 60 },
    flowchart: { minNodeWidth: 0, nodeSpacing: 34, rankSpacing: 42, padding: 12 },
  };
}
