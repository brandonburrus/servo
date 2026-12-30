import { expect, test } from "vitest";
import { FindInFile } from "../src/model/find-in-file";

test("goes round through what the view found, and keeps its text when it is opened again", () => {
  const it = new FindInFile();
  it.open("limit");
  expect([it.isOpen, it.pattern?.source, it.goes]).toEqual([true, "limit", 1]);
  it.go(1);
  expect(it.goes).toBe(1);
  it.tells(3, 1);
  it.go(1);
  it.go(1);
  expect([it.now, it.goes]).toEqual([0, 3]);
  it.go(-1);
  expect(it.now).toBe(2);
  let heard = 0;
  it.subscribe(() => (heard += 1));
  it.tells(3, 2);
  expect(heard).toBe(0);
  it.close();
  expect([it.isOpen, it.count, it.text]).toEqual([false, 0, "limit"]);
  it.open();
  expect([it.text, it.calls]).toEqual(["limit", 2]);
  it.look(" ");
  expect([it.pattern, it.count]).toEqual([null, 0]);
});
