import type { Nodes, RootContent } from "mdast";
import katex from "katex";
import { describe, expect, it } from "vitest";
import { kindOf, messagesOf } from "../src/model/blocks";
import { colored } from "../src/model/colors";
import { runsWhen } from "../src/model/cron";
import { foldsOf } from "../src/model/folds";
import { paperOf } from "../src/model/latex";
import { plain } from "../src/model/rich";
import { wordsOf } from "../src/model/said";
import { isSecret, secretsOf } from "../src/model/secrets";
import { fenceOf } from "../src/model/spoken";
import { withSwatches } from "../src/model/swatches";

const shown = (code: string, language: string) => secretsOf(code, language).map((line) => line.map((it) => (it.isHidden ? "•" : it.text)).join("")).join("\n");
const read = (body: string, lead = "") => paperOf(`\\documentclass{article}\n${lead}\\begin{document}\n${body}\n\\end{document}`);
const wordsIn = (all: RootContent[]) => all.map((it) => plain(it as Nodes)).join("\n");

describe("values that could be missed", () => {
  it.each([["bash", ".env"], ["ini", 'title=".env"'], ["sh", "config/prod.env"], ["text", ".npmrc"]])("knows a file by its name, in a fence of %s", (lang, meta) => {
    const { language } = fenceOf({ lang, meta });
    expect(isSecret("KEY=hunter2", language!)).toBe(true);
    expect(wordsOf(`\`\`\`${lang} ${meta}\nKEY=hunter2\n\`\`\``)).not.toContain("hunter2");
  });
  it.each([
    ["pem", "-----BEGIN PRIVATE KEY-----\\nMIIE\\n-----END PRIVATE KEY-----\\n", "-----BEGIN PRIVATE KEY-----•-----END PRIVATE KEY-----\\n"],
    ["", "  -----BEGIN PRIVATE KEY-----\n  MIIE", "  -----BEGIN PRIVATE KEY-----\n•"],
    ["", "a\n-----BEGIN KEY-----\nMIIE\n-----END KEY-----\nb", "a\n-----BEGIN KEY-----\n•\n-----END KEY-----\nb"],
    ["secret", "c2VjcmV0cGFzc3dvcmQ=", "•"], ["env", 'K="""\nc2VjcmV0cGFzc3dvcmQ=\n"""\nA=true', "K=•\n•\n•\nA=true"],
    ["pgpass", "h:5432:db:user:pa\\:ss", "h:5432:db:user:•"], ["pgpass", "h:1:d:u:$ecret", "h:1:d:u:•"], ["netrc", "machine a login b password\n  hunter2", "machine a login b password\n•"],
    ["env", "PW='$uperSecret1'\nA=$HOME\nB=${x}", "PW=•\nA=$HOME\nB=${x}"], ["env", "# the db password = hunter2\n# a note: this", "# the db password = •\n# a note: this"],
    ["jwt", "ewogICJhbGciOiJ9.ewogICJhbGciOiJ9\n.SflKxwRJSMeKKF2QT4", "•\n•"],
  ])("%s %s", (language, code, says) => expect(shown(code, language)).toBe(says));
  it("knows tokens among words, and a key after lines of a log", () => {
    const token = `eyJhbGciOiJ9.eyJhbGciOiJ9.abc`;
    expect(shown(`a ${token} b`, "")).toBe("a • b");
    expect(isSecret(`${token}\n${token}`, "")).toBe(true);
    const log = "2026-01-01 10:00:00 INFO a\n2026-01-01 10:00:01 INFO b\n2026-01-01 10:00:02 ERROR c\n";
    expect([kindOf(log, null), kindOf(`${log}-----BEGIN PRIVATE KEY-----\nMI`, null)]).toEqual(["log", "secret"]);
  });
  it("keeps them out of the search in HTML too", () => expect(wordsOf("<pre>-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----</pre>")).not.toContain("MIIE"));
});

it.each(["*/45 * * * * x", "*/90 * * * * x", "0 */5 * * * x", "0 */48 * * * x", "0 0 1 1 1 x", "*/10 * * * * *", "0 0 12 * * ?", "0 22-2 * * * x", "0 0 * * 5-1 x"])("says nothing of %s, rather than something wrong", (it) => expect(runsWhen(it)).toBeNull());

