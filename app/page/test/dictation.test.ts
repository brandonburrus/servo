import { EditorState } from "@codemirror/state";
import { beforeEach, expect, test, vi } from "vitest";
import { Dictation, type Hearer } from "../src/model/dictation";
import type { Host } from "../src/model/host";
import { Problem, type Server } from "../src/model/server";
import { begins, ends, isOver, moves, says, spoken } from "../src/ui/spoken";

type Asked = { method: string; answer: (it: unknown) => void };
let asked: Asked[];
let heard: string[];
let toasts: string[];
let preferred: object[];
let opened: number;
let it: Dictation;
let isGone: boolean;
const field: Hearer = {
  begins: () => void heard.push("begins"),
  says: (settled, pending) => {
    heard.push(`${settled}[${pending}]`);
    return !isGone;
  },
  ends: (keeps) => void heard.push(keeps ? "keeps" : "takes back"),
  tells: (problem, settings) => {
    heard.push(`! ${problem.message}`);
    settings?.();
  },
};
const calls = () => asked.map((it) => it.method);
/** Answer the oldest call of this method. */
function answers(method: string, answer: unknown = {}) {
  const at = asked.findIndex((it) => it.method === method);
  expect(at, method).not.toBe(-1);
  asked.splice(at, 1)[0]!.answer(answer);
}
const text = (settled: string, pending = "") => it.told("voice.text", { settled, pending });

beforeEach(() => {
  [asked, heard, toasts, preferred, opened, isGone] = [[], [], [], [], 0, false];
  const server = { call: (method: string, _: object, answer: (it: unknown) => void) => void asked.push({ method, answer }) } as unknown as Server;
  const host = { prefer: async (change: object) => void preferred.push(change), microphoneSettings: () => void (opened += 1) } as unknown as Host;
  it = new Dictation(server, host, (text) => void toasts.push(text));
});
function ready(holds = false) {
  it.isKnown = true;
  it.read();
  answers("voice.status", { state: "ready", ...(holds ? { holds } : {}) });
}

test("writes what is said, and the last words after the microphone is off", () => {
  ready();
  it.press(field);
  expect(it.phase).toBe("starts");
  answers("voice.start");
  expect(it.phase).toBe("listens");
  text("Look at", " it");
  it.press(field);
  expect(it.phase).toBe("settles");
  text(" it.");
  answers("voice.stop");
  it.told("voice.ended", {});
  expect(it.phase).toBe("off");
  expect(heard).toEqual(["begins", "Look at[ it]", " it.[]", "keeps"]);
});

test("stops a recording that was not on yet, once it is", () => {
  ready();
  it.press(field);
  it.press(field);
  expect(calls()).toEqual(["voice.start"]);
  answers("voice.start");
  expect(calls()).toEqual(["voice.stop"]);
});

test("takes back a recording, and hears nothing more of it in the next", () => {
  ready();
  it.press(field);
  answers("voice.start");
  text("Old");
  it.cancel();
  expect(calls()).toEqual(["voice.cancel"]);
  it.press(field);
  text("Old words");
  expect(calls()).toEqual(["voice.cancel"]);
  it.told("voice.ended", {});
  expect(calls()).toEqual(["voice.cancel", "voice.start"]);
  answers("voice.start");
  text("New");
  expect(heard).toEqual(["begins", "Old[]", "takes back", "begins", "New[]"]);
});

test("hears nothing where its place is gone", () => {
  ready();
  it.press(field);
  answers("voice.start");
  isGone = true;
  text("Words");
  expect(it.phase).toBe("off");
  expect(calls()).toEqual(["voice.cancel"]);
});

test("says why the microphone did not go on", () => {
  ready();
  it.press(field);
  answers("voice.start", new Problem("No microphone", ""));
  answers("voice.status", { state: "ready" });
  expect(it.phase).toBe("off");
  expect(heard).toEqual(["begins", "keeps", "! No microphone"]);
});

