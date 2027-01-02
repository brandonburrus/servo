import { file, fileExtensions, fileNames, languageIds, light } from "material-icon-theme/dist/material-icons.json";

type Names = Record<string, string>;
const lower = (names: Names) => new Map(Object.entries(names).map(([name, icon]) => [name.toLowerCase(), icon]));
const sets = {
  dark: [lower(fileNames), lower(fileExtensions)],
  light: [lower(light.fileNames), lower(light.fileExtensions)],
} as const;

function find([names, ends]: readonly [Map<string, string>, Map<string, string>], path: string): string | undefined {
  const parts = path.toLowerCase().split("/");
  const name = parts.at(-1)!;
  const known = names.get(parts.slice(-2).join("/")) ?? names.get(name);
  if (known) return known;
  // The longest ending says the most, as `d.ts` does.
  for (let at = name.indexOf("."); at >= 0; at = name.indexOf(".", at + 1)) {
    const icon = ends.get(name.slice(at + 1));
    if (icon) return icon;
  }
  return undefined;
}

/** The names of the icons that Material's theme has for a file. `light` is there when a light window needs another. */
export function iconOf(path: string): { dark: string; light?: string } {
  const isWorkflow = /(^|\/)\.github\/workflows\/[^/]+\.ya?ml$/i.test(path);
  const dark = (isWorkflow ? "github-actions-workflow" : find(sets.dark, path)) ?? file;
  const other = isWorkflow ? undefined : find(sets.light, path);
  return other && other !== dark ? { dark, light: other } : { dark };
}

/** Languages that the theme has no icon for by this name. */
const LANGUAGES: Record<string, string> = {
  shell: "console", sh: "console", bash: "console", zsh: "console", console: "console", shellsession: "console", "shell-session": "console", terminal: "console", text: "document", txt: "document", plaintext: "document",
  js: "javascript", jsx: "react", tsx: "react_ts", ts: "typescript", "c++": "cpp", "c#": "csharp", cs: "csharp", objectivec: "objective-c", objc: "objective-c", delphi: "pascal",
  syslog: "log", logs: "log", gitignore: "git", patch: "diff", mime: "email", eml: "email", email: "email", wat: "webassembly", wast: "webassembly", gd: "godot", plsql: "database", "pl/sql": "database", pgsql: "database", postgresql: "database",
  mysql: "database", apex: "salesforce", pem: "key", jwt: "key", pgp: "key", asc: "key", "ssh-key": "key", netrc: "key", pgpass: "key", htpasswd: "key", credentials: "key", secret: "key", secrets: "key", crt: "certificate", cer: "certificate",
  dotenv: "tune", env: "tune", envrc: "tune", npmrc: "npm", dot: "uml", graphviz: "uml", gv: "uml", uml: "uml", math: "tex", katex: "tex", biblatex: "bibliography", bib: "bibliography", "4th": "forth", tfvars: "terraform", opentofu: "opentofu", sol: "solidity",
  restructuredtext: "markdown", m: "matlab", octave: "matlab", golang: "go", viml: "vim", vbnet: "visualstudio", toml: "toml", diagram: "mermaid", ndjson: "json", https: "http",
};
const byLanguage = { dark: lower(languageIds), light: lower(light.languageIds ?? {}) };
const byEnd = { dark: sets.dark[1], light: sets.light[1] };

/** The name of the icon for a language, as a fence names it. Nothing when the theme has none. */
export function iconOfLanguage(name: string): { dark: string; light?: string } | null {
  const it = name.toLowerCase();
  const own = Object.hasOwn(LANGUAGES, it) ? LANGUAGES[it]! : undefined;
  const dark = own ?? byLanguage.dark.get(it) ?? byEnd.dark.get(it);
  if (!dark || dark === file) return null;
  const other = own ? undefined : byLanguage.light.get(it) ?? byEnd.light.get(it);
  return other && other !== dark ? { dark, light: other } : { dark };
}
