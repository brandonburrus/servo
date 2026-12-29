import { file, fileExtensions, fileNames, light } from "material-icon-theme/dist/material-icons.json";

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