test("offers the download again where the files are gone", () => {
  ready();
  it.press(field);
  answers("voice.start", new Problem("Not installed", ""));
  answers("voice.status", { state: "not_installed", files: [] });
  expect(it.asks).toMatchObject({ is: "files" });
  expect(heard).toEqual(["begins", "keeps"]);
});

test("tries again where another Servo had it", () => {
  it.isKnown = true;
  it.read();
  answers("voice.status", { state: "in_use" });
  it.press(field);
  expect(calls()).toEqual(["voice.start"]);
});

test("a start that failed leaves nothing for the next one", () => {
  ready();
  it.press(field);
  it.press(field);
  answers("voice.start", new Problem("In use", ""));
  answers("voice.status", { state: "ready" });
  it.press(field);
  answers("voice.start");
  expect([it.phase, calls()]).toEqual(["listens", []]);
  it.cancel();
  it.told("voice.ended", {});
  asked = [];
  // Taken back and begun again before Servo answers.
  it.press(field);
  it.cancel();
  it.press(field);
  answers("voice.start", new Problem("In use", ""));
  answers("voice.status", { state: "ready" });
  expect(it.phase).toBe("off");
  it.press(field);
  answers("voice.start");
  heard = [];
  text("Words");
  expect([calls(), heard]).toEqual([[], ["Words[]"]]);
});

test("stops, and can be seen, when dictation is turned off meanwhile", () => {
  ready();
  it.press(field);
  answers("voice.start");
  it.read();
  answers("voice.status", { state: "off" });
  expect([it.isThere, it.phase, calls()]).toEqual([true, "settles", ["voice.stop"]]);
  it.told("voice.ended", {});
  expect(it.isThere).toBe(false);
});

test("the note comes first and a button is held, also after another Servo had it", () => {
  it.read();
  answers("voice.status", { state: "in_use", holds: true });
  it.press(field, true);
  expect([it.asks, calls()]).toEqual([{ is: "ready" }, []]);
  it.close();
  it.isKnown = true;
  const now = vi.spyOn(performance, "now").mockReturnValue(1000);
  try {
    it.press(field, true);
    answers("voice.start");
    now.mockReturnValue(2000);
    it.release();
    expect(calls()).toEqual(["voice.stop"]);
  } finally {
    now.mockRestore();
  }
});

test("lasts as long as it is held, and a short press records nothing", () => {
  const now = vi.spyOn(performance, "now").mockReturnValue(1000);
  try {
    ready(true);
    it.press(field, true);
    answers("voice.start");
    now.mockReturnValue(1200);
    it.release();
    expect(heard).toEqual(["begins", "takes back", "! Hold it to record"]);
    it.told("voice.ended", {});
    asked = [];
    it.press(field, true);
    answers("voice.start");
    now.mockReturnValue(2000);
    it.release();
    expect(calls()).toEqual(["voice.stop"]);
  } finally {
    now.mockRestore();
  }
});

test("letting go does nothing where a click turns it on", () => {
  ready();
  it.press(field, true);
  answers("voice.start");
  it.release();
  expect(it.phase).toBe("listens");
});

test("offers the system's settings only where nothing was heard", () => {
  ready();
  it.press(field);
  answers("voice.start");
  it.told("voice.level", { level: 0 });
  it.told("voice.warning", { warning: { message: "Only silence", hint: "" } });
  expect(opened).toBe(1);
  it.told("voice.level", { level: 40 });
  it.told("voice.warning", { warning: { message: "Something else", hint: "" } });
  expect(opened).toBe(1);
});

test("the words of a session that was left go to where its draft is", () => {
  ready();
  it.press(field);
  answers("voice.start");
  const behind: string[] = [];
  it.hands(field, { ...field, says: (settled) => (behind.push(settled), true), ends: () => {} });
  text("the end.");
  expect(behind).toEqual(["the end."]);
  expect(calls()).toEqual(["voice.stop"]);
  expect(heard).toEqual(["begins"]);
});

