import { type MouseEvent, type PointerEvent, type RefObject, useState } from "react";
import { Icon, Logo } from "./icons";

/**
 * Which row of a menu is lit. The mouse and the keyboard share one, so that two never look chosen.
 * A row that scrolls under a still mouse isn't lit, since nobody pointed at it.
 */
export function useLit() {
  const [lit, setLit] = useState<string | null>(null);
  const lights = (id: string) => ({
    onFocus: () => setLit(id),
    onPointerMove: (event: PointerEvent<HTMLElement>) => {
      if (!event.movementX && !event.movementY) return;
      setLit(id);
      // The keys go on from here, unless something is being searched for.
      const at = document.activeElement;
      if (at !== event.currentTarget && at?.matches(".opt")) event.currentTarget.focus({ preventScroll: true });
    },
  });
  return { lit, setLit, lights };
}
type Lights = ReturnType<ReturnType<typeof useLit>["lights"]>;

/** The field over a menu with many choices. */
export const Search = ({ field, label, words, set }: {
  field: RefObject<HTMLInputElement | null>; label: string; words: string; set: (words: string) => void;
}) => (
  <label className="well mfind">
    <Icon of="FIND" />
    <input
      ref={field} type="text" aria-label={`Search: ${label}`} placeholder="Search" spellCheck={false} autoComplete="off" autoCorrect="off"
      value={words} onChange={(event) => set(event.target.value)}
    />
  </label>
);

/** What a group of a menu is called. The logo of a provider stands here, and not beside each of its models. */
export const Heading = ({ name, provider }: { name: string; provider?: string | undefined }) => (
  <h3 className="mh">{provider && <Logo provider={provider} size={15} />}<span className="cut">{name}</span></h3>
);

/** The line that opens the rest of a group. */
export function More({ count, isLit, lights, open }: { count: number; isLit: boolean; lights: Lights; open: () => void }) {
  const click = (event: MouseEvent<HTMLElement>) => {
    const menu = event.currentTarget.closest('[role="group"]')!;
    const rows = () => [...menu.querySelectorAll<HTMLElement>(".opt")];
    const at = rows().indexOf(event.currentTarget);
    const isByKey = event.detail === 0;
    open();
    // This line is gone then, and the keys still need a place to go on from.
    requestAnimationFrame(() => (isByKey ? rows()[at] : menu.querySelector("input") ?? rows()[at])?.focus({ preventScroll: !isByKey }));
  };
  return (
    <button type="button" className={`opt more1 ${isLit ? "hov" : ""}`} {...lights} onClick={click}><Icon of="DOWN" />{count} more</button>
  );
}
