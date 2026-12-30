/** What a picture takes from its frame to the screen, since WebKit draws it in a process of its own, in milliseconds. */
const PAINTS_FOR = 60;

/** Once what was drawn last is on the screen. */
export const afterPaint = (then: () => void) => requestAnimationFrame(() => requestAnimationFrame(() => window.setTimeout(then, PAINTS_FOR)));
