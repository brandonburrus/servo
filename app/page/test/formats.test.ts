import type { RootContent } from "mdast";
import { describe, expect, it } from "vitest";
import { kindOf, levelIn, messagesOf, wordsIn } from "../src/model/blocks";
import { colored } from "../src/model/colors";
import { runsWhen } from "../src/model/cron";
import { iconOfLanguage } from "../src/model/file-icon";
import { apartIn, foldsOf } from "../src/model/folds";
import { isFormulaFence } from "../src/model/formula";
import hljs from "../src/model/grammars";
import { isPaper, paperOf } from "../src/model/latex";
import { aboutToken, isSecret, secretsOf } from "../src/model/secrets";
import { spelled, spelledCode } from "../src/model/seen";
import { withSwatches } from "../src/model/swatches";

/** What shows, with the name of each hidden value in its place. */
const shown = (code: string, language: string) => secretsOf(code, language).map((line) => line.map((it) => (it.isHidden ? `<${it.name}>` : it.text)).join("")).join("\n");
const part = (it: object) => btoa(JSON.stringify(it)).replace(/=+$/, "");
const TOKEN = [part({ alg: "HS256", typ: "JWT" }), part({ sub: "1234", iat: 1516239022, exp: 1916239022 }), "abc"].join(".");

describe("files with keys in them", () => {
  it("hides each value of an environment, and not what says nothing", () => {
    expect(shown('# a\nexport DB_URL=postgres://u:p@h\nDEBUG=true\nX=\nK="a\nb\nc"\nY=${Z}\n#OLD=1', "env")).toBe("# a\nexport DB_URL=<DB_URL>\nDEBUG=true\nX=\nK=<K>\n<K>\n<K>\nY=${Z}\n#OLD=<OLD>");
  });
  it("hides keys, tokens, and the passwords of tools", () => {
    expect(shown("-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----", "")).toBe("-----BEGIN RSA PRIVATE KEY-----\n<the rsa private key>\n-----END RSA PRIVATE KEY-----");
    expect(shown(`Bearer ${TOKEN}`, "jwt")).toBe("Bearer <the token>");
    expect(shown("//registry.npmjs.org/:_authToken=abc", "npmrc")).toBe("//registry.npmjs.org/:_authToken=<//registry.npmjs.org/:_authToken>");
    expect(shown("machine a login b password c", "netrc")).toBe("machine a login b password <the password>");
  });
  it("loses nothing of the text", () => {
    for (const [code, language] of [['A="x\ny"\n\nweird', "env"], [TOKEN, "jwt"], ["-----BEGIN KEY-----\na\n", "pem"]] as const) expect(secretsOf(code, language).map((line) => line.map((it) => it.text).join("")).join("\n")).toBe(code);
  });
  it("knows a key or a token that comes without a language, while it is written too", () => {
    expect(isSecret("-----BEGIN PRIVATE KEY-----\nab", "")).toBe(true);
    expect(isSecret(TOKEN.slice(0, 20), "")).toBe(true);
    expect(isSecret("a = 1", "")).toBe(false);
    expect(kindOf("A=1", "dotenv")).toBe("secret");
    expect(kindOf(`A=${"x".repeat(100_000)}`, "env")).toBe("secret");
  });
  it("says what is in a token", () => {
    const { says, parts } = aboutToken(TOKEN)!;
    expect(says[0]).toBe("Signed with HS256");
    expect(parts[1]).toContain('"sub": "1234"');
  });
  it("leaves hidden values out of the search", () => expect(wordsIn({ lang: "env", value: "KEY=hunter2" }, "env", " ")).toBe("KEY="));
});

describe("the times of a crontab", () => {
  it.each([
    ["30 2 * * 1-5 x", "On weekdays at 02:30"], ["*/15 * * * * x", "Every 15 minutes"], ["0 9 1 * * x", "On day 1 of the month at 09:00"], ["@reboot x", "When the computer starts"],
    ["A=3", null], ["61 * * * * x", null], ["# 1 2 3 4 5 x", null],
  ])("%s", (line, says) => expect(runsWhen(line)).toBe(says));
});

