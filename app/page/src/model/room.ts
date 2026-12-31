/** What the columns of the window need, in points, with the space beside them. */
export const SIDEBAR = { least: 200, usual: 272, most: 480 };
/** What a sidebar that the owner made wide leaves of the conversation, and of the side panel. */
const LEFT = { talk: 400, panel: 360 };
/** The column of a side question, which the owner drags between `least` and `most`. */
export const QUESTION = { least: 308, usual: 348, most: 528 };
/** What a side question leaves of the conversation, of the side panel, and of a review in the whole window. */
const TALK = 440;
const PANEL = 380;
const REVIEW = 480;
/** In a window this narrow the side panel is not shown. */
const NO_PANEL = 900;

export interface Room {
  /** In a column of its own, or over the side panel or the conversation where there is no room for one. */
  is: "beside" | "over";
  /** How wide its column is. */
  width: number;
  /** Whether the sidebar steps aside for it. */
  tucks: boolean;
}

/** Where a side question goes in a window that is `window` wide. */
export function roomFor(it: {
  window: number; hasPanel: boolean; isWide: boolean; hasSide: boolean;
  /** How wide the sidebar is while it is there. */
  side: number;
  /** The owner showed the sidebar while the question was open, so it stays. */
  keepsSide: boolean;
  /** How wide the owner made the column. */
  chosen: number | null;
}): Room {
  const wanted = it.chosen ?? QUESTION.usual;
  // A column that was made wide gives way before anything else does.
  const least = Math.min(wanted, QUESTION.usual);
  const free = it.window - (!hasRoomForPanel(it.window) || !it.hasPanel ? TALK : it.isWide ? REVIEW : TALK + PANEL);
  const besideSide = free - (it.hasSide ? it.side : 0);
  if (besideSide >= least) return { is: "beside", width: Math.min(wanted, besideSide), tucks: false };
  if (!it.keepsSide && free >= least) return { is: "beside", width: Math.min(wanted, free), tucks: true };
  return { is: "over", width: wanted, tucks: false };
}

export const hasRoomForPanel = (window: number) => window > NO_PANEL;

/** The most that the sidebar has in a window that is `window` wide. The usual width it has in any. */
export const sideMost = (window: number, hasPanel: boolean) =>
  Math.min(SIDEBAR.most, Math.max(SIDEBAR.usual, window - LEFT.talk - (hasPanel && hasRoomForPanel(window) ? LEFT.panel : 0)));
export const sideFor = (window: number, hasPanel: boolean, chosen: number | null) =>
  Math.min(sideMost(window, hasPanel), Math.max(SIDEBAR.least, chosen ?? SIDEBAR.usual));

/** How wide the side panel is beside the column, as a length in CSS, where `--sw` is the width of the sidebar. */
export const panelBeside = (chosen: number, hasSide: boolean, question: number) =>
  `min(${chosen}px, max(${PANEL}px, 100vw - ${hasSide ? "var(--sw)" : "0px"} - ${TALK + question}px))`;
/** The most that the owner can make the panel beside the column. */
export const panelMost = (window: number, side: number, question: number) => Math.max(PANEL, window - side - TALK - question);