describe("LaTeX loses no words", () => {
  it.each([
    ["\\begin{center}{\\Large Big Title} by\\end{center}", "Big Title by"], ["{\\Large \\textbf{Big Title}}", "Big Title"], ["\\begin{frame}{Title}\na\n\\end{frame}", "Title\na"],
    ["\\emph{said} [sic]", "said [sic]"], ["\\cite{a} [p. 3]", "[a] [p. 3]"], ["\\cite[p. 3]{a}", "[a, p. 3]"], ["\\section{One} [draft]", "1  One\n[draft]"],
    ["\\url{https://a.b/c%20d} and more", "https://a.b/c%20d and more"], ["\\verb|50%| left % gone", "50% left "], ["\\begin{itemize}words\\end{itemize}", "words"],
  ])("%s", (code, says) => expect(wordsIn(read(code)).trim()).toBe(says.trim()));
  it("draws formulas with names that it defines, also those that exist already", () => {
    const [it] = read("\\[\\R^2 \\x{a} \\argmax\\]", "\\newcommand{\\R}{\\mathbb{R}}\\newcommand{\\x}[1]{\\hat{#1}}\\DeclareMathOperator{\\argmax}{arg\\,max}\n") as [{ type: "formulaBlock"; value: string }];
    expect(katex.renderToString(it.value, { throwOnError: true })).toContain("katex");
  });
  it("keeps a cell with lines of its own in one", () => {
    const [it] = read("\\begin{tabular}{l|r}\\shortstack{x\\\\y} & b \\\\ \\multicolumn{2}{@{}l@{}}{Wide}\\end{tabular}") as [{ type: "table"; children: { children: Nodes[] }[] }];
    expect(it.children.map((row) => row.children.map((cell) => plain(cell)))).toEqual([["\\shortstack{x\\\\y}", "b"], ["Wide", ""]]);
  });
});

it("closes an entry where it ends", () => {
  expect(foldsOf("@article{a,\n  url = {https://x/10%2Fy},\n}\n% a {\n@book{b,\n  x = 1\n}", "bibtex").map(({ from, to }) => [from, to])).toEqual([[0, 2], [4, 6]]);
  expect(foldsOf("//old {\na {\n  b = <<EOT\n{\nEOT\n}\nc {\n  d = 1\n}", "hcl").map(({ from, to }) => [from, to])).toEqual([[1, 5], [6, 8]]);
});
it("takes words after an empty line in a part of a mail for words", () => {
  const all = messagesOf("From alice@x Mon\nSubject: A\nContent-Type: multipart/mixed; boundary=b\n\n--b\n\nNote: this is the body", "eml");
  expect(all.map((it) => [it.headers.length, it.body])).toEqual([[3, ""], [0, "Note: this is the body"]]);
});

describe("long and odd text takes no time", () => {
  // What grows with the square of the length takes far longer, and a busy machine does not.
  const fast = (run: () => unknown) => {
    const began = performance.now();
    run();
    expect(performance.now() - began).toBeLessThan(2_000);
  };
  it.each(["dotenv", "crontab", "rst", "plantuml", "hcl", "syslog", "bibtex", "mime", "dot", "apl", "forth", "abap", "sas", "asciidoc", "matlab"])("%s", (language) => {
    for (const it of ["\n", "a", "-", "a-", "=", " ", "'", "<<A", "{", "@a", "[", ":a"]) fast(() => colored(it.repeat(20_000 / it.length), language));
  });
  it("in a style sheet, a paper, and a file of keys", () => {
    const sheet = `${":".repeat(900)}{${"#fff ".repeat(200)}\n`.repeat(30);
    const lines = colored(sheet, "css");
    fast(() => withSwatches(lines, "css"));
    for (const it of [" ", "\\textbf{", "{", "$", "\\begin{center}", "\\verb|", "[", "%"]) fast(() => read(`a${it.repeat(59_000 / it.length)}b`));
    for (const it of [" ", "-----BEGIN KEY", "eyJ-", "a:", "password ", '"', "A"]) for (const language of ["", "env", "pem", "jwt", "netrc", "pgpass", "htpasswd"]) fast(() => isSecret(`u:${it.repeat(60_000 / it.length)}x`, language) && secretsOf(`u:${it.repeat(60_000 / it.length)}x`, language));
    for (const it of ["/*", "<<A", "\"", "{", "%"]) for (const language of ["hcl", "nginx", "bibtex"]) fast(() => foldsOf(it.repeat(60_000 / it.length), language));
  });
});
