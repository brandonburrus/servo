import type { ReactNode } from "react";
import { callOf } from "../model/calls";
import type { Desk } from "../model/desk";
import type { Details } from "../model/manage";
import { plain, parse } from "../model/rich";
import { spelled } from "../model/seen";
import type { Item } from "../model/sidebar";
import { cost, effortName } from "../model/words";

/** What the card beside a row and the cards on the page with all sessions say, from the same facts. */
export interface About {
  state: string;
  command: string | null;
  text: string | null;
  isOwner: boolean;
  isWorktree: boolean;
  files: number;
  adds: string;
  dels: string;
  runs: string;
  model: string;
  effort: string;
  cost: string;
  context: number | null;
}

const many = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

export function aboutOf(desk: Desk, item: Item, details: Details | null): About {
  const row = desk.row(item.id);
  const card = details?.card ?? null;
  const ask = details?.ask ?? null;
  const agents = row?.running?.agents ?? 0;
  const jobs = card?.jobs ?? 0;
  const changes = card?.changes;
  const said = card?.text;
  const state =
    item.state === "needsYou" ? ask?.title ?? item.line ?? "Needs you"
    : item.state === "working" ? row?.running?.line ?? "Working"
    : item.mark === "paused" ? callOf(item, details, undefined).title
    : item.mark === "failed" ? item.line || "Failed" : "Finished";
  return {
    state: spelled(state), command: item.state === "needsYou" ? (ask?.command ?? null) : null,
    text: item.state === "needsYou" || !said?.text ? null : parse(said.text).children.map(plain).join(" "),
    isOwner: said?.from === "user",
    isWorktree: !!row?.root && row.cwd !== row.root && !row.cwd.startsWith(`${row.root}/`),
    files: changes?.files ?? 0, adds: changes?.added ? `+${changes.added}` : "", dels: changes?.removed ? `−${changes.removed}` : "",
    runs: [agents && many(agents, "agent"), jobs && many(jobs, "job")].filter(Boolean).join(" and "),
    model: card ? desk.manage.modelName(card.model) : "", effort: card?.effort ? effortName(card.effort) : "",
    cost: card?.cost == null ? "" : cost(card.cost), context: card?.context ?? null,
  };
}

export const countOf = many;
export const Tone = ({ of, children }: { of: "ok" | "bad"; children: ReactNode }) => <span style={{ color: `var(--${of})` }}>{children}</span>;
