import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { CHROMIUM, daysOld, isOld } from "../src/model/browser/age";
import chromium from "../src/model/browser/chromium.json";

it("is the age of the Chromium that the shell is built with", () => {
  const { crate, major } = chromium;
  const [, used] = /^cef = \{ version = "=([^"]+)"/m.exec(readFileSync("../shell/Cargo.toml", "utf8"))!;
  expect(crate, "a new `cef` also needs its version and the day it was released in src/model/browser/chromium.json").toBe(used);
  expect(crate.split(".")[0]).toBe(String(major));
});

it("is shown from two weeks on", () => {
  const after = (days: number) => CHROMIUM.from.getTime() + days * 86_400_000;
  expect([0, 13, 14, 26].map((it) => [daysOld(after(it)), isOld(after(it))])).toEqual([[0, false], [13, false], [14, true], [26, true]]);
  expect(daysOld(after(-1))).toBe(0);
});
