import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { join } from "node:path";
import { expect, test } from "vitest";
import { type App, inApp, look } from "./app";

/** Files of many kinds with a real Servo, which hands them out in parts. */

const sample = (name: string) => readFileSync(new URL(`../src/host/samples/${name}`, import.meta.url));
const shown = (app: App, what: string, css: string, text?: string) => app.until(what, look, css, text ?? null, false);
/** A text that is there, also where a line breaks inside it. */
const says = (app: App, text: string) => app.until(`"${text}" is there`, (text) => document.querySelector("aside")!.textContent!.includes(text), text);

test("a PDF, sound, video, a database, and an archive open from the disk", { timeout: 60_000 }, () =>
  inApp({
    files: {
      "limits.pdf": sample("limits.pdf"), "ready.mp3": sample("ready.mp3"), "demo.webm": sample("demo.webm"), "dev.db": sample("dev.db"), "export.zip": sample("export.zip"),
      // More than a hundred times as large as it says, and nothing in it is an archive.
      "bomb.tar.gz": gzipSync(Buffer.alloc(40_000_000)), "logo.svg": sample("logo.svg"), "model.onnx": new Uint8Array(5000), "locked.pdf": readFileSync(new URL("../test/files/locked.pdf", import.meta.url)), "broken.pdf": "%PDF-1.7\nnothing else",
    },
  }, async (app) => {
    app.shell.menu("files");
    await app.click(".nd", "limits.pdf");
    await shown(app, "a page is drawn", ".vwpg canvas");
    // Its words lie over the page, for somebody who selects them.
    await app.until("its words are there", () => document.querySelector(".textLayer")?.textContent?.includes("Rate limits"));
    await app.until("something is drawn in a font that the file doesn't have", () => {
      const canvas = document.querySelector<HTMLCanvasElement>(".vwpg canvas")!;
      const dots = canvas.getContext("2d")!.getImageData(0, 0, canvas.width, canvas.height).data;
      return dots.some((it, n) => n % 4 === 0 && it < 60);
    });
    await app.click(".nd", "broken.pdf");
    await says(app, "This PDF is damaged, or can’t be read.");
    await app.click(".nd", "locked.pdf");
    for (const [password, answer] of [["wrong", "That password is not right."], ["open", "How it counts"]] as const) {
      await app.click("#pdf-password");
      await app.page.type(password);
      await app.page.press("Enter");
      await says(app, answer);
    }
    await app.click(".nd", "ready.mp3");
    await app.until("how long it is", () => /0:0\d of 0:0[1-9]/.test(document.querySelector("aside")!.textContent!));
    await app.click(".nd", "demo.webm");
    await app.until("a frame of it is there", () => (document.querySelector("video")?.videoWidth ?? 0) > 0);
    await app.click(".nd", "dev.db");
    await shown(app, "its rows", ".vwb td");
    await app.click(".nd", "export.zip");
    await says(app, "6 files");
    await app.click(".nd", "bomb.tar.gz");
    await app.until("it is answered without an end", () => !document.querySelector("aside .sk") && !document.querySelector(".vwz2")?.textContent?.includes("invoices"));
    await app.click(".nd", "logo.svg");
    await shown(app, "the drawing", ".vw img");
    await app.click(".nd", "model.onnx");
    await says(app, "ONNX file");
  }));

test("a picture that a command changed shows before and after", { timeout: 60_000 }, () =>
  inApp({ files: { "a.png": sample("dashboard-before.png"), "b.txt": "one\n", "deploy.env": "API_KEY=sk_test_first_value\n" }, replies: [{ text: "Hello." }] }, async (app) => {
    const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@b.c", ...args], { cwd: app.world.project, stdio: "ignore" });
    git("init");
    git("add", ".");
    git("commit", "-m", "first");
    await app.send("Hi");
    await app.click(".ask button", "Trust this folder");
    await app.says("Hello.");
    await app.turnIsKept();
    writeFileSync(join(app.world.project, "a.png"), sample("dashboard.png"));
    writeFileSync(join(app.world.project, "deploy.env"), "API_KEY=sk_test_other_value\n");
    app.shell.menu("changes");
    await app.click(".nd", "a.png");
    await shown(app, "the state from before", 'aside img[alt="Before"]');
    const sizes = await app.page.run(() => [...document.querySelectorAll<HTMLImageElement>("aside .vw img")].map((it) => it.naturalWidth));
    expect(sizes).toEqual([1280, 1280]);
    await app.click(".nd", "deploy.env");
    await says(app, "API_KEY=");
    expect(await app.page.run(() => document.body.innerText.includes("sk_test"))).toBe(false);
  }));

test("a file that is written again shows as it is now, and a search finds in it", { timeout: 60_000 }, () =>
  inApp({ files: { "a.pdf": sample("limits.pdf"), "b.ipynb": sample("latency.ipynb"), "c.csv": "key,plan\na,Free\nb,Team\n" } }, async (app) => {
    app.shell.menu("files");
    await app.click(".nd", "a.pdf");
    await says(app, "of 4");
    await shown(app, "a page is drawn", ".vwpg canvas");
    writeFileSync(join(app.world.project, "a.pdf"), readFileSync(new URL("../test/files/one-page.pdf", import.meta.url)));
    await says(app, "of 1");
    await shown(app, "its page is drawn", ".vwpg canvas");
    await app.click(".nd", "b.ipynb");
    await says(app, "How slow are the");
    await app.hover(".vwnb");
    app.shell.menu("find");
    await app.box(".findf input");
    await app.page.type("groupby");
    await says(app, "1 of 1");
    await app.page.press("Escape");
    await app.click(".nd", "c.csv");
    await shown(app, "a row", ".vwb td", "Team");
    await app.hover(".vwb td");
    app.shell.menu("find");
    await app.page.type("Free");
    await app.gone(".vwb td", "Team");
  }));
