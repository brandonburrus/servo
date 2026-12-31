import { useLayoutEffect, useRef, useState } from "react";
import { Icon, SPACE_ICONS, SpaceIcon, iconsFor } from "./icons";

const nameOf = (icon: string) => icon.replaceAll("-", " ").replace(/^./, (it) => it.toUpperCase());

/** The icons of a workspace: the categories on the left, and all icons under their headings on the right. */
export function IconPicker({ icon, color, pick }: { icon: string; color: string; pick: (icon: string) => void }) {
  const [text, setText] = useState("");
  const list = useRef<HTMLDivElement>(null);
  const groups = iconsFor(text);
  const [at, setAt] = useState(groups[0]?.name);
  const parts = () => [...list.current!.querySelectorAll<HTMLElement>("section")];
  /** The category whose icons are at the top. The last one is as high as the list, so that it gets there too. */
  const look = () => setAt(parts().filter((it) => it.offsetTop <= list.current!.scrollTop + 8).at(-1)?.dataset.name);
  // It opens where the icon is that the workspace has.
  useLayoutEffect(() => {
    const on = list.current!.querySelector<HTMLElement>(".ic.on");
    if (on) list.current!.scrollTop = Math.max(0, on.closest("section")!.offsetTop);
    look();
  }, []);
  const isFirst = useRef(true);
  useLayoutEffect(() => {
    if (isFirst.current) return void (isFirst.current = false);
    list.current!.scrollTop = 0;
    look();
  }, [text]);

  const move = (event: React.KeyboardEvent) => {
    const by = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -1, ArrowDown: 1 }[event.key];
    const from = document.activeElement as HTMLElement;
    if (!by || !from.matches(".ic")) return;
    event.preventDefault();
    const all = [...list.current!.querySelectorAll<HTMLElement>(".ic")];
    const index = all.indexOf(from);
    if (event.key === "ArrowLeft" || event.key === "ArrowRight") return all[index + by]?.focus();
    // The rows of a category can end early, so the next one is found by where it is.
    const { left, top } = from.getBoundingClientRect();
    const places = all.map((it) => ({ it, at: it.getBoundingClientRect() })).filter((it) => (it.at.top - top) * by > 1);
    const row = Math.min(...places.map((it) => Math.abs(it.at.top - top)));
    places.filter((it) => Math.abs(Math.abs(it.at.top - top) - row) < 1)
      .sort((a, b) => Math.abs(a.at.left - left) - Math.abs(b.at.left - left))[0]?.it.focus();
  };

  return (
    <div className="srow icp">
      <div className="icn" role="group" aria-label="Categories">
        {SPACE_ICONS.map(({ name }) => (
          <button
            key={name} type="button" className="opt" aria-current={name === at} disabled={!groups.some((it) => it.name === name)}
            onClick={() => {
              const part = parts().find((it) => it.dataset.name === name);
              if (part) list.current!.scrollTop = part.offsetTop;
            }}
          >
            <span className="cut">{name}</span>
          </button>
        ))}
      </div>
      <div className="icr">
        <label className="well">
          <Icon of="FIND" />
          <input autoFocus type="text" aria-label="Find an icon" placeholder="Find an icon" spellCheck={false} value={text} onChange={(event) => setText(event.target.value)} />
        </label>
        <div ref={list} className={`scroll icos ${text ? "" : "all"}`} role="group" aria-label="Icon" onScroll={look} onKeyDown={move}>
          {groups.map(({ name, icons }) => (
            <section key={name} data-name={name} aria-label={name}>
              <h4>{name}</h4>
              <div>
                {icons.map((it) => (
                  <button
                    key={it} type="button" className={`ic ${it === icon ? "on" : ""}`} aria-label={nameOf(it)} title={nameOf(it)}
                    aria-pressed={it === icon} onClick={() => pick(it)}
                  >
                    <SpaceIcon icon={it} color={color} size={17} stroke={1.3} />
                  </button>
                ))}
              </div>
            </section>
          ))}
          {!groups.length && <p>No icon matches.</p>}
        </div>
      </div>
    </div>
  );
}
