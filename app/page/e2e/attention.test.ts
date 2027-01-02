import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { inApp } from "./app";

/** A change to a memory that Servo keeps until the owner approves it. */
const memory = (home: string, name: string) => {
  const waiting = join(home, ".servo/plugins/memory/everywhere/waiting");
  mkdirSync(waiting, { recursive: true });
  writeFileSync(join(waiting, `${name}.json`), JSON.stringify({ file: "---\nabout: A fact\n---\nIt is so.\n", by: "model", at: 1 }));
};

test("memories that wait stand over the field after a turn, until they are put away or there are more", () =>
  inApp({ replies: [{ text: "First." }, { text: "Second." }, { text: "Third." }] }, async (app) => {
    memory(app.world.home, "a");
    await app.send("One");
    await app.says("First.");
    await app.box(".pills .atl-l", "1 memory to approve");
    await app.click(".atl-x");
    await app.gone(".atl-l");
    await app.send("Two");
    await app.says("Second.");
    await app.frames(10);
    expect(await app.isThere(".atl-l")).toBe(false);
    memory(app.world.home, "b");
    await app.send("Three");
    await app.says("Third.");
    await app.box(".atl-l", "2 memories to approve");
    await app.click(".atl-a", "Review");
    await app.box('[aria-label="Memory"] .ph', "To approve");
  }));

test("the answer of a side question that was closed is told over the field", () =>
  inApp({ replies: [{ text: "First." }, { text: "Because.", pause: 2 }] }, async (app) => {
    await app.send("One");
    await app.says("First.");
    // It is closed before Servo says that it began, and stays so.
    app.shell.slow = 1000;
    await app.send("/btw why?");
    await app.click('aside[aria-label="Side question"] [data-hide]');
    await app.click(".atl-l .atl-a", "Show");
    await app.box('aside[aria-label="Side question"]', "");
    await app.gone(".atl-l");
  }));
