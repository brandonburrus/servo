import { expect, test } from "vitest";
import { CALLS, DATA, PAGES, PATCH, TROUBLE } from "../src/host/scene-shown";
import { type App, inApp, wait } from "./app";

const fence = (language: string, code: string) => `\`\`\`${language}\n${code}\n\`\`\``;
/** What the shell printed so far, without what only a terminal reads. */
const printed = (app: App) => app.shell.printed.join("").replace(/\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b\[[\d;?]*[a-zA-Z]/g, "");

test("the search finds as many places in special blocks as it counted, and opens what they are folded in", () =>
  inApp({ replies: [{ text: [DATA, PATCH, TROUBLE, PAGES, CALLS, "That is all."].join("\n\n") }] }, async (app) => {
    await app.send("Begin");
    await app.says("That is all.");
    for (const word of ["k_81", "gateway", "limits", "members", "amount", "wait", "psycopg", "rect", "requests", "seed.py", "postgres", "take_one", "Conflict"]) {
      app.shell.menu("find");
      await app.box(".findb");
      await app.frames(2);
      await app.page.type(word);
      await app.until(`${word} is counted`, (word) => {
        const field = document.querySelector<HTMLInputElement>(".findb input")!;
        return field.value === word && !!document.querySelector<HTMLElement>(".findb .fcount")!.innerText.trim();
      }, word);
      await app.frames(4);
      const { count, found } = await app.page.run(() => ({
        count: document.querySelector<HTMLElement>(".findb .fcount")!.innerText.trim(),
        found: (CSS.highlights.get("found")?.size ?? 0) + (CSS.highlights.get("found-now")?.size ?? 0),
      }));
      expect(`${word}: ${count === "Not found" ? 0 : Number(/(\d+)$/.exec(count)![1])}`).toBe(`${word}: ${found}`);
      if (!found) continue;
      await app.until(`${word} shows`, () => {
        const [range] = CSS.highlights.get("found-now") as unknown as Iterable<Range>;
        const { top, bottom, height } = range!.getBoundingClientRect();
        return height > 0 && top > 40 && bottom < innerHeight;
      });
    }
  }));

// The second prompt says that it waits long before the shell reads what is pasted.
test.each(["$ ", "$(sleep 2)$ "])("commands wait at the prompt %j of a terminal until Return is pressed", (prompt) =>
  inApp({ replies: [{ text: `Try it:\n\n${fence("console", "$ echo one$((1+1))\none2\n$ echo two$((2+2))")}\n\nThat is all.` }] }, async (app) => {
    app.shell.profile = `PS1='${prompt}'\n`;
    await app.send("Begin");
    await app.says("That is all.");
    await app.page.run(() => document.querySelector<HTMLElement>('[aria-label="Put it in the terminal"]')!.click());
    await app.box(".tscr");
    const until = async (what: string, is: () => boolean) => {
      for (const giveUp = Date.now() + 10_000; !is(); await wait(20)) if (Date.now() > giveUp) throw new Error(`never: ${what}, but ${JSON.stringify(printed(app))}`);
    };
    await until("they are at the prompt", () => printed(app).includes("echo two$((2+2))"));
    await wait(500);
    expect(printed(app)).not.toMatch(/one2|two4/);
    await app.page.press("Enter");
    await until("both ran", () => /one2/.test(printed(app)) && /two4/.test(printed(app)));
  }));

test("a shell that takes no pasted text never gets several lines", () =>
  inApp({ replies: [{ text: `Try it:\n\n${fence("bash", "echo one$((1+1))\necho two$((2+2))")}\n\n${fence("bash", "echo six$((3+3))")}\n\nThat is all.` }] }, async (app) => {
    // So is the bash of macOS. Something that was there before has left the terminal in another state.
    app.shell.profile = `PS1='$ '\nbind 'set enable-bracketed-paste off'\nprintf '\\033[?2004h'\n`;
    await app.send("Begin");
    await app.says("That is all.");
    const put = (n: number) => app.page.run((n) => document.querySelectorAll<HTMLElement>('[aria-label="Put it in the terminal"]')[n]!.click(), n);
    await put(0);
    await app.until("it says so", () => !!document.querySelector(".tbad")?.textContent?.includes("Copy them instead"));
    expect(printed(app)).not.toMatch(/echo|one2/);
  }));

test("a page without scripts shows at once, one with them after a click, and neither reaches anything", () => {
  const calm = "<!doctype html><style>p{margin:0;height:90px}</style><p>Calm</p>";
  const busy = `<!doctype html><p>Busy</p><script>document.querySelector("p").textContent = "Ran"; fetch("https://example.com/")</script>`;
  // Nobody would find the script in this one by its look.
  const sly = `<!doctype html><p>Sly</p><img src=x/onerror="document.body.style.height='400px'"><svg/onload="document.body.style.height='400px'">`;
  return inApp({ replies: [{ text: `${fence("html", calm)}\n\n${fence("html", sly)}\n\n${fence("html", busy)}\n\nThat is all.` }] }, async (app) => {
    await app.send("Begin");
    await app.says("That is all.");
    await app.until("the page is as high as what is in it", () => {
      const all = [...document.querySelectorAll<HTMLIFrameElement>(".pvf")];
      return all.length === 2 && all[0]!.offsetHeight > 80 && all[0]!.offsetHeight < 130;
    });
    expect(await app.page.run(() => [...document.querySelectorAll<HTMLIFrameElement>(".pvf")].map((it) => [it.getAttribute("sandbox"), it.contentDocument === null]))).toEqual([["allow-scripts", true], ["allow-scripts", true]]);
    await app.page.run(() => [...document.querySelectorAll<HTMLElement>(".cbh .tx")].find((it) => it.textContent === "Show preview")!.click());
    await app.until("the other one shows too", () => document.querySelectorAll(".pvf").length === 3);
    expect(await app.page.run(() => document.querySelectorAll<HTMLElement>(".pvf")[1]!.offsetHeight)).toBeLessThan(300);
  });
});
