import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { reader } from "../src/ui/reader";

/**
 * A window of the conversation without a browser: rows with a height, 22 points apart, in a box that scrolls.
 * It draws a frame only when told to.
 */
class Sheet {
  rows: Row[] = [];
  /** What the message field covers. */
  foot = 100;
  view = 600;
  y = 0;
  frames: FrameRequestCallback[] = [];
  fit = () => {};
  now = 0;
  room = 0;
  heard: Record<string, (event?: never) => void> = {};
  readonly column = this.element({
    height: () => this.rows.reduce((sum, it) => sum + it.height + 22, 0),
    more: { children: this.rows },
  });
  readonly box = this.element({ height: () => this.view, more: { firstElementChild: this.column } });

  constructor() {
    const sheet = this;
    const style = { set height(it: string) { sheet.room = parseFloat(it); } };
    Object.assign(this.column, { nextElementSibling: { style } });
    Object.defineProperties(this.column, { lastElementChild: { get: () => this.rows.at(-1) ?? null } });
    Object.defineProperties(this.box, {
      scrollTop: { get: () => this.top, set: (it: number) => (this.y = it) },
      scrollHeight: { get: () => this.column.offsetHeight + this.room },
      addEventListener: { value: (name: string, run: () => void) => (this.heard[name] = run) },
    });
  }

  /** The browser keeps it inside of what there is. */
  get top() {
    const most = this.column.offsetHeight + this.room - this.view;
    return (this.y = Math.max(0, Math.min(this.y, most)));
  }

  private element({ height, more }: { height: () => number; more: object }): HTMLElement {
    const it = { offsetWidth: 700, closest: () => null, getBoundingClientRect: () => ({ top: 0, bottom: height() }), ...more };
    for (const name of ["offsetHeight", "clientHeight"]) Object.defineProperty(it, name, { get: height });
    return it as unknown as HTMLElement;
  }

  add(height: number, at = this.rows.length) {
    const row = new Row(this, height);
    this.rows.splice(at, 0, row);
    return row;
  }
  remove(row: Row) {
    row.isConnected = false;
    this.rows.splice(this.rows.indexOf(row), 1);
  }
  frame() {
    this.now += 16;
    const due = this.frames;
    this.frames = [];
    for (const run of due) run(this.now);
  }
  scroll(to: number) {
    this.y = to;
    this.heard.scroll!();
  }
}

class Row {
  isConnected = true;
  constructor(readonly sheet: Sheet, public height: number) {}
  get offsetTop() {
    const { rows } = this.sheet;
    return rows.slice(0, rows.indexOf(this)).reduce((sum, it) => sum + it.height + 22, 0);
  }
  getBoundingClientRect() {
    const top = this.offsetTop - this.sheet.top;
    return { top, bottom: top + this.height };
  }
}

let sheet: Sheet;
let read: ReturnType<typeof reader>;
/** The most that any row went down in one frame. */
let fell = 0;
let stood = new Map<Row, number>();

const look = () => {
  const now = new Map(sheet.rows.map((it) => [it, it.getBoundingClientRect().top]));
  for (const [row, top] of now) fell = Math.max(fell, top - (stood.get(row) ?? top));
  stood = now;
};
/** Something changes, and `count` frames are drawn. */
const change = (run: () => void, count = 6) => {
  run();
  sheet.fit();
  look();
  for (let n = 0; n < count; n++) {
    sheet.frame();
    look();
  }
};

beforeEach(() => {
  sheet = new Sheet();
  fell = 0;
  stood = new Map();
  vi.stubGlobal("requestAnimationFrame", (run: FrameRequestCallback) => sheet.frames.push(run));
  vi.stubGlobal("cancelAnimationFrame", () => (sheet.frames = []));
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  vi.stubGlobal("performance", { now: () => sheet.now });
  vi.stubGlobal("ResizeObserver", class {
    constructor(run: () => void) { sheet.fit = run; }
    observe() {}
    disconnect() {}
  });
  for (let n = 0; n < 20; n++) sheet.add(80);
  const knob = { style: {}, toggleAttribute() {}, setAttribute() {}, removeAttribute() {}, addEventListener() {}, removeEventListener() {} };
  Object.assign(sheet.box, { removeEventListener() {} });
  read = reader(sheet.box, knob as unknown as HTMLElement, () => sheet.foot, { away: () => {}, top: () => {} });
  sheet.now += 1000;
  look();
});
afterEach(() => {
  read.stop();
  vi.unstubAllGlobals();
});

test("a card that opens never covers the last line, and its text stays when it closes", () => {
  change(() => {}, 100);
  for (const height of [140, 200, 260, 290, 300]) {
    change(() => (sheet.foot = height), 0);
    expect(under()).toBeGreaterThan(-0.5);
  }
  change(() => (sheet.foot = 100), 100);
  expect([fell < 0.01, Math.round(under())]).toEqual([true, 200]);
});

/** Where the last row ends, over what covers the end. */
const under = () => sheet.view - sheet.foot - sheet.rows.at(-1)!.getBoundingClientRect().bottom - 22;

