import { useEffect, useRef } from "react";

/** Whether a name is being typed, and not only just left by a click elsewhere. */
export const isNaming = () => document.activeElement?.classList.contains("renm") ?? false;

/** Whether the arrow keys go through the sessions of the sidebar, which keeps the keyboard then. A click there doesn't. */
export const isInList = () => document.activeElement?.matches(".side1 [data-id]:focus-visible") ?? false;

/** Changes a name in its place. Return and a click elsewhere keep it, and Escape gives `null`, as an empty name does unless there may be none. */
export function NameField({ name, label, allowsNone = false, done }: {
  name: string; label: string; allowsNone?: boolean; done: (name: string | null) => void;
}) {
  const own = useRef<HTMLInputElement>(null);
  const isDone = useRef(false);
  const end = (next: string | null) => {
    if (isDone.current) return;
    isDone.current = true;
    done(next !== null && !next.trim() && !allowsNone ? null : (next?.trim() ?? null));
  };
  useEffect(() => own.current!.select(), []);
  return (
    <input
      ref={own} type="text" className="well renm" aria-label={label} defaultValue={name} maxLength={200} autoFocus spellCheck={false}
      onBlur={(event) => end(event.target.value)} onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => {
        event.stopPropagation();
        if (event.nativeEvent.isComposing) return;
        if (event.key === "Enter") end(event.currentTarget.value);
        else if (event.key === "Escape") end(null);
        else return;
        event.preventDefault();
      }}
    />
  );
}
