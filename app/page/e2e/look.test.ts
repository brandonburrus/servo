import { expect, test } from "vitest";
import { click, isLevel, open, page, tab, until } from "./screens";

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

test("no text shows through the button that goes to the end, also under the pointer", async () => {
  await open("scene=thought");
  const own = () => page.run(() => getComputedStyle(document.querySelector(".toend")!).backgroundColor);
  const middle = (css: string) => page.run((css) => {
    const { x, y, width, height } = document.querySelector(css)!.getBoundingClientRect();
    return { x: x + width / 2, y: y + height / 2 };
  }, css);
  /** WebKit says a moment after the pointer moved what is under it, and the button can still go to its place. */
  const points = (css: string) => expect.poll(async () => {
    await page.move(await middle(css));
    return page.run(() => document.querySelector(".toend")!.matches(":hover"));
  }, { timeout: 5000 });
  const grounds: string[] = [];
  for (const isLight of [false, true]) {
    await page.run((isLight) => {
      document.querySelector(".sv")!.classList.toggle("light", isLight);
      document.querySelector(".toend")!.setAttribute("data-on", "");
    }, isLight);
    await points(".fbox").toBe(false);
    grounds.push(await own());
    await points(".toend").toBe(true);
    grounds.push(await own());
  }
  expect(grounds.every((it) => /^rgb\(/.test(it)), String(grounds)).toBe(true);
  expect(new Set(grounds).size, String(grounds)).toBe(4);
});

test("the dots of what works move as far above the middle of the text beside them as below it", async () => {
  await open("scene=agents");
  const off = (row: string, text: string) => page.run((row, text) => {
    const own = [...document.querySelectorAll(row)].find((it) => it.querySelector(".spin") && it.checkVisibility({ visibilityProperty: true }))!;
    const dot = own.querySelector(".spin")!.children[0]!;
    const moves = dot.getAnimations()[0]!;
    moves.pause();
    const at = (share: number) => {
      moves.currentTime = (2 + share) * 1100 - 1200 + 1100;
      const { top, height } = dot.getBoundingClientRect();
      return top + height / 2;
    };
    const ys = Array.from({ length: 45 }, (_, n) => at(n / 44));
    const range = document.createRange();
    const words = own.querySelector(text)!;
    range.selectNodeContents(words);
    const { top, height } = range.getBoundingClientRect();
    // The middle of a capital, which is not that of the line.
    const pen = document.createElement("canvas").getContext("2d")!;
    const { fontWeight, fontSize, fontFamily } = getComputedStyle(words);
    pen.font = `${fontWeight} ${fontSize} ${fontFamily}`;
    const { fontBoundingBoxAscent: up, fontBoundingBoxDescent: down, actualBoundingBoxAscent: capital } = pen.measureText("H");
    const middle = top + (height - up - down) / 2 + up - capital / 2;
    return { travel: Math.max(...ys) - Math.min(...ys), off: (Math.max(...ys) + Math.min(...ys)) / 2 - middle };
  }, row, text);
  for (const [row, text] of [[".agents", "b"], [".side1 .row", ".ttl"], [".now", "b,span:not(.st)"]] as const) {
    const { travel, off: by } = await off(row, text);
    expect(travel, row).toBeGreaterThan(2);
    expect(Math.abs(by), `${row}: ${by}`).toBeLessThan(0.8);
  }
});

test("the chosen session stands out more than one under the pointer, and less than what is chosen elsewhere", async () => {
  await open("scene=thought");
  for (const isLight of [false, true]) {
    await page.run((isLight) => document.querySelector(".sv")!.classList.toggle("light", isLight), isLight);
    await until("no color fades", () => !document.getAnimations().some((it) => it instanceof CSSTransition));
    // How far each ground is from that of the sidebar, in its red.
    const [hover, chosen, most] = await page.run(() => {
      const app = document.querySelector(".sv")!;
      const probe = app.appendChild(document.createElement("i"));
      const of = (color: string) => {
        probe.style.backgroundColor = color;
        return Number(/[\d.]+/.exec(getComputedStyle(probe).backgroundColor)![0]);
      };
      const red = (it: Element) => Number(/[\d.]+/.exec(getComputedStyle(it).backgroundColor)![0]);
      const side = of("var(--side)");
      const [, over, , , part] = /rgba\((\d+), (\d+), (\d+), ([\d.]+)\)/.exec(getComputedStyle(Object.assign(probe, { style: "background:var(--hov)" })).backgroundColor)!;
      const far = [(Number(over) - side) * Number(part), red(document.querySelector(".side1 .row[aria-current=true]")!) - side, of("var(--on1)") - side];
      probe.remove();
      return far.map(Math.abs);
    });
    expect(chosen, `light ${isLight}`).toBeGreaterThan(hover! * 1.4);
    expect(chosen, `light ${isLight}`).toBeLessThan(most!);
  }
});

test("a card of a command has the ground of a message, a line under its title, and color only in its icon", async () => {
  await open("scene=began");
  const { message, dim, cards } = await page.run(() => ({
    message: getComputedStyle(document.querySelector(".me")!).backgroundColor,
    dim: getComputedStyle(document.querySelector(".sys:not(.good)")!).color,
    cards: [...document.querySelectorAll(".sym")].map((it) => {
      const own = getComputedStyle(it);
      const head = it.querySelector("header")!;
      return {
        ground: own.backgroundColor, edge: own.boxShadow, head: getComputedStyle(head).backgroundColor,
        line: getComputedStyle(head).borderBottomWidth, hasMore: !!head.nextElementSibling, icon: getComputedStyle(head.querySelector("svg")!).color,
      };
    }),
  }));
  expect(cards.length).toBeGreaterThan(5);
  for (const { hasMore, icon, ...it } of cards) expect(it).toEqual({ ground: message, edge: "none", head: "rgba(0, 0, 0, 0)", line: hasMore ? "1px" : "0px" });
  expect(cards.map((it) => it.icon)).not.toContain(dim);
  expect(new Set(cards.map((it) => it.icon)).size).toBeGreaterThan(5);
});

test("each kind of finished work has its own icon, and the arrow stands after the last of them", async () => {
  await open("scene=thought");
  const work = await page.run(() => [...document.querySelectorAll<HTMLElement>(".fold:not(.in1)")].map((it) => {
    const parts = [...it.querySelectorAll(".wp")];
    return {
      icons: parts.map((one) => one.querySelectorAll(".sig>svg").length), capitals: parts.every((one) => /^[A-Z]/.test(one.textContent!)),
      arrows: it.querySelectorAll(".chev").length, isLast: !!parts.at(-1)?.querySelector(".chev") || !!it.querySelector(".cmd + .chev"),
    };
  }));
  expect(work.some((it) => it.icons.length > 1)).toBe(true);
  for (const it of work) expect(it).toEqual({ icons: it.icons.map(() => 1), capitals: true, arrows: 1, isLast: true });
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

/** Say what goes on in the scene `live`, as `servo rpc` would. It runs in the page. */
const tells = (blocks: [order: number, kind: string, state: string, more: object][]) => {
  const { tell } = window as never as { tell: (method: string, params: unknown) => void };
  for (const [order, kind, state, more] of blocks)
    tell("view.block", { id: `${order}.0`, order: order * 4096, at: new Date().toISOString(), kind, state, text: "", folds: kind !== "reply", ...more });
};
/** Half a second after the first command the panel opens by itself, and a click that it meets on its way ends on another place than it began. */
const panelOpens = async () => {
  await until("the panel opens", () => !!document.querySelector(".slot.panel:not(.shut)"));
  await until("nothing slides", () => !document.getAnimations().some((it) => it.playState === "running" && it.effect?.getTiming().iterations !== Infinity));
};
const LINE = { command: "cargo bench --bench import", counts: { commands: 1 } };
const MEASURE = { ...LINE, description: "Measure the import", took_ms: 2000, output: { end: "1840 rows/s", bytes: 11, lines: 1 } };
const WHY = { markdown: "Each row is a transaction of its own.\n", took_ms: 900, counts: { thought_ms: 900 } };

test("the line for what goes on stays one line from step to step, and nothing stutters in it", async () => {
  await open("scene=live");
  await page.run(tells, [[900, "thought", "live", { markdown: "" }]] as never);
  await until("it thinks", () => document.querySelector(".now")?.textContent?.includes("Thinking") ?? false);
  await page.run(() => void Object.assign(window, { first: document.querySelector(".now") }));
  const line = () => page.run(() => {
    const it = document.querySelector<HTMLElement>(".now");
    const { first } = window as never as { first: Element };
    return { isSame: it === first, high: it?.offsetHeight, text: [...(it?.querySelectorAll(".came") ?? [])][0]?.textContent };
  });
  await page.run(tells, [[900, "thought", "live", { markdown: WHY.markdown }]] as never);
  await until("its line shows", () => document.querySelector(".now")!.textContent!.includes("transaction"));
  expect(await line()).toMatchObject({ isSame: true, high: 20 });
  // The letters of what it is for come one after the other, and are no news before all are there.
  await page.run(tells, [[900, "thought", "done", WHY], [901, "command", "live", { ...LINE, ran: "writing", description: "Mea" }]] as never);
  expect((await line()).text).not.toContain("Mea");
  await page.run(tells, [[901, "command", "live", { ...MEASURE, ran: "running" }]] as never);
  await until("the command shows", () => document.querySelector(".now .came")!.textContent!.startsWith("Measure the import"));
  expect(await line()).toMatchObject({ isSame: true, high: 20, text: "Measure the importcargo bench --bench import" });
  // It is over, and nothing else goes on yet.
  await page.run(tells, [[901, "command", "done", { ...MEASURE, ran: "ok" }]] as never);
  expect(await line()).toMatchObject({ isSame: true, high: 20 });
  await isLevel("what goes on");
  expect(await page.run(() => document.querySelectorAll(".went").length)).toBe(0);
  await page.run(tells, [[902, "reply", "live", { markdown: "It is slow." }]] as never);
  await until("the answer takes its place", () => !document.querySelector(".now"));
});

test("each step of finished work has a row, whose icon turns into its arrow while it is open", async () => {
  await open("scene=live");
  await page.run(tells, [[900, "thought", "done", WHY], [901, "command", "done", { ...MEASURE, ran: "ok" }], [902, "reply", "done", { markdown: "It is slow." }]] as never);
  await until("it folds", () => !!document.querySelector("button.fold") && !document.querySelector(".now"));
  await panelOpens();
  await click("button.fold");
  await until("its steps show", () => document.querySelectorAll(".grow.on .in1").length === 2);
  const rows = () => page.run(() => [...document.querySelectorAll<HTMLElement>(".in1")].map((it) => ({
    text: it.querySelector(".wk")!.textContent, command: it.querySelector("code")?.textContent ?? null, high: it.offsetHeight,
    icon: getComputedStyle(it.querySelector(".sig>svg")!).opacity, arrow: getComputedStyle(it.querySelector(".sig>.chev")!).opacity,
  })));
  expect(await rows()).toEqual([
    { text: "Thought for 900ms", command: null, high: 30, icon: "1", arrow: "0" },
    { text: "Measure the import", command: LINE.command, high: 30, icon: "1", arrow: "0" },
  ]);
  await isLevel("finished work, open");
  await click("button.in1", "Measure the import");
  await until("its output shows, and its arrow", () => !!document.querySelector(".in1 + .grow.on .out") && getComputedStyle(document.querySelector(".in1[aria-expanded=true] .sig>.chev")!).opacity === "1");
  expect((await rows())[1]).toMatchObject({ command: null, icon: "0", arrow: "1" });
});

test("a command that changed files says by how many lines, and opens to the diff", async () => {
  await open("scene=live");
  const edit = (call_id: string, description: string) => ({ ...MEASURE, description, call_id, ran: "ok" });
  await page.run(tells, [[900, "command", "done", edit("9", "Look around")], [901, "command", "done", edit("2", "Edit the router")], [902, "command", "done", edit("many", "Rename it")], [903, "reply", "done", { markdown: "Done." }]] as never);
  await until("the line says what changed", () => !!document.querySelector(".fold:not(.in1) .lnc"));
  await panelOpens();
  const line = () => page.run(() => [...document.querySelectorAll(".fold .wp")].map((it) => it.textContent));
  expect(await line()).toEqual(["Ran 3 commands", "Changed 3 files+50−4"]);
  await click("button.fold");
  await until("its steps show", () => document.querySelectorAll(".grow.on .in1").length === 3);
  const rows = () => page.run(() => [...document.querySelectorAll(".in1")].map((it) => [it.querySelector(".wk")!, it.querySelector(".cmd"), it.querySelector(".lnc")].map((one) => one?.textContent ?? "").join("|")));
  expect(await rows()).toEqual(["Look around|cargo bench --bench import|", "Edit the router|router.rs|+5−2", "Rename it|3 files|+45−2"]);
  await isLevel("files that changed");
  await click("button.in1", "Edit the router");
  await until("its diff shows, and the command under it", () => !!document.querySelector(".grow.on .dfb .ln.a") && [...document.querySelectorAll(".eds .in1")].length === 1);
  const box = await page.run(() => document.querySelector<HTMLElement>(".dfb")!.offsetHeight);
  expect(box).toBeGreaterThan(100);
  expect(box).toBeLessThanOrEqual(420);
  await click("button.in1", "Edit the router");
  // The next line moves up while the diff closes, and a click that it leaves halfway is none.
  await until("the diff is closed", () => document.querySelector(".grow:has(.dfb):not(.on)")?.getBoundingClientRect().height === 0);
  await click("button.in1", "Rename it");
  await until("each file has a row", () => document.querySelectorAll(".eds .fr").length === 3);
  await click(".eds button.in1", "tests/limits.rs");
  await until("it opens to its own", () => !!document.querySelector(".eds .step .grow.on .dfb .ln.a"));
  await click(".eds .fr:has([aria-expanded=true]) .tch");
  await until("the panel shows it", () => !!document.querySelector('[aria-label="The lines of tests/limits.rs"]'));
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
    return { border: borderLeftWidth, ground: backgroundColor, name: it.querySelector("legend")!.textContent, isAtTop: Math.abs(name.top - own.top) < 1, copies: getComputedStyle(it.querySelector(".cbs")!).opacity };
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

test("the projects' own icons in the sidebar and those in the conversation have a thinner line than all others", async () => {
  await open("scene=reading");
  const lines = (css: string) => page.run((css) => [...new Set([...document.querySelectorAll(css)].map((it) => getComputedStyle(it).strokeWidth))], css);
  expect(await lines(".wsh:not(.chh) .wfo .a path")).toEqual(["1.25px"]);
  expect(await lines(".wsh.chh .wfo .a path")).toEqual(["1.71px"]);
  // 1.25 points too, in a drawing of 16 that is 14 wide.
  const wide = () => page.run(() => [...new Set([...document.querySelectorAll(".sig>svg,.plm>svg")].map((it) => it.getBoundingClientRect().width))]);
  for (const [scene, css] of [["thought", ".sig>svg path"], ["notes", ".plm>svg path"]] as const) {
    await open(`scene=${scene}`);
    expect(await lines(css), scene).toEqual(["1.43px"]);
    expect(await wide(), scene).toEqual([14]);
  }
});

test("a button that is only an icon is a square with round corners, but round over a conversation, in the message field, and after the tabs of the panel", async () => {
  // How much of half its height each corner takes: 1 is a circle.
  const round = (css: string) => page.run((css) => [...document.querySelectorAll<HTMLElement>(css)].filter((it) => it.offsetHeight > 0).map((it) => {
    const { borderTopLeftRadius: corner } = getComputedStyle(it);
    return { name: it.ariaLabel ?? it.className, part: corner.endsWith("%") ? parseFloat(corner) / 50 : parseFloat(corner) / (it.offsetHeight / 2) };
  }), css);
  for (const scene of ["scene=reading&github=servo&panel", "scene=page", "scene=files", "settings=models"]) {
    await open(scene);
    for (const { name, part } of await round(".ib:not(header>.cap .ib,.rd,.tbp,.njob),.cvx,.toend")) {
      expect(part, `${scene}: ${name}`).toBeGreaterThan(0.55);
      expect(part, `${scene}: ${name}`).toBeLessThan(0.8);
    }
  }
  await open("scene=thought&canvas=page");
  await until("the tabs of the panel are there", () => !!document.querySelector(".tbp"));
  const circles = await round("header>.cap .ib,.tbp,.ib.rd,.send");
  expect(circles.length).toBeGreaterThan(3);
  expect(circles.map((it) => it.name)).toContain("Open a tab");
  for (const { name, part } of circles) expect(part, name).toBe(1);
});

test("the send button is flat, and says by its color whether a message steers or queues", async () => {
  const send = () => page.run(() => {
    const it = [...document.querySelectorAll(".fbox .send")].at(-1)!;
    const { backgroundImage, boxShadow } = getComputedStyle(it);
    return { is: ["steer", "queue", "stop", "quiet"].find((name) => it.classList.contains(name)) ?? "send", isFlat: backgroundImage === "none" && boxShadow === "none" };
  });
  const key = (type: string, metaKey: boolean) => page.run((type, metaKey) => void window.dispatchEvent(new KeyboardEvent(type, { key: "Meta", metaKey })), type, metaKey);
  await open("scene=thought");
  // A click can miss the field, since the side panel opens by itself and makes it narrower.
  const hasFocus = () => page.run(() => !!document.activeElement?.matches(".mdin"));
  await expect.poll(hasFocus).toBe(true);
  await page.type("Go on");
  await expect.poll(send).toEqual({ is: "send", isFlat: true });
  await open("scene=working");
  await expect.poll(send).toMatchObject({ is: "stop" });
  await expect.poll(hasFocus).toBe(true);
  await page.type("Go on");
  await expect.poll(send).toEqual({ is: "steer", isFlat: true });
  await key("keydown", true);
  await expect.poll(send).toEqual({ is: "queue", isFlat: true });
  await key("keyup", false);
  await expect.poll(send).toEqual({ is: "steer", isFlat: true });
});