describe("a text in LaTeX", () => {
  const kinds = (all: RootContent[]) => all.map((it) => it.type);
  const inside = (body: string) => paperOf(`\\documentclass{article}\n\\begin{document}\n${body}\n\\end{document}`);
  it("is a paper, and a formula alone is none", () => {
    expect(isPaper("\\documentclass{article}\n\\begin{document}\na\n\\end{document}")).toBe(true);
    expect(isPaper("\\frac{a}{b}")).toBe(false);
    expect(isFormulaFence({ lang: "latex", value: "\\frac{a}{b}" })).toBe(true);
    expect(isFormulaFence({ lang: "latex", value: "\\documentclass{article}\n\\begin{document}\na\n\\end{document}" })).toBe(false);
  });
  it("has titles, formulas, lists, and tables", () =>
    expect(kinds(inside("\\section{A}\ntext $x$\n\\begin{equation}\nx\n\\end{equation}\n\\begin{itemize}\\item a\\item b\\end{itemize}\n\\begin{tabular}{ll}a & b \\\\ c & d\\end{tabular}"))).toEqual(["heading", "paragraph", "formulaBlock", "list", "table"]));
  it("shows the text of what it doesn't know, and never ends in a loop", () => {
    expect(JSON.stringify(inside("\\foo{kept} \\LaTeX{} 50\\%"))).toContain("kept");
    for (const it of ["{", "\\begin{itemize}", "\\item", "$", "\\", "\\begin{a}".repeat(500), "{".repeat(5000)]) expect(() => inside(it)).not.toThrow();
  });
});

describe("colors in code", () => {
  const found = (code: string, language: string) => withSwatches(colored(code, language), language).map((line) => line.flatMap((it) => (it.swatch ? [it.swatch] : [])));
  it("has a swatch for each color in a value, and for no name", () =>
    expect(found("a { color: #ff0000; border: 1px solid red }\n#add { --x: rgb(1, 2, 3) }\n.red { x: y }", "css")).toEqual([["#ff0000", "red"], ["rgb(1, 2, 3)"], []]));
  it("has none in other languages", () => expect(found("a = '#ff0000'", "python")).toEqual([[]]));
});

describe("data in other formats", () => {
  it("spreads a record, and no line that is none or would change", () => {
    expect(apartIn('{"a":1,"b":[2]}')).toContain('\n  "a": 1');
    for (const it of ['{"a":', "3", '{"a":1,"a":2}', '{"a":12345678901234567890}']) expect(apartIn(it)).toBeNull();
    expect(kindOf('{"a":1}', "jsonl")).toBe("records");
  });
  it("folds what is in braces, and not those in words", () => {
    expect(foldsOf('a "}" {\n  b = 1 # {\n  c {\n    d = 2\n  }\n}', "hcl").map(({ from, to }) => [from, to])).toEqual([[0, 5], [2, 4]]);
    expect(foldsOf("server {\n  listen 80;\n}", "nginx")).toMatchObject([{ from: 0, to: 2, says: "1 line" }]);
    expect(foldsOf("@book{a,\n  title = {B \"c},\n}", "bibtex")).toMatchObject([{ from: 0, to: 2 }]);
  });
  it("takes a mail apart at its boundary", () => {
    const all = messagesOf('Subject: A\nContent-Type: multipart/mixed; boundary="b"\n\n--b\nContent-Type: text/plain\n\nHi\n--b--', "mime");
    expect(all.map((it) => [it.headers.length, it.body])).toEqual([[2, ""], [1, "Hi"]]);
  });
  it("reads how bad a line of a system log is from its words", () => {
    expect(levelIn("sshd: Failed password", true)?.level).toBe("error");
    expect(levelIn("sshd: Failed password")).toBeNull();
  });
});

it("knows each language that has colors by an icon or by the one for code", () => {
  for (const it of "jsonl css latex syslog bibtex crontab terraform hcl nginx gitignore mime rst asciidoc matlab wat solidity zig gdscript ada sas plsql apex abap forth smalltalk apl haxe pem dotenv dot plantuml".split(" ")) expect(hljs.getLanguage(it) ?? iconOfLanguage(it), it).toBeTruthy();
});
it("keeps a tab in code, and spells out what can't be seen", () => {
  expect(spelledCode("\ta\u200b")).toBe("\ta\\u{200b}");
  expect(spelled("\ta")).toBe("\\ta");
});
