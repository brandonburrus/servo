import type * as Servo from "servo-protocol";
import ui from "../design/ui.json";
import type { Conversation } from "./conversation";
import type { Mention, Said } from "./mention";
import { drawingOf } from "./mentions";
import { namesOf } from "./names";
import { ADDRESS, type PullLink } from "./pull-links";
import { lookOf } from "./pulls";
import { aboutSession, listed, sessionNamed } from "./session-names";
import { Store } from "./store";

/** A pull request, an issue, or a session that a message names, by what it is called. */
export interface Ref {
  label: string;
  path: string;
  color: string;
  /** The pull request, which a card can tell more of. */
  link: PullLink | null;
  /** The ID of the session. */
  session?: string;
  /** The issue, as far as it is known. */
  issue?: { title: string; state: string };
}

const ADDRESSES = new RegExp(String.raw`(?<![\w(<])${ADDRESS}(?![\w/]|[?#&=-]\w)`, "g");
const mentionOf = (ref: Ref, tip: string): Mention => ({ isFolder: false, path: null, lines: null, name: ref.label, tip, ref });

/** What is known of a pull request or an issue beside its number. */
interface Known {
  isPull: boolean;
  state?: string | null | undefined;
  title?: string | null | undefined;
}

/** `known` as the conversation draws it, and as it stands now where that is known. */
function numbered(at: Conversation, label: string, number: number, known: Known | null, of?: PullLink): Mention {
  const isPull = !!of || !!known?.isPull;
  const { name } = at.repository;
  const link = of ?? (isPull && name ? { repository: name, number, url: `https://github.com/${name}/pull/${number}` } : null);
  const mark = link && at.pullsIn(link.repository)?.mark(link.number);
  const state = mark?.state ?? known?.state;
  const { path, color } = drawingOf(isPull, state, !state);
  const says = !isPull ? "Issue" : state ? lookOf(state as Servo.PullState).name : "Pull request";
  const issue = isPull ? {} : { issue: { title: known?.title ?? "", state: state ?? "" } };
  return mentionOf({ label, path, color, link, ...issue }, [mark?.title ?? known?.title, says].filter(Boolean).join(", "));
}

/** The session that `it` names, if there is one. */
function session(at: Conversation, it: Said): Said | null {
  const row = sessionNamed(at.desk, at.root, at.session, { path: it.path, isQuoted: !!it.isQuoted });
  if (!row) return null;
  const label = row.title ? listed(row.title) : `Session ${it.path}`;
  return { ...it, mention: mentionOf({ label, path: ui["message-circle"], color: "var(--session)", link: null, session: row.id }, aboutSession(at.desk, at.root, row)) };
}

/** `names` of a message that was sent, with its sessions, and with its pull requests and issues as Servo keeps them in `files`. */
export function sentRefs(at: Conversation, text: string, names: Said[], files: Servo.NamedFile[] = []): Said[] {
  const known = names.map((it): Said => {
    const file = it.sign === "#" && !it.isMark ? files.find((one) => one.path === `#${it.path}`) : undefined;
    return file ? { ...it, mention: numbered(at, file.path, Number(it.path), { isPull: file.kind === "pull_request", state: file.state, title: file.title }) } : it;
  });
  const sessions = namesOf(text).flatMap((it) => (it.sign === "&" ? (session(at, it) ?? []) : []));
  return sessions.length ? [...known, ...sessions].sort((a, b) => a.from - b.from) : known;
}

/** What a draft names, drawn as the conversation draws it. */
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
    const names = this.at.namedIn(text).flatMap((it): Said[] => {
      if (it.sign === "&") return this.at.inside ? [] : [session(this.at, it) ?? []].flat();
      const row = it.sign === "#" && !it.isMark && !it.mention ? this.of(it.path) : null;
      return [row ? { ...it, mention: numbered(this.at, `#${it.path}`, Number(it.path), row) } : it];
    });
    if (text.startsWith("!")) return names;
    for (const found of text.matchAll(ADDRESSES)) {
      const [url, repository, digits] = found as unknown as [string, string, string];
      const [from, to] = [found.index, found.index + url.length];
      if (names.some((it) => it.from < to && it.to > from)) continue;
      const isOwn = repository.toLowerCase() === this.at.repository.name?.toLowerCase();
      const link = { repository, number: Number(digits), url };
      names.push({ from, to, path: url, mention: numbered(this.at, `${isOwn ? "" : repository.split("/")[1]}#${digits}`, link.number, isOwn ? this.of(digits) : null, link) });
    }
    return names.sort((a, b) => a.from - b.from);
  };

  private of(number: string): Known | null {
    const row = this.known.get(number);
    return row ? { isPull: !!row.detail?.endsWith("PR"), state: row.state, title: (row.label ?? "").replace(/^#\d+: /, "") } : null;
  }
}
