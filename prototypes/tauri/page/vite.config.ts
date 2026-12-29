import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const here = (path: string) => fileURLToPath(new URL(path, import.meta.url));

export default defineConfig({
  plugins: [
    react(),
    {
      // The highlighter that the native app has too. It is a plain script, so it exports nothing.
      name: "highlighter",
      transform: (code, id) =>
        id.endsWith("Highlight/highlight.js") ? { code: `const exports = undefined, module = undefined;\n${code}\nexport default hljs;`, map: null } : null,
    },
  ],
  resolve: {
    alias: {
      highlighter: here("../../../app/Kit/Sources/ServoUI/Highlight/highlight.js"),
      "servo-protocol": here("../../../clients/typescript/servo-protocol.ts"),
    },
  },
  server: { fs: { allow: [here("../../..")] }, port: 5199, strictPort: true },
  build: { target: "safari26", assetsInlineLimit: 0, chunkSizeWarningLimit: 2000 },
  test: { include: ["test/*.test.ts"] },
} as never);
