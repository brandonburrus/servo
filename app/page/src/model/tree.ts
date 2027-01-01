/** One row of a tree of files. */
export type Node =
  | { kind: "folder"; path: string; name: string; depth: number; isShut: boolean; isDim?: boolean }
  /** `shut` says why one can't be opened. */
  | { kind: "file"; path: string; name: string; depth: number; isDim?: boolean; shut?: string }
  /** Says something of the folder that it stands in. */
  | { kind: "note"; path: string; name: string; depth: number; isDim: true }
  /** Stands in a folder that is being read. */
  | { kind: "coming"; path: string; name: string; depth: number; isDim: true };

interface Folder {
  folders: Map<string, Folder>;
  files: string[];
}

const byName = new Intl.Collator("en", { numeric: true, sensitivity: "base" });

/** What is in a folder as the tree has it: folders first, then the rest, each by name. */
export const inOrder = <It extends { name: string; kind: string }>(all: It[]): It[] =>
  [...all].sort((a, b) => Number(b.kind === "folder") - Number(a.kind === "folder") || byName.compare(a.name, b.name));

/**
 * The files at `paths` as they are in the project: folders first, then files, each by name. What is in
 * one of `shut` is left out.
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
    for (const [name, folder] of [...it.folders].sort(([a], [b]) => byName.compare(a, b))) {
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
