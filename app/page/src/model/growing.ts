import type { Nodes, Root } from "mdast";
import { parse } from "./rich";

/** Whether `it` changes what is said elsewhere: a name for a link, a footnote, or a tag, which can hold what follows. */
const reaches = (it: Nodes): boolean =>
  it.type === "tag" || it.type === "definition" || it.type === "footnoteDefinition" ||
  (it.type === "text" && /<[a-z/!?]/i.test(it.value)) || ("children" in it && it.children.some(reaches));

/**
 * Reads Markdown that grows at its end, which costs as much as its last parts and not as all of it. Text
 * that did not grow is read anew.
 */
export class Growing {
  private text = "";
  private root: Root = { type: "root", children: [] };
  private isWhole = true;

  read(text: string): Root {
    if (text === this.text) return this.root;
    const from = text.startsWith(this.text) && !this.isWhole ? this.kept(text) : null;
    const more = parse(from ? text.slice(from.at) : text);
    this.isWhole = reaches(more);
    if (!from) this.root = more;
    else if (this.isWhole) this.root = parse(text);
    else {
      for (const it of more.children) shift(it, from.at, from.lines);
      this.root = { type: "root", children: [...this.root.children.slice(0, from.count), ...more.children] };
    }
    this.text = text;
    return this.root;
  }

  /**
   * Where to read on: all but the last two parts are as they will be. What begins the last one can still turn it
   * into more of the one before, as a `2` that becomes the next item of a list.
   */
  private kept(text: string): { count: number; at: number; lines: number } | null {
    const count = this.root.children.length - 2;
    const start = count > 0 ? this.root.children[count]!.position?.start : undefined;
    if (!start) return null;
    // Spaces before a part can say what it is.
    return { count, at: text.lastIndexOf("\n", start.offset! - 1) + 1, lines: start.line - 1 };
  }
}

/** Move where `it` was written by so many letters and lines. */
function shift(it: Nodes, by: number, lines: number, done = new Set<object>()) {
  const { position } = it;
  // Two parts can share one place.
  if (position && !done.has(position)) {
    done.add(position);
    for (const point of [position.start, position.end]) {
      if (done.has(point)) continue;
      done.add(point);
      point.line += lines;
      point.offset! += by;
    }
  }
  if ("children" in it) for (const one of it.children) shift(one, by, lines, done);
}
