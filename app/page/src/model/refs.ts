import type * as Servo from "servo-protocol";
import type { Conversation } from "./conversation";
import type { Said } from "./mention";
import { drawingOf } from "./mentions";
import { ADDRESS, type PullLink } from "./pull-links";
import { lookOf } from "./pulls";
import { Store } from "./store";

/** A pull request or an issue that the draft names, by its number or its address. */
export interface Ref {
  label: string;
  path: string;
  color: string;
  /** What the card under the pointer is about. An issue has none. */
  link: PullLink | null;
}

const ADDRESSES = new RegExp(String.raw`(?<![\w(<])${ADDRESS}(?![\w/]|[?#&=-]\w)`, "g");

/** The pull requests and issues that a draft names, drawn as the conversation draws them. */
export class Refs extends Store {
  private known = new Map<string, Servo.Completion>();
  private isRead = false;

  constructor(private readonly at: Conversation) {
    super();
  }

  /** Ask once for what the repository has, when `text` names something of it. */
  reads(text: string) {
    if (this.isRead || !/#\d|\/pull\/\d/.test(text)) return;
    this.isRead = true;
    void this.at.numbers().then(({ rows = [], reading }) => {
      this.known = new Map(rows.map((it) => [it.value, it]));
      this.isRead = !reading;
      this.changed();
    }, () => {});
  }

  named = (text: string): Said[] => {
    const names = this.at.namedIn(text).map((it): Said => {
      const row = it.sign === "#" && !it.isMark && !it.mention ? this.known.get(it.path) : undefined;
      return row ? this.drawn(it, `#${row.value}`, row) : it;
    });
    if (text.startsWith("!")) return names;
    for (const found of text.matchAll(ADDRESSES)) {
      const [url, repository, digits] = found as unknown as [string, string, string];
      const [from, to] = [found.index, found.index + url.length];
      if (names.some((it) => it.from < to && it.to > from)) continue;
      const isOwn = repository.toLowerCase() === this.at.repository.name?.toLowerCase();
      const link = { repository, number: Number(digits), url };
      names.push(this.drawn({ from, to, path: url }, `${isOwn ? "" : repository.split("/")[1]}#${digits}`, isOwn ? this.known.get(digits) : undefined, link));
    }
    return names.sort((a, b) => a.from - b.from);
  };

  private drawn(it: Said, label: string, row: Servo.Completion | undefined, of?: PullLink): Said {
    const isPull = !!of || !!row?.detail?.endsWith("PR");
    const { name } = this.at.repository;
    const link = of ?? (isPull && name ? { repository: name, number: Number(row!.value), url: `https://github.com/${name}/pull/${row!.value}` } : null);
    const mark = link && this.at.pullsIn(link.repository)?.mark(link.number);
    const { path, color } = drawingOf(isPull, mark?.state ?? row?.state, !mark && !row);
    const title = mark?.title ?? (row?.label ?? "").replace(/^#\d+: /, "");
    const says = isPull ? (mark || row ? lookOf(mark?.state ?? (row!.state as Servo.PullState)).name : "Pull request") : "Issue";
    return { ...it, mention: { isFolder: false, path: null, lines: null, name: label, tip: [title, says].filter(Boolean).join(", "), ref: { label, path, color, link } } };
  }
}
