import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const here = (path: string) => fileURLToPath(new URL(path, import.meta.url));

export default defineConfig({
  plugins: [
    react(),
    {
      // Each of its letters comes in three forms, and WebKit needs only the first.
      name: "formula-letters",
      enforce: "pre",
      transform: (code, id) => (/katex[\\/]dist[\\/]katex(?:\.min)?\.css/.test(id) ? { code: code.replace(/,\s*url\([^)]*\.(?:woff|ttf)\)\s*format\([^)]*\)/g, ""), map: null } : null),
    },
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
  test: { include: ["test/*.test.ts"], globalSetup: "test/program.ts", setupFiles: "test/mac.ts" },
} as never);
