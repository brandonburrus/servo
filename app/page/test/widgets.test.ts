import type * as Servo from "servo-protocol";
import { expect, test, vi } from "vitest";
import { type Ask, askOf, linesOfPage, widgetIn } from "../src/model/ask";
import { briefly } from "../src/model/manage";
import { saidOf as noticeOf } from "../src/model/notices";
import { apart, bitsOf, saidOf, Widgets } from "../src/model/widgets";

const text = (text: string, color?: Servo.WidgetColor): Servo.WidgetPiece => ({ kind: "text", text, ...(color ? { color } : {}) });
const button = (label: string): Servo.WidgetPiece => ({ kind: "button", label, does: { kind: "fill", text: label } });

test("a row that was written for a terminal has the app's icons, and room where it had spaces", () => {
  const bits = bitsOf([text("#89  "), text("✓ 11 passed", "green"), text("  "), { kind: "spinner" }, text("tests 3m  "), button("fix it")], true);
  expect(bits.map((it) => [it.icon, it.color, it.parts.map((part) => (part.is === "text" ? part.text : part.is === "button" ? part.label : ""))])).toEqual([
    [null, null, ["#89"]], ["ok", "green", ["11 passed"]], ["live", "amber", ["tests 3m"]], [null, null, ["Fix it"]],
  ]);
  expect(apart(bits).buttons.map((it) => it.label)).toEqual(["Fix it"]);
  expect(saidOf([text("free: "), text("212 GB", "dim"), text("   of 500")])).toBe("Free: 212 GB, of 500");
  // What would hide or turn around text is spelled out.
  expect(saidOf([text("a\u202eb")])).toBe("a\\u{202e}b");
});

test("lines stand in the order of the window, and a place that is not known is the usual one", () => {
  const widgets = new Widgets({ ask: vi.fn(), puts: vi.fn(), says: vi.fn(), fails: vi.fn() } as never);
  const at = (name: string, place: string) => ({ name, place, line: [[text(name)]] }) as Servo.ShownWidget;
  widgets.shows([at("a", "bottom"), at("b", "above_field"), at("c", "somewhere"), at("d", "below_field"), { name: "e", place: "bottom", entry: [text("e")] }]);
  expect(widgets.linesIn("below_field", "bottom").map((it) => it.name)).toEqual(["d", "a"]);
  expect(widgets.linesIn("above_field").map((it) => it.name)).toEqual(["b", "c"]);
  expect(widgets.entries.map((it) => it.name)).toEqual(["e"]);
});

test("a page is read once for each version, and the older one stands until then", async () => {
  const pages: ((it: Servo.WidgetPage) => void)[] = [];
  const ask = vi.fn(() => new Promise<Servo.WidgetPage>((done) => pages.push(done)));
  const widgets = new Widgets({ ask, puts: vi.fn(), says: vi.fn(), fails: vi.fn() } as never);
  const shows = (version: number) => widgets.shows([{ name: "ci", place: "top", page: { title: "Checks", command: "ci", version } }]);
  shows(1);
  widgets.read("ci");
  widgets.read("ci");
  expect(ask).toHaveBeenCalledTimes(1);
  pages[0]!({ summary: "one", rows: [] });
  await vi.waitFor(() => expect(widgets.shown("ci")?.page?.summary).toBe("one"));
  shows(2);
  widgets.read("ci");
  expect([ask.mock.calls.length, widgets.shown("ci")?.page?.summary]).toEqual([2, "one"]);
  pages[1]!({ summary: "two", rows: [] });
  await vi.waitFor(() => expect(widgets.shown("ci")?.page?.summary).toBe("two"));
  expect(widgets.openedBy("ci")).toBe("ci");
  widgets.shows([]);
  expect(widgets.shown("ci")).toBeNull();
});

test("a button puts words in the message field, or asks its widget, and says what went wrong", async () => {
  const around = { ask: vi.fn(async () => ({ text: "skipped", fill: "Why?" })), puts: vi.fn(), says: vi.fn(), fails: vi.fn() };
  const widgets = new Widgets(around as never);
  widgets.press("ci", { kind: "fill", text: "Fix it" });
  expect([around.puts.mock.calls, around.ask.mock.calls]).toEqual([[["Fix it"]], []]);
  widgets.press("ci", { kind: "press", id: "skip" });
  await vi.waitFor(() => expect(around.says).toHaveBeenCalledWith("Skipped"));
  expect(around.ask).toHaveBeenCalledWith("widget.press", { widget: "ci", id: "skip" });
  expect(around.puts).toHaveBeenLastCalledWith("Why?");
  around.ask.mockRejectedValueOnce(new Error("it failed"));
  widgets.press("ci", { kind: "press", id: "skip" });
  await vi.waitFor(() => expect(around.fails).toHaveBeenCalledTimes(1));
  widgets.press("ci", { kind: "dance" } as never);
  expect(around.fails).toHaveBeenCalledTimes(2);
});

const CHOICES = ["Turn it on", "Turn it on without your messages", "Look at the program", "No"];
const asked = (more: object = {}): Ask => askOf({
  id: "1.0", order: 1, kind: "question", state: "live", question_id: "q", question: "Turn on staging?", title: "Turn on staging?", choices: CHOICES,
  lines: [{ type: "row", widget: "staging", row: [text("Up")] }, { type: "field", name: "Reaches", value: "status.example.com", warns: true }], ...more,
} as never, () => undefined)!;

test("whether a widget may be on has its answers as buttons, and what gives the most is last", () => {
  const ask = asked();
  expect(ask.bar).toEqual({ no: "No", look: "Look at the program", yes: ["Turn it on without your messages", "Turn it on"] });
  expect([widgetIn(ask), ask.lines?.length]).toEqual(["staging", 2]);
  // With an answer that is not known, all are listed as those of any question.
  expect(asked({ choices: [...CHOICES, "Turn on all"] }).bar).toBeUndefined();
});

test("a widget can't be turned on by who was not shown all of what it does", () => {
  const unknown = asked({ lines: [{ type: "hologram" }] });
  expect([unknown.bar, unknown.lines, unknown.question?.choices]).toEqual([undefined, undefined, ["No"]]);
  expect(asked({ lines: [{ type: "row", row: [{ kind: "unknown" }] }] }).question?.choices).toEqual(["No"]);
  expect(linesOfPage({ lines: [{ type: "hologram" }], sections: [] } as never)).toBeNull();
  // The sidebar and a notice have no room for it.
  const short = asked({ choices: ["Turn it on", "No"] });
  expect(briefly(short)).toBeNull();
  const said = noticeOf({ title: "Work", running: { state: "needs_you", surfaces: 0, attended: false, since: "", line: null } as never }, { at: "1", kind: "needs_you", line: "Needs you: question" } as never, short, true);
  expect(said.acts.map((it) => it.name)).not.toContain("Turn it on");
});