test("downloads first, and can go on in the background", () => {
  const files = [{ name: "model", bytes: 100, license: "MIT", page: "", url: "" }];
  it.read();
  answers("voice.status", { state: "not_installed", files });
  it.press(field);
  // It does not wait for Servo.
  expect(it.asks).toMatchObject({ is: "files" });
  answers("voice.status", { state: "not_installed", files });
  it.install();
  it.told("voice.progress", { bytes: 50, total: 100 });
  expect(it.far).toEqual({ bytes: 50, total: 100 });
  answers("voice.install", new Problem("No network", ""));
  expect(it.asks).toMatchObject({ is: "files", problem: { message: "No network" } });
  answers("voice.status", { state: "not_installed", files });
  it.install();
  it.close();
  answers("voice.install");
  expect(toasts).toEqual(["Dictation is ready"]);
  answers("voice.status", { state: "ready" });
  // Who can use the microphone is said once.
  it.press(field);
  expect(it.asks).toEqual({ is: "ready" });
  it.start();
  expect(preferred).toEqual([{ hears: true }]);
  expect(calls()).toEqual(["voice.start"]);
});

test("a download that was stopped says nothing more", () => {
  it.read();
  answers("voice.status", { state: "not_installed", files: [] });
  it.press(field);
  it.install();
  it.stopInstall();
  it.told("voice.progress", { bytes: 50, total: 100 });
  answers("voice.install", new Problem("Stopped", ""));
  expect([it.far, it.asks, heard]).toEqual([null, null, []]);
});

test("is over when Servo ends", () => {
  ready();
  it.press(field);
  answers("voice.start");
  it.lost();
  expect(it.phase).toBe("off");
  expect(heard).toEqual(["begins", "keeps"]);
});

/** A field with `|` for the caret. */
class Typed {
  state: EditorState;
  constructor(text: string) {
    const at = text.indexOf("|");
    this.state = EditorState.create({ doc: text.replace("|", ""), selection: { anchor: at }, extensions: spoken });
    this.state = this.state.update(begins(this.state)).state;
  }
  says(settled: string, pending = "") {
    this.state = this.state.update(says(this.state, settled, pending)).state;
    return this;
  }
  ends(keeps: boolean) {
    this.state = this.state.update(ends(this.state, keeps)).state;
    return this.text;
  }
  get text() {
    const all = this.state.doc.toString(), at = this.state.selection.main.head;
    return `${all.slice(0, at)}|${all.slice(at)}`;
  }
  get pending() {
    return this.state.field(spoken)?.pending;
  }
}

test("puts words at the caret, with the spaces they need", () => {
  const it = new Typed("Look|today");
  it.says("", "at");
  expect([it.text, it.pending]).toEqual(["Look|today", " at"]);
  it.says("at it", " again");
  expect([it.text, it.pending]).toEqual(["Look at it|today", " again"]);
  it.says(" again");
  expect(it.ends(true)).toBe("Look at it again |today");
  expect(new Typed("|").says(" Hello.").ends(true)).toBe("Hello.|");
  expect(new Typed("One |").says("two").ends(true)).toBe("One two|");
});

test("takes back only what was said", () => {
  expect(new Typed("Look |today").says("at it ").says("again").ends(false)).toBe("Look |today");
});

test("keeps its place when something else is added", () => {
  const to = (it: Typed, doc: string) => {
    it.state = it.state.update({ changes: { from: 0, to: it.state.doc.length, insert: doc }, effects: moves(it.state, doc) }).state;
    return it;
  };
  expect(to(new Typed("Look |").says("at"), "Look at @a.md ").says(" it").state.doc.toString()).toBe("Look at it @a.md ");
  expect(to(new Typed("Look |").says("at"), "Before\nLook at").says(" it").state.doc.toString()).toBe("Before\nLook at it");
  expect(to(new Typed("Look |").says("at"), "Another").state.field(spoken)).toBeNull();
});

test("has no place once all of the text is another one", () => {
  const it = new Typed("Look |");
  it.state = it.state.update({ changes: { from: 0, to: 5 } }).state;
  expect(it.state.field(spoken)).toBeNull();
  const other = new Typed("Look |");
  other.state = other.state.update({ effects: isOver }).state;
  expect(other.state.field(spoken)).toBeNull();
});
