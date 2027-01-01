import fs from "node:fs";
import { describe, expect, test } from "vitest";
import { colored, inked } from "../src/model/colors";

const folder = new URL("code-colors/", import.meta.url);
const LETTERS: Record<string, string> = {
  "--kk": "k", "--ks": "s", "--kf": "f", "--kv": "v", "--kc": "c", "--kp": ".", "--kt": "t", "--kn": "n", "--kx": "x", "--kq": "q", "--ke": "e",
};

// Each sample has a letter under each character, which a test of the terminal writes: plugins/tui/src/highlight/tests.rs.
describe("code has the colors of the terminal", () => {
  test.each(fs.readdirSync(folder))("%s", (file) => {
    const rows = fs.readFileSync(new URL(file, folder), "utf8").split("\n").slice(0, -1);
    const lines = rows.filter((_, at) => at % 2 === 0);
    const seen = colored(lines.join("\n"), file.slice(0, -4)).flatMap((line, at) => {
      const letters = line.map((it) => it.text.replace(/\S/gu, it.color ? LETTERS[it.color]! : "-")).join("").trimEnd();
      return [lines[at], sameSigns(lines[at]!, letters)];
    });
    expect(seen).toEqual(rows.map((row, at) => (at % 2 ? sameSigns(rows[at - 1]!, row) : row)));
  });
});

/** A sign in the color of text and one in the color of signs can't be told apart, so they count as the same here. */
const sameSigns = (line: string, letters: string) => letters.replace(/-/g, (it, at: number) => (/\w/.test(line[at]!) ? it : "."));

test("words of the language lean", () => {
  expect(inked("--kk")).toEqual({ color: "var(--kk)", fontStyle: "italic" });
  expect([inked("--kf"), inked(null)]).toEqual([{ color: "var(--kf)" }, {}]);
});

test("words for people have the color of text, and the script of a page those of a script", () => {
  const seen = (code: string, language: string) => colored(code, language).flat().map((it) => `${it.color ?? ""}|${it.text.trim()}`);
  expect(seen("Some words", "markdown")).toEqual(["|Some words"]);
  expect(seen("<p>Some words</p>", "html")).toContain("|Some words");
  expect(seen("<script>const a = null;</script>", "html")).toEqual(expect.arrayContaining(["--kk|const", "--kv|a", "--kt|null"]));
});

test("no text is lost, whatever the highlighter makes of it", () => {
  const code = "<?php\r\n\t$a = \"${b} {$c}\"; /* \n\n */ `x ${ {a: 1}.a }` /re/ 'é𝒳' <a b={c => d}>\\";
  for (const language of ["php", "js", "tsx", "html", "bash", "yaml", "css", "rust", "python", "markdown", "diff", "swift"]) {
    expect(colored(code, language).map((line) => line.map((it) => it.text).join("")).join("\n"), language).toBe(code);
  }
});
