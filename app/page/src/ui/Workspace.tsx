import { useEffect, useRef, useState } from "react";
import type { Settings } from "../model/settings";
import { short, spelled } from "../model/seen";
import { COLORS, Icon, SPACE_ICONS, SpaceIcon } from "./icons";

const COLUMNS = 10;

/** What a workspace is called and how it looks, in the settings. */
export function Workspace({ settings, root }: { settings: Settings; root: string }) {
  const space = settings.spaces.find((it) => it.root === root);
  const [isOpen, setOpen] = useState(false);
  const [text, setText] = useState("");
  const [name, setName] = useState<string | null>(null);
  const kept = useRef<string | null>(null);
  kept.current = name;
  const keep = () => {
    if (kept.current !== null && kept.current.trim() !== space?.name) settings.dress(root, { name: kept.current.trim() });
    setName(null);
  };
  const keeps = useRef(keep);
  keeps.current = keep;
  // The page can go while the field still has the keyboard.
  useEffect(() => () => {
    if (kept.current !== null) keeps.current();
  }, []);
  if (!space) return settings.isRead ? <p className="none">This workspace is not in the app any more.</p> : null;

  const color = space.color && Object.hasOwn(COLORS, space.color) ? space.color : "gray";
  const icon = space.icon && SPACE_ICONS.includes(space.icon) ? space.icon : "folder";
  const wanted = text.trim().toLowerCase().replace(/\s+/g, "-");
  const icons = SPACE_ICONS.filter((it) => it.includes(wanted));
  const bad = settings.refusal(`workspace/${root}`)?.message;
  return (
    <>
      <div className="card2">
        <label className="srow">
          <span style={{ flex: 1 }}>Name</span>
          <input
            className="well fld" type="text" maxLength={80} spellCheck={false} value={name ?? space.name}
            onChange={(event) => setName(event.target.value)} onBlur={keep}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.nativeEvent.isComposing) keep();
              else if (event.key === "Escape") setName(null);
              else return;
              event.preventDefault();
            }}
          />
        </label>
        <div className="srow">
          <span style={{ flex: 1 }}>Color</span>
          <div role="group" aria-label="Color" style={{ display: "grid", gridTemplateColumns: "repeat(7,24px)", gap: "10px 14px", padding: "4px 0" }}>
            {Object.entries(COLORS).map(([it, value]) => (
              <button
                key={it} type="button" className={`sw ${it === color ? "on" : ""}`} aria-label={it} title={it} aria-pressed={it === color}
                style={{ background: `var(${value})` }} onClick={() => settings.dress(root, { color: it })}
              />
            ))}
          </div>
        </div>
        <div className="srow">
          <span style={{ flex: 1 }}>Icon</span>
          <SpaceIcon icon={icon} color={color} size={18} />
          <button type="button" className="ch sml" aria-expanded={isOpen} onClick={() => { setOpen(!isOpen); setText(""); }}>{isOpen ? "Done" : "Change…"}</button>
        </div>
        {isOpen && (
          <div className="srow" style={{ alignItems: "flex-start" }}>
            <span style={{ flex: 1 }} />
            <div style={{ width: 366, display: "flex", flexDirection: "column", gap: 8, padding: "2px 0 4px" }}>
              <label className="well" style={{ display: "flex", alignItems: "center", gap: 7, height: 28, padding: "0 10px", borderRadius: 9 }}>
                <Icon of="FIND" />
                <input
                  autoFocus type="text" aria-label="Find an icon" placeholder="Find an icon" spellCheck={false} value={text}
                  onChange={(event) => setText(event.target.value)}
                />
              </label>
              <div
                className="scroll icos" role="group" aria-label="Icon"
                onKeyDown={(event) => {
                  const by = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -COLUMNS, ArrowDown: COLUMNS }[event.key];
                  if (!by) return;
                  event.preventDefault();
                  const all = [...event.currentTarget.children] as HTMLElement[];
                  all[all.indexOf(document.activeElement as HTMLElement) + by]?.focus();
                }}
              >
                {icons.map((it) => (
                  <button
                    key={it} type="button" className={`ic ${it === icon ? "on" : ""}`} aria-label={it.replaceAll("-", " ")} title={it.replaceAll("-", " ")}
                    aria-pressed={it === icon} onClick={() => settings.dress(root, { icon: it })}
                  >
                    <SpaceIcon icon={it} color={color} size={17} stroke={1.3} />
                  </button>
                ))}
                {!icons.length && <span style={{ gridColumn: "1 / -1", padding: "6px 4px", color: "var(--dim)" }}>No icon matches.</span>}
              </div>
            </div>
          </div>
        )}
        {bad && <div className="srow"><span className="hp bd" role="alert">{bad}</span></div>}
      </div>
      <div className="card2">
        <div className="srow">
          <span style={{ flex: 1, minWidth: 0 }}><span className="lb">Folder</span><span className="hp" style={{ overflowWrap: "anywhere" }}>{spelled(short(root))}</span></span>
          {!settings.host.isAway && <button type="button" className="ch lt" onClick={() => settings.host.reveal(root)}>Show in Finder</button>}
        </div>
      </div>
    </>
  );
}
