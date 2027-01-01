/**
 * How long an answer may take before the page shows that it waits, in milliseconds. A frame later that is on the screen,
 * which makes 40 ms at most from a click or a key to something to see. `.soon` in app.css has the same.
 */
export const SOON = 20;

/** Settles once `it` has, or when it is time to show that it is waited for. */
export const soonOr = (it: Promise<unknown>): Promise<unknown> => {
  let timer: ReturnType<typeof setTimeout>;
  const late = new Promise((done) => (timer = setTimeout(done, SOON)));
  return Promise.race([it.catch(() => {}), late]).finally(() => clearTimeout(timer));
};
