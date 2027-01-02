import react from "@vitejs/plugin-react";
import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const here = (path: string) => fileURLToPath(new URL(path, import.meta.url));

const PDFJS = here("node_modules/pdfjs-dist/");
/** What a PDF may name without having it in itself, by the address that `model/pdf.ts` asks for. */
const forPdfs = () => [
  ...readdirSync(`${PDFJS}cmaps`).map((it) => [`pdf/cmaps/${it}`, `cmaps/${it}`]),
  ...readdirSync(`${PDFJS}standard_fonts`).map((it) => [`pdf/fonts/${it}`, `standard_fonts/${it}`]),
  // Pictures in rare formats are read without WebAssembly, which the policy of a worker doesn't have.
  ...readdirSync(`${PDFJS}wasm`).filter((it) => /nowasm|JBIG2|OPENJPEG/.test(it)).map((it) => [`pdf/pictures/${it}`, `wasm/${it}`]),
  ["LICENSE-pdfjs", "LICENSE"],
] as [address: string, file: string][];

export default defineConfig({
  worker: { format: "es" },
  plugins: [
    react(),
    {
      name: "for-pdfs",
      generateBundle() {
        for (const [fileName, file] of forPdfs()) this.emitFile({ type: "asset", fileName, source: readFileSync(PDFJS + file) });
      },
      configureServer(server) {
        const all = new Map(forPdfs());
        server.middlewares.use((asked, answer, next) => {
          const file = all.get((asked.url ?? "").slice(1).replace(/\?.*$/, ""));
          if (!file) return next();
          if (file.endsWith(".js")) answer.setHeader("content-type", "text/javascript");
          answer.end(readFileSync(PDFJS + file));
        });
      },
    },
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
