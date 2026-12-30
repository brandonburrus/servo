import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import type * as Servo from "servo-protocol";
import type { Conversation } from "../model/conversation";
import { mentionOf } from "../model/mention";
import { type Pictures, urlOf } from "../model/pictures";
import { spelled } from "../model/seen";
import { Icon } from "./icons";
import { Grow } from "./Parts";

/** What stands over the words of the message: what was marked on a page, and the pictures. The text says the other files. */
export function AttachedRow({ at }: { at: Conversation }) {
  const all = at.attached.flatMap((it) => {
    const url = urlOf(it);
    return url ? [{ it, url }] : [];
  });
  const { marks } = at;
  return (
    <Grow show={all.length + marks.length > 0}>
      <ul aria-label="Attached" style={{ display: "flex", flexWrap: "wrap", gap: 8, padding: "3px 3px 9px", margin: 0, listStyle: "none" }}>
        {marks.map((it, n) => (
          <li key={`#${it.tag}`} className="att in" title={spelled(it.name)}>
            <span className="wnum">{n + 1}</span>
            <span style={{ display: "flex", flexDirection: "column", minWidth: 0, fontSize: 13, lineHeight: "17px" }}>
              <span className="cut" style={{ fontWeight: 500 }}>{spelled(it.name)}</span>
              <span className="cut" style={{ fontSize: 12, lineHeight: "16px", color: "var(--dim)" }}>{it.note ?? it.what}</span>
            </span>
            <button type="button" className="ib xs" aria-label={`Remove ${spelled(it.name)}`} title="Remove" onClick={() => at.unmark(it)}><Icon of="X" /></button>
          </li>
        ))}
        {all.map(({ it, url }) => (
          <li key={it.tag} className="apv in">
            <button type="button" className="apb" aria-label={`Show ${spelled(it.name)}`} title={spelled(it.path ?? it.name)} onClick={() => at.opens(mentionOf(it))}>
              <img src={url} alt="" style={{ display: "block", width: "100%", height: "100%", objectFit: "cover" }} />
            </button>
            <button type="button" className="apx" aria-label={`Remove ${spelled(it.name)}`} title="Remove" onClick={() => at.detach(it)}><Icon of="X" /></button>
          </li>
        ))}
      </ul>
    </Grow>
  );
}

/** A picture of a message, small. A click shows it larger. */
export function Picture({ name, url }: { name: string; url: string | null }) {
  const [isOpen, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="pic" aria-label={`Open ${name}`} onClick={() => setOpen(true)} style={{ height: 132, background: "var(--msg)" }}>
        {url && <img src={url} alt="" style={{ display: "block", width: "100%", height: "100%", objectFit: "cover" }} />}
      </button>
      {isOpen && url && <Large name={name} url={url} close={() => setOpen(false)} />}
    </>
  );
}

/** One that Servo keeps, which has to be read first. */
export function StoredPicture({ file, pictures }: { file: Servo.AttachedFile; pictures: Pictures }) {
  const [url, setUrl] = useState(() => pictures.now(file.blob));
  useEffect(() => {
    let isHere = true;
    if (!url) void pictures.of(file.blob, file.media_type).then((it) => isHere && setUrl(it));
    return () => {
      isHere = false;
    };
  }, [file.blob]);
  return <Picture name={spelled(file.name ?? "Image")} url={url} />;
}

function Large({ name, url, close }: { name: string; url: string; close: () => void }) {
  const width = "min(760px,calc(100% - 60px))";
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    return () => before?.focus?.();
  }, []);
  return createPortal(
    <>
      <button type="button" className="veil dimv" aria-label="Close the picture" tabIndex={-1} onClick={close} />
      <div
        className="glass pal in" role="dialog" aria-modal aria-label={name}
        style={{ position: "absolute", top: "12%", left: "50%", width, marginLeft: "calc(min(760px,100% - 60px)/-2)", borderRadius: 20, padding: 8, boxSizing: "border-box", zIndex: 6 }}
      >
        <div style={{ display: "flex", alignItems: "center", padding: "0 0 6px 10px", fontSize: 13 }}>
          <span className="cut" style={{ flex: 1 }}>{name}</span>
          <button type="button" className="ib" aria-label="Close" autoFocus onClick={close}><Icon of="X" /></button>
        </div>
        <div style={{ borderRadius: 13, overflow: "hidden" }}>
          <img src={url} alt={name} style={{ display: "block", width: "100%", maxHeight: "68vh", objectFit: "contain" }} />
        </div>
      </div>
    </>,
    document.querySelector(".sv")!,
  );
}