test("nothing goes down while Servo thinks, runs commands and answers", () => {
  for (let turn = 0; turn < 5; turn++) {
    const work = sheet.add(20);
    for (let line = 0; line < 8; line++) change(() => (work.height += 26), 2);
    change(() => (work.height = 24));
    for (let n = 0; n < 6; n++) {
      const command = sheet.add(60 + 20 * (n % 3));
      change(() => {}, n % 2 ? 2 : 20);
      // It goes into the fold above it.
      change(() => sheet.remove(command), n % 3);
    }
    const card = sheet.add(180);
    change(() => (sheet.foot = 160));
    change(() => {
      sheet.remove(card);
      sheet.foot = 100;
    });
    const reply = sheet.add(26);
    for (let line = 0; line < 12; line++) change(() => (reply.height += 26), 3);
  }
  change(() => {}, 100);
  expect(fell).toBeLessThan(0.01);
  // What was said last is in view, right over the message field.
  expect(under()).toBeCloseTo(0, 0);
});

test("a command that prints more moves up what is above it, and leaves what is below", () => {
  const first = sheet.add(60);
  const second = sheet.add(60);
  change(() => {}, 100);
  const at = second.getBoundingClientRect().top;
  change(() => (first.height += 90), 100);
  expect([fell < 0.01, Math.round(second.getBoundingClientRect().top - at)]).toEqual([true, 0]);
});

test("older pages and pictures above the window move nothing, also with room left at the end", () => {
  const command = sheet.add(120);
  change(() => {}, 100);
  change(() => sheet.remove(command), 100);
  const row = sheet.rows.at(-1)!;
  const at = row.getBoundingClientRect().top;
  change(() => { for (let n = 0; n < 9; n++) sheet.add(80, 0); }, 100);
  change(() => (sheet.rows[1]!.height += 300), 100);
  expect(Math.round(row.getBoundingClientRect().top - at)).toBe(0);
});

/** A conversation whose rows come `after` the reader is there. */
const opened = (after: number) => {
  read.stop();
  sheet.rows.length = 0;
  sheet.y = 0;
  const knob = { style: {}, toggleAttribute() {}, setAttribute() {}, removeAttribute() {}, addEventListener() {}, removeEventListener() {} };
  read = reader(sheet.box, knob as unknown as HTMLElement, () => sheet.foot, { away: () => {}, top: () => {} });
  sheet.now += after;
  for (let n = 0; n < 20; n++) sheet.add(80);
  sheet.fit();
};

test("a conversation is at its end when it opens, also when its rows and pictures come late", () => {
  opened(5000);
  expect([Math.round(under()), sheet.frames.length]).toEqual([0, 0]);
  sheet.now += 500;
  sheet.rows[18]!.height += 300;
  sheet.fit();
  expect([Math.round(under()), sheet.frames.length]).toEqual([0, 0]);
});

test("a reply glides once the conversation has opened", () => {
  opened(0);
  sheet.now += 1000;
  sheet.add(200);
  sheet.fit();
  expect(under()).toBeLessThan(-200);
  change(() => {}, 100);
  expect(under()).toBeCloseTo(0, 0);
});

test("the owner can scroll up while a conversation still opens", () => {
  opened(0);
  sheet.scroll(300);
  sheet.add(200);
  sheet.fit();
  expect(sheet.top).toBe(300);
});

test("stays where the owner scrolled to", () => {
  sheet.scroll(300);
  const row = sheet.rows[5]!;
  const at = row.getBoundingClientRect().top;
  change(() => sheet.add(400), 50);
  change(() => (sheet.rows[0]!.height += 70), 50);
  expect(row.getBoundingClientRect().top).toBe(at);
  read.toEnd();
  change(() => {}, 100);
  expect(under()).toBeCloseTo(0, 0);
});

/** The wheel turns by `by`, and the page hears of the new place only `late` or not. */
const wheel = (by: number, isLate = false) => {
  sheet.heard.wheel!({ deltaY: by, target: { closest: () => null } } as never);
  sheet.y = sheet.top + by;
  if (!isLate) sheet.heard.scroll!();
};

test("a first small turn up is not pulled back while a reply comes", () => {
  change(() => {}, 100);
  const reply = sheet.rows.at(-1)!;
  let was = sheet.top;
  for (const by of [-2, -2, -3, -6, -20]) {
    wheel(by);
    change(() => (reply.height += 26), 2);
    expect(sheet.top).toBe(was + by);
    was = sheet.top;
  }
});

test("text that comes before the page hears of a scroll does not take it back", () => {
  sheet.scroll(700);
  for (let n = 0; n < 5; n++) {
    const was = sheet.top;
    wheel(-30, true);
    change(() => (sheet.rows.at(-1)!.height += 26), 1);
    expect(sheet.top).toBe(was - 30);
    sheet.heard.scroll!();
  }
});

test("follows again once the owner is back at the end", () => {
  change(() => {}, 100);
  wheel(-40);
  sheet.now += 300;
  wheel(40);
  change(() => sheet.add(200), 100);
  expect(under()).toBeCloseTo(0, 0);
});

test("back at the end right after a turn up, it follows again", () => {
  change(() => {}, 100);
  const reply = sheet.rows.at(-1)!;
  wheel(-40);
  sheet.now += 60;
  wheel(40);
  for (let n = 0; n < 10; n++) change(() => (reply.height += 26), 4);
  change(() => {}, 100);
  expect(under()).toBeCloseTo(0, 0);
});

test("what is read stays when something above it folds, also as far down as it goes", () => {
  sheet.scroll(1e6);
  const row = sheet.rows.at(-1)!;
  const at = row.getBoundingClientRect().top;
  change(() => (sheet.rows[3]!.height -= 60), 20);
  expect(row.getBoundingClientRect().top).toBe(at);
});
