import { useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { Terminal, Terminals } from "../model/terminals";
import { useStore } from "../model/store";
import { Icon, Ui } from "./icons";
import { Beside, PickedBar } from "./PickedBar";
import { OpenLink } from "./Rich";
import { Tabs } from "./Tabs";
import { Screen } from "./screen";
import { RunFoot, ScriptIcon } from "./Launch";

export const Runs = ({ name }: { name: string }) => <span role="img" aria-label={name} style={{ display: "flex" }}><Icon of="SPIN" /></span>;

/** The owner's own shells, in the side panel. */
export function TerminalPane({ at, terminals, look }: {
  at: Conversation; terminals: Terminals;
  /** What the colors and the font follow. It is another text when they change. */
  look: string;
}) {
  const { all, shown } = useStore(terminals);
  const launch = useStore(at.launch);
  const [naming, setNaming] = useState<Terminal | null>(null);
  return (
    <div className="tpane">
      <Tabs
        label="Terminals" all="All terminals" moves={(from, to) => terminals.move(all.find((it) => String(it.id) === from)!, all.find((it) => String(it.id) === to)!)}
        tabs={all.map((it) => ({
          id: String(it.id), name: it.name, isOn: it === shown, tip: `${it.name}\nDouble-click to rename`,
          icon: launch.runOf(it) ? <ScriptIcon isLive={launch.runOf(it)!.isLive} /> : it.runs ? <Runs name="Running" /> : <Ui of="terminal" size={13} color="var(--dim)" />,
          pick: () => terminals.pick(it), close: () => terminals.close(it), keep: () => setNaming(it),
          ...(it === naming ? {
            named: (name: string | null) => {
              setNaming(null);
              if (name !== null) it.rename(name);
              terminals.pick(it);
            },
          } : {}),
        }))}
      >
        <button type="button" className="ib sm" aria-label="New terminal" title="New terminal" onClick={() => terminals.plus()}><Icon of="PLUS" /></button>
      </Tabs>
      {shown ? <Shown key={shown.id} at={at} terminals={terminals} it={shown} look={look} /> : <p className="none">No terminal open. Press + for one in this session’s folder.</p>}
    </div>
  );
}

function Shown({ at, terminals, it, look }: { at: Conversation; terminals: Terminals; it: Terminal; look: string }) {
  useStore(it);
  const open = useContext(OpenLink);
  const screen = useStore((it.drawn ??= new Screen(it, open)) as Screen);
  const own = useRef<HTMLDivElement>(null);
  const { piece, picked, isReady } = screen;
  useLayoutEffect(() => {
    own.current!.prepend(screen.element);
    return () => {
      screen.points(null);
      screen.element.remove();
    };
  }, [screen]);
  useLayoutEffect(() => screen.place(), [screen, look, isReady]);
  useEffect(() => {
    if (!terminals.wantsKeys || !isReady || it.isAsked) return;
    screen.focus();
    terminals.hasKeys();
  });
  const attach = (text: string, note?: string) => at.attachText(text, note);
  const lines = picked ? screen.selection.split("\n").length : 0;
  return (
    <>
      <div className="paper term">
        <div ref={own} className="tarea" onMouseMove={(event) => screen.points(event.buttons ? null : event.clientY)} onMouseLeave={() => screen.points(null)}>
          {piece && (
            <div className="tcover" style={{ top: piece.top, height: piece.bottom - piece.top }}>
              <button
                type="button" className="ib sm tcl" aria-label="Attach this output as context" title="Attach this output as context"
                onMouseDown={(event) => event.preventDefault()} onClick={() => attach(screen.textOf(piece))}
              ><Icon of="CLIP" /></button>
            </div>
          )}
          {picked && (
            <div className="tpick">
              <Beside top={picked.top} bottom={picked.bottom}>
                <PickedBar
                  at={at} of={null} name={lines > 1 ? `${lines} lines` : "1 line"} canAttach clear={() => screen.clear()} hint="What about it?"
                  attach={(note) => attach(screen.selection, note)}
                />
              </Beside>
            </div>
          )}
        </div>
        {it.problem && <p className="tbad" role="alert"><Icon of="CROSS" />{it.problem}</p>}
        {it.cantTake && !it.problem && <p className="tbad" role="alert"><Ui of="triangle-alert" size={14} color="var(--need)" />This shell would run several lines at once, so they wait. Copy them instead.</p>}
      </div>
      {!it.isAsked && <RunFoot terminal={it} at={at} />}
      {it.isAsked && (
        <div className="fkb" role="group" aria-label="Close the terminal">
          <span className="cut" style={{ flex: 1 }}>{it.runs ?? "A command"} is still running.</span>
          <button type="button" className="ch sml lt" data-clear autoFocus onClick={() => { it.asks(false); terminals.pick(it); }}>Keep</button>
          <button type="button" className="ch sml" onClick={() => terminals.drop(it)}>Stop and close</button>
        </div>
      )}
    </>
  );
}
