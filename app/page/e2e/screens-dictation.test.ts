import { expect, test } from "vitest";
import { FIELD, wait } from "./app";
import { click, isLevel, open, page, until } from "./screens";

/** Dictation: the microphone in the message field, what is said there, and the dialog before the first recording. */

const MIC = ".mic", DIALOG = "dialog.dict";
const says = (method: string, params: object) =>
  page.run((method, params) => (window as never as { voice: (method: string, params: object) => void }).voice(method, params), method, params);
const text = async (settled: string, pending = "") => {
  await says("text", { settled, pending });
  await wait(50);
};
const typed = () => page.run((css) => document.querySelector<HTMLElement>(css)!.innerText.replace(/\u200b/g, "").trimEnd(), FIELD);
const isOn = () => page.run((css) => document.querySelector(css)!.getAttribute("aria-pressed") === "true", MIC);
/** Turns the microphone on in a new page, with the note read. */
async function listens() {
  await open("scene=thought");
  await click(MIC);
  // The note is there once.
  await until("it listens or has its note", () => !!document.querySelector(".hearing,dialog.dict"));
  if (await page.run((css) => !!document.querySelector(css), DIALOG)) await click(`${DIALOG} .go`, "Start dictating");
  await until("it listens", () => !!document.querySelector(".hearing"));
}

test("the download and the note before the first recording", async () => {
  await open("scene=thought&voice=new");
  await isLevel("the microphone");
  await click(MIC);
  await isLevel("what is downloaded", true);
  await click(`${DIALOG} .go`);
  await says("progress", { bytes: 310e6, total: 708.6e6 });
  await isLevel("how far the download is", true);
  await click(`${DIALOG} button`, "Go on working");
  await until("the dialog is closed", () => !document.querySelector("dialog.dict"));
  await isLevel("the download around the microphone");
  expect(await page.run((css) => document.querySelector(css)!.getAttribute("aria-label"), MIC)).toBe("Downloading the speech model, 43%");
  await click(MIC);
  await click(`${DIALOG} button`, "Stop");
  await until("the ring is gone", () => !document.querySelector(".mic .ring"));
  await open("scene=thought&voice=new&quick-voice");
  await click(MIC);
  await click(`${DIALOG} .go`);
  await until("it is ready", () => document.querySelector("dialog.dict .go")?.textContent === "Start dictating");
  await isLevel("who can use the microphone", true);
});

test("words come in at the caret, and Enter only stops", async () => {
  await listens();
  await says("level", { level: 60, loading: true });
  await isLevel("the model loads");
  await text("Look at the", " handler");
  await says("level", { level: 80 });
  await isLevel("listening");
  expect(await typed()).toBe("Look at the handler");
  await page.press("Enter");
  expect(await isOn()).toBe(false);
  await text(" handler.");
  await says("ended", {});
  await wait(50);
  expect(await typed()).toBe("Look at the handler.");
  // The next one goes on behind it.
  await click(MIC);
  await text("Then stop.");
  expect(await typed()).toBe("Look at the handler. Then stop.");
  await page.press("Escape");
  await wait(50);
  expect(await isOn()).toBe(false);
  expect(await typed()).toBe("Look at the handler.");
});

test("what was typed before the note stays in front of what is said", async () => {
  await open("scene=thought");
  await page.run(() => localStorage.clear());
  await open("scene=thought&voice=new&quick-voice");
  await click(FIELD);
  await page.type("Look at ");
  await until("what is typed is in the field", () => document.querySelector<HTMLElement>(".mdin.mkd")!.innerText.startsWith("Look at"));
  await click(MIC);
  await click(`${DIALOG} .go`);
  await until("it is ready", () => document.querySelector("dialog.dict .go")?.textContent === "Start dictating");
  await click(`${DIALOG} .go`);
  await text("it");
  expect(await typed()).toBe("Look at it");
  await says("ended", {});
  await page.type("!");
  expect(await typed()).toBe("Look at it!");
});

test("typing stops it, and the last words still come to their place", async () => {
  await listens();
  await text("One", " two");
  await page.type("!");
  expect(await isOn()).toBe(false);
  await text(" two");
  await says("ended", {});
  await wait(50);
  expect(await typed()).toMatch(/^One two\s?!$/);
});

test("its key turns it on and off, and is held where the owner wants that", async () => {
  await listens();
  await page.press("Control", "t");
  expect(await isOn()).toBe(false);
  await says("ended", {});
  await page.press("Control", "t");
  expect(await isOn()).toBe(true);
  await open("scene=thought&voice=hold");
  await page.press("Control", "t");
  await until("the short press is explained", () => document.body.innerText.includes("Hold it to record"));
  await isLevel("a press that was too short");
});

test("/voice turns it on, and it goes off where nobody sees it", async () => {
  await listens();
  await says("ended", {});
  await click(FIELD);
  await page.type("/voice");
  await page.press("Enter");
  await until("it listens", () => !!document.querySelector(".hearing"));
  await text("Said after it");
  expect([await isOn(), await typed()]).toEqual([true, "Said after it"]);
  await click("[data-room]");
  await click(".rmp.on button", "Open inspector");
  await until("it is off behind the inspector", () => document.querySelector(".mic")!.getAttribute("aria-pressed") === "false");
});

test("silence leads to the system's settings", async () => {
  await listens();
  await says("warning", { warning: { message: "only silence comes from the microphone", hint: "check the microphone permission of Servo" } });
  await until("the button is there", () => [...document.querySelectorAll("button")].some((it) => it.textContent === "Open System Settings"));
  await isLevel("only silence");
});

test("words of a session that was left are in its draft", async () => {
  await listens();
  await text("For this one");
  const here = await page.run(() => document.querySelector<HTMLElement>('nav [data-id][aria-current="true"]')!.dataset.id!);
  await click('nav [data-id]:not([aria-current="true"])');
  await wait(300);
  expect(await isOn()).toBe(false);
  await text(" only.");
  await says("ended", {});
  await wait(50);
  expect(await typed()).toBe("");
  await click(`nav [data-id="${here}"]`);
  await wait(300);
  expect(await typed()).toBe("For this one only.");
});

test("is not there where dictation is off", async () => {
  await open("scene=thought&voice=off");
  expect(await page.run((css) => document.querySelector(css), MIC)).toBeNull();
});
