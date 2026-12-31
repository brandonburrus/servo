import { longestFirst } from "../test/order.ts";
import page from "../vite.config.ts";

/** The tests that use the built page in WebKit. `npm test` leaves them out, because they need a browser. */
export default {
  ...page,
  test: {
    include: ["e2e/*.test.ts"], testTimeout: 30_000, hookTimeout: 30_000, maxWorkers: 4,
    sequence: { sequencer: longestFirst("conversation", "panel", "window", "terminal", "screens", "screens-pulls", "screens-dialogs", "mentions", "screens-browser", "question") },
  },
};
