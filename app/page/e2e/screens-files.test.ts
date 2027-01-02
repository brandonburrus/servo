import { expect, test } from "vitest";
import { look } from "./app";
import { click, isLevel, open, page, showPanel, tab, until } from "./screens";

/** Files that show as what they are, in Files and Changes. */

const row = async (path: string) => {
  const css = `aside .nd[title="${path}"]`;
  await click("aside .nd", path.split("/")[0]);
  if (path.includes("/")) await click(css);
};
const begin = async (part: string) => {
  await page.size(1440, 900);
  await open("scene=files&media");
  await showPanel();
  await tab(part);
};
/** That `css` is drawn, and a frame after it. */
const shows = async (name: string, css: string, isOpen = false) => {
  const giveUp = Date.now() + 10_000;
  while (!(await page.run(look, css, null, false))) if (Date.now() > giveUp) throw new Error(`never: ${name} is there`);
  await isLevel(name, isOpen);
};

test("files that are no text show as what they are", { timeout: 90_000 }, async () => {
  await begin("Files");
  await row("docs/rate-limits.pdf");
  await shows("a PDF", "aside .vwpg canvas");
  await click('aside button[aria-label="Show small pages"],aside button[aria-label="Small pages"]');
  await shows("the small pages of a PDF", "aside .vwr canvas");
  await click('aside .vwr [aria-label="Go to page 3"]');
  await until("the third page is in view", () => document.querySelector<HTMLInputElement>('aside [aria-label="Page"]')?.value === "3");

  await begin("Files");
  await row("assets/dashboard.png");
  await shows("a picture", "aside .vw img");
  await click('aside button[aria-label="Zoom in"]');
  await isLevel("a picture, larger");
  await click('aside .nd[title="assets/logo.svg"]');
  await shows("a drawing", 'aside .vw img[alt="logo.svg"]');
  await click('aside .nd[title="assets/ready.mp3"]');
  await shows("a sound", 'aside button[aria-label="Play"]');
  await click('aside .nd[title="assets/demo.mp4"]');
  await shows("a video", "aside .vw video");
  await click('aside .nd[title="assets/Geist.ttf"]');
  await shows("a font", 'aside .vw input');

  await begin("Files");
  await row("data/usage.csv");
  await shows("a table", "aside .vwb td.n");
  await click('aside .nd[title="data/latency.ipynb"]');
  await shows("a notebook", "aside .vwnb img");
  await click('aside .nd[title="data/dev.db"]');
  await shows("a database", "aside .vwb td.n");
  await click('aside .nd[title="data/export.zip"]');
  await shows("an archive", "aside .vwz2");
  await click('aside .nd[title="data/spam.onnx"]');
  await shows("any other file", "aside .vwo button");
  expect(await page.run(() => document.body.innerText.includes("ONNX file"))).toBe(true);
});

test("texts of a known kind show as in the conversation", async () => {
  await begin("Files");
  await row("config/limits.json");
  await isLevel("a JSON file");
  await click('aside .nd[title="config/keys.env"]');
  await until("the values are hidden", () => document.body.innerText.includes("STRIPE_KEY") && !document.body.innerText.includes("sk_test"));
  await isLevel("a file of secrets");
});

test("changes of files that are no text show before and after", { timeout: 60_000 }, async () => {
  await begin("Changes");
  await click('aside .nd[title="assets/dashboard.png"]');
  await shows("a changed picture", 'aside .vw img[alt="Before"]');
  for (const how of ["Slider", "Fade"]) {
    await click("aside .vwf button", how);
    await isLevel(`a changed picture, ${how}`, true);
  }
  await click('aside .nd[title="assets/ready.mp3"]');
  await shows("a changed sound", 'aside button[aria-label="Play"]');
  await click("aside button", "Before");
  await shows("the sound from before", 'aside button[aria-label="Play"]');
  await click('aside .nd[title="data/usage.csv"]');
  await shows("a changed table", "aside .vwb td.n");
  await click('aside .nd[title="config/keys.env"]');
  await until("the values of a change are hidden", () => document.body.innerText.includes("STRIPE_KEY") && !document.body.innerText.includes("sk_test"));
  await isLevel("a changed file of secrets");
});
