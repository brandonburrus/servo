/** One row of a tree of files. */
export type Node =
  /** `path` is that of the innermost folder, when several share the row. */
  | { kind: "folder"; path: string; name: string; depth: number; isShut: boolean }
  | { kind: "file"; path: string; name: string; depth: number };

interface Folder {
  folders: Map<string, Folder>;
  files: string[];
}

const byName = new Intl.Collator("en", { numeric: true, sensitivity: "base" });

/**
 * The files at `paths` as they are in the project: folders first, then files, each by name. A folder that holds
 * only one folder shares its row. What is in one of `shut` is left out.
 */
export function treeOf(paths: Iterable<string>, shut: ReadonlySet<string>): Node[] {
  const top: Folder = { folders: new Map(), files: [] };
  for (const path of paths) {
    const names = path.split("/");
    const file = names.pop()!;
    let at = top;
    for (const name of names) {
      let next = at.folders.get(name);
      if (!next) at.folders.set(name, (next = { folders: new Map(), files: [] }));
      at = next;
    }
    at.files.push(file);
  }
  const rows: Node[] = [];
  const walk = (it: Folder, before: string, depth: number) => {
    for (let [name, folder] of [...it.folders].sort(([a], [b]) => byName.compare(a, b))) {
      while (!folder.files.length && folder.folders.size === 1) {
        const [[inner, only]] = folder.folders as unknown as [[string, Folder]];
        name += `/${inner}`;
        folder = only;
      }
      const path = before + name;
      const isShut = shut.has(path);
      rows.push({ kind: "folder", path, name, depth, isShut });
      if (!isShut) walk(folder, `${path}/`, depth + 1);
    }
    for (const name of it.files.sort(byName.compare)) rows.push({ kind: "file", path: before + name, name, depth });
  };
  walk(top, "", 0);
  return rows;
}

/** The file that stands first in the tree. */
export const firstOf = (paths: Iterable<string>) =>
  treeOf(paths, new Set()).find((it) => it.kind === "file")?.path ?? null;
