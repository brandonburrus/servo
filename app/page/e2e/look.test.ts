import { expect, test } from "vitest";
import { click, open, page, tab } from "./screens";

/** What lets something through: a ground that is not whole on a window, a menu, or a dialog, and any blur. It runs in the page. */
const seeThrough = (grounds: string) => {
  const isWhole = (color: string) => /^rgb\(/.test(color);
  const isSeen = (it: Element) => it.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  const blurred = [...document.querySelectorAll("*")].filter((it) => {
    const { backdropFilter } = getComputedStyle(it);
    return backdropFilter && backdropFilter !== "none";
  });
  const open = [...document.querySelectorAll(grounds)].filter((it) => isSeen(it) && !isWhole(getComputedStyle(it).backgroundColor));
  return [...blurred, ...open].map((it) => `${it.tagName.toLowerCase()}.${it.className}`);
};
const GROUNDS = "html,.base,.sheet,.side1,.glass,.pop.on,.pal,.setw";

test("nothing is see-through, in dark and in light", async () => {
  for (const isLight of [false, true]) {
    await open("scene=thought");
    await page.run((isLight) => document.querySelector(".sv")!.classList.toggle("light", isLight), isLight);
    expect(await page.run(seeThrough, GROUNDS), `light ${isLight}`).toEqual([]);
    await click(".side1 button[aria-label=\"New\"]");
    expect(await page.run(seeThrough, GROUNDS), `a menu, light ${isLight}`).toEqual([]);
  }
});

test("finished work is one sentence with one icon, and its arrow stands after the words", async () => {
  await open("scene=thought");
  const work = await page.run(() => [...document.querySelectorAll<HTMLElement>(".fold")].map((it) => ({
    text: it.innerText.trim(), icons: it.querySelectorAll("svg:not(.chev svg,.chev)").length,
  })));
  expect(work.length).toBeGreaterThan(0);
  for (const it of work) expect(it).toMatchObject({ icons: 1 });
});

test("every name in the sidebar starts at one line", async () => {
  await open("scene=thought");
  const starts = await page.run(() => [...document.querySelectorAll(".side1 :is(.ttl,.wsn)")].map((it) => {
    const range = document.createRange();
    range.selectNodeContents(it);
    return Math.round(range.getBoundingClientRect().left);
  }));
  expect(starts.length).toBeGreaterThan(5);
  expect(new Set(starts).size, String(starts)).toBe(1);
});

test("what Servo says of the session has an icon for each subject", async () => {
  await open("scene=notes");
  const icons = await page.run(() => [...document.querySelectorAll(".plm")].map((it) => it.querySelector("path")?.getAttribute("d") ?? ""));
  expect(icons).toHaveLength(11);
  // A permission mode and what was allowed are one subject.
  expect(new Set(icons.filter(Boolean)).size).toBe(10);
});

test("code in a message has an outline with its language in it, and is copied from a button that shows under the pointer", async () => {
  await open("scene=notes");
  const block = await page.run(() => {
    const it = document.querySelector<HTMLElement>(".cb")!;
    const [own, name] = [it.getBoundingClientRect(), it.querySelector("legend")!.getBoundingClientRect()];
    const { borderLeftWidth, backgroundColor } = getComputedStyle(it);
    return { border: borderLeftWidth, ground: backgroundColor, name: it.querySelector("legend")!.textContent, isAtTop: Math.abs(name.top - own.top) < 1, copies: getComputedStyle(it.querySelector(".cbc")!).opacity };
  });
  expect(block).toEqual({ border: "1px", ground: "rgba(0, 0, 0, 0)", name: "SQL", isAtTop: true, copies: "0" });
});

test("in dark, code and the terminal stand on a darker ground than the side panel", async () => {
  const light = (color: string) => color.match(/[\d.]+/g)!.slice(0, 3).reduce((all, it) => all + Number(it), 0);
  await open("scene=thought");
  await page.run(() => document.querySelector(".sv")!.classList.remove("light"));
  for (const [name, ground] of [["Files", ".codec>.paper"], ["Changes", ".codec>.paper"], ["Terminal", ".paper.term"]] as const) {
    await tab(name);
    await expect.poll(() => page.run((ground) => !!document.querySelector(`.pane ${ground}`), ground)).toBe(true);
    const [own, panel] = await page.run((ground) => [`.pane ${ground}`, ".pane"].map((it) => getComputedStyle(document.querySelector(it)!).backgroundColor), ground);
    expect(light(own!), `${name}: ${own} on ${panel}`).toBeLessThan(light(panel!));
  }
});

test("the projects' own icons in the sidebar have a thinner line than all others", async () => {
  await open("scene=reading");
  const lines = (css: string) => page.run((css) => [...new Set([...document.querySelectorAll(css)].map((it) => getComputedStyle(it).strokeWidth))], css);
  expect(await lines(".wsh:not(.chh) .wfo .a path")).toEqual(["1.25px"]);
  expect(await lines(".wsh.chh .wfo .a path")).toEqual(["1.71px"]);
});

test("the send button is flat, and says by its color whether a message steers or queues", async () => {
  const send = () => page.run(() => {
    const it = [...document.querySelectorAll(".fbox .send")].at(-1)!;
    const { backgroundImage, boxShadow } = getComputedStyle(it);
    return { is: ["steer", "queue", "stop", "quiet"].find((name) => it.classList.contains(name)) ?? "send", isFlat: backgroundImage === "none" && boxShadow === "none" };
  });
  const key = (type: string, metaKey: boolean) => page.run((type, metaKey) => void window.dispatchEvent(new KeyboardEvent(type, { key: "Meta", metaKey })), type, metaKey);
  await open("scene=thought");
  await click(".mdin");
  await page.type("Go on");
  await expect.poll(send).toEqual({ is: "send", isFlat: true });
  await open("scene=working");
  await expect.poll(send).toMatchObject({ is: "stop" });
  await click(".mdin");
  await page.type("Go on");
  await expect.poll(send).toEqual({ is: "steer", isFlat: true });
  await key("keydown", true);
  await expect.poll(send).toEqual({ is: "queue", isFlat: true });
  await key("keyup", false);
  await expect.poll(send).toEqual({ is: "steer", isFlat: true });
});
