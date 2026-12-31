import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { expect, test } from "vitest";
import { inApp } from "./app";

test("a diagram is drawn by a worker that loads only what is the app's", () =>
  inApp({ replies: [{ text: "Here:\n\n```mermaid\nflowchart LR\n  A[Field] --> B[Session]\n```" }] }, async (app) => {
    await app.send("Draw it");
    await app.box('svg[aria-label="Diagram"]');

    const asked: string[] = [];
    const other = createServer((request, response) => {
      asked.push(request.url!);
      response.writeHead(200, { "content-type": "text/javascript", "access-control-allow-origin": "*" }).end("export {};");
    });
    await new Promise<void>((done) => other.listen(0, "127.0.0.1", done));
    try {
      const loads = (address: string) =>
        app.page.run((address) => new Promise<string>((done) => {
          const worker = new Worker("/worker.js", { type: "module" });
          worker.onmessage = ({ data }) => done(data);
          worker.onerror = () => done("the worker did not start");
          worker.postMessage(address);
        }), address);
      expect(await loads("/worker.js?own")).toBe("loaded");
      expect(await loads(`http://127.0.0.1:${(other.address() as AddressInfo).port}/other.js`)).toBe("refused");
      expect(asked).toEqual([]);
    } finally {
      other.close();
    }
  }));
