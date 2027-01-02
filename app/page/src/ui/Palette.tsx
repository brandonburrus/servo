import { flushSync } from "react-dom";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Palette as Model } from "../model/palette";
import type { Place } from "../model/place";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { CallIcon } from "./CallIcon";
import { ComingRows } from "./Coming";
import { FileIcon } from "./FileIcon";
import { Icon, SpaceIcon, Ui } from "./icons";

const LABEL = "Search sessions, files, commands and settings";

/** The field over the window that finds everything. */
export function Palette({ place, acts, close }: { place: Place; acts: Record<string, () => void>; close: () => void }) {
  const { desk } = place;
  useStore(desk);
  useStore(desk.manage);
  const [palette, setPalette] = useState<Model | null>(null);
  useEffect(() => {
    const it = new Model(place, acts);
    const before = document.activeElement as HTMLElement | null;
    setPalette(it);
    return () => {
      it.close();
      // What was chosen may have taken the keyboard by now.
      if (document.activeElement === document.body) before?.focus?.({ preventScroll: true });
    };
  }, []);
  return palette && <Field palette={palette} close={close} place={place} />;
}

function Field({ palette, close, place }: { palette: Model; close: () => void; place: Place }) {
  useStore(palette);
  const list = useRef<HTMLDivElement>(null);
  const moved = useRef(false);
  const { hits, at } = palette;
  useLayoutEffect(() => {
    if (moved.current) list.current?.querySelector(".hit.on")?.scrollIntoView({ block: "nearest" });
    moved.current = false;
  }, [at?.id]);
  const take = (hit = at) => {
    if (!hit) return;
    // What it does can look for what has the keyboard, which is not this any more.
    flushSync(close);
    hit.go();
  };
  return (
    <>
      <button type="button" className="veil dimv" aria-label="Close search" tabIndex={-1} onClick={close} />
      <div className="glass pal over" role="dialog" aria-modal aria-label="Search everything">
        <label style={{ display: "flex", alignItems: "center", gap: 11, height: 44, padding: "0 12px" }}>
          <Icon of="FINDL" />
          <input
            type="text" role="combobox" aria-expanded aria-controls="hits" aria-activedescendant={at ? `hit ${at.id}` : undefined} aria-label={LABEL} placeholder={LABEL}
            autoFocus spellCheck={false} autoCapitalize="off" autoCorrect="off" value={palette.text} style={{ fontSize: 17 }}
            onChange={(event) => {
              list.current?.scrollTo(0, 0);
              palette.type(event.target.value);
            }}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return;
              if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                moved.current = true;
                palette.move(event.key === "ArrowDown" ? 1 : -1);
              } else if (event.key === "Enter") take();
              else return;
              event.preventDefault();
            }}
          />
        </label>
        <div ref={list} id="hits" role="listbox" aria-label="What was found" className="scroll" style={{ maxHeight: "min(460px,calc(86vh - 110px))", overflow: "auto", display: "flex", flexDirection: "column" }}>
          {hits.map((it, n) => (
            <div key={it.id} style={{ display: "contents" }}>
              {hits[n - 1]?.kind !== it.kind && <h3 className="mh" style={{ paddingTop: 9 }}>{it.kind}</h3>}
              <button
                type="button" id={`hit ${it.id}`} role="option" aria-selected={it === at} tabIndex={-1} className={`hit ${it.id === at?.id ? "on" : ""}`}
                onMouseMove={() => palette.choose(it.id)} onClick={() => take(it)}
              >
                <HitIcon place={place} kind={it.kind} {...(it.icon ? { icon: it.icon } : {})} {...(it.root ? { root: it.root } : {})} {...(it.path ? { path: it.path } : {})} />
                <span className="cut" style={{ flex: "0 1 auto", maxWidth: "60%" }}>{spelled(it.name)}</span>
                <span className="cut" style={{ flex: 1, textAlign: "left", color: "var(--dim)" }}>{spelled(it.note)}</span>
                <span style={{ color: "var(--dim)", fontSize: 12 }}>{it.end}</span>
                {it.call && <CallIcon of={it.call} />}
              </button>
            </div>
          ))}
          {!hits.length && (palette.search.isBusy ? <ComingRows label="Searching what was said" as="hit" icon={16} end={40} rows={[180, 230, 150]} />
          : <p style={{ margin: 0, padding: "18px 12px", color: "var(--dim)" }}>Nothing matches.</p>)}
        </div>
      </div>
    </>
  );
}

function HitIcon({ place, kind, icon, root, path }: { place: Place; kind: string; icon?: "folder"; root?: string; path?: string }) {
  if (path) return <FileIcon path={path} />;
  if (root) {
    const space = place.desk.space(root);
    return <SpaceIcon icon={space.icon ?? null} color={space.color ?? null} />;
  }
  return <Ui of={icon ? icon : kind === "Settings" ? "sliders-horizontal" : "terminal"} color="var(--dim)" />;
}
