import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import { longestFirst } from "./test/order.ts";

const here = (path: string) => fileURLToPath(new URL(path, import.meta.url));

export default defineConfig({
  plugins: [
    react(),
    {
      // highlight.js as its makers bundle it: a plain script, so it exports nothing.
      name: "highlighter",
      transform: (code, id) =>
        id.endsWith("design/highlight.js") ? { code: `const exports = undefined, module = undefined;\n${code}\nexport default hljs;`, map: null } : null,
    },
  ],
  resolve: {
    alias: {
      highlighter: here("src/design/highlight.js"),
      "servo-protocol": here("src/servo-protocol.ts"),
    },
  },
  server: { port: 5199, strictPort: true },
  build: { target: "safari26", assetsInlineLimit: 0, chunkSizeWarningLimit: 2000 },
  test: {
    include: ["test/*.test.ts"],
    // Most of them wait for a `servo` or a Chromium, so a machine with four processors can do more of them at once than its default of three.
    maxWorkers: 5,
    sequence: { sequencer: longestFirst("sessions", "notices", "browser", "manage", "slash", "changes", "agents", "files") },
  },
} as never);
