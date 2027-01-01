import type { Desk } from "../model/desk";
import type { Page, Place } from "../model/place";
import { useStore } from "../model/store";
import { Ui } from "./icons";
import { useMenuKeys } from "./RowMenu";

/** The pages that are not opened often enough for a row of their own. */
export const PAGES: { is: Exclude<Page["is"], "automations" | "workflows">; name: string; icon: "brain" | "sprout" | "chart-column" }[] = [
  { is: "memory", name: "Memory", icon: "brain" }, { is: "reflection", name: "Reflection", icon: "sprout" }, { is: "usage", name: "Usage", icon: "chart-column" },
];
export const pageNamed = (is: Page["is"]) => PAGES.find((it) => it.is === is);

/** What the button across from Settings opens, above it. */
export function PagesMenu({ desk, place, isOpen, close }: { desk: Desk; place: Place; isOpen: boolean; close: () => void }) {
  const [memories, reflection] = [useStore(desk.memories), useStore(desk.reflection)];
  const keys = useMenuKeys<HTMLDivElement>(isOpen);
  const counts: Record<string, number> = { memory: memories.count, reflection: reflection.count };
  return (
    <div {...keys} className={`glass pop rf-pages ${isOpen ? "on" : ""}`} role="menu" aria-label="Pages" inert={!isOpen} style={{ outline: "none" }}>
      {PAGES.map(({ is, name, icon }) => (
        <button key={is} type="button" className="opt" role="menuitem" aria-current={place.page?.is === is ? "page" : undefined} onClick={() => { close(); place.toPage({ is }); }}>
          <Ui of={icon} size={15} stroke={1.4} color="var(--dim)" /><span style={{ flex: 1, textAlign: "left" }}>{name}</span>
          {!!counts[is] && <span className="num at-c" title="To decide">{counts[is]}</span>}
        </button>
      ))}
    </div>
  );
}
