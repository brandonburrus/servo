import page from "../vite.config.ts";

/** The tests that use the built page in WebKit. `npm test` leaves them out, because they need a browser. */
export default {
  ...page,
  test: { include: ["e2e/*.test.ts"], globalSetup: "test/program.ts", setupFiles: "test/mac.ts", testTimeout: 30_000, hookTimeout: 30_000, maxWorkers: 4 },
};
