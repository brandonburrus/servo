import { readFileSync, readdirSync } from "node:fs";
import { expect, test } from "vitest";
import ui from "../src/design/ui.json";
import { iconOf, isPlaced } from "../src/model/commands";

const read = (path: string) => readFileSync(new URL(`../../${path}`, import.meta.url), "utf8");
const found = (text: string, by: RegExp) => [...new Set([...text.matchAll(by)].map((it) => it[1]!))].sort();

/** The shell refuses a command without a permission, and the page doesn't hear of it where it waits for no answer. */
test("the page may use each command that the shell has", () => {
  const handled = found(read("shell/src/main.rs").split("generate_handler![")[1]!.split("])")[0]!, /\w+::(\w+),/g);
  const named = found(read("shell/build.rs"), /^\s+"(\w+)",$/gm);
  const allowed = found(readdirSync(new URL("../../shell/capabilities/", import.meta.url)).map((it) => read(`shell/capabilities/${it}`)).join("").replaceAll("-", "_"), /"allow_(\w+)"/g);
  const used = found(read("page/src/host/tauri.ts"), /(?:invoke(?:<[^(]*>)?|drives)\(\s*"(\w+)"/g);
  expect(handled.length).toBeGreaterThan(20);
  expect(named).toEqual(handled);
  expect(allowed).toEqual(handled);
  expect(handled).toEqual(expect.arrayContaining(used));
  expect(used).toContain("drawn");
});

/** The docs have a page for each command. */
test("every command of Servo's has an icon and a place in the list", () => {
  const all = readdirSync(new URL("../../../docs/content/latest/reference/slash-commands/", import.meta.url)).map((it) => it.replace(/\.mdx$/, ""));
  expect(all.length).toBeGreaterThan(30);
  expect(all.filter((it) => !isPlaced(it))).toEqual([]);
  expect(all.filter((it) => iconOf(it)?.path === ui.slash)).toEqual([]);
});
