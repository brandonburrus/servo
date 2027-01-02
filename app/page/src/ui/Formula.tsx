import { useContext, useLayoutEffect, useRef, useState } from "react";
import { maths } from "../model/math";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { Icon } from "./icons";
import { useCopy } from "./Parts";
import { InLink } from "./Rich";

/** A formula. One that can't be read shows as it was written. */
export function Formula({ code, isBlock = false }: { code: string; isBlock?: boolean }) {
  const { isReady } = useStore(maths);
  const own = useRef<HTMLSpanElement>(null);
  const [isWrong, setWrong] = useState(false);
  const isInside = useContext(InLink);
  const [isDone, copy] = useCopy(() => code);
  useLayoutEffect(() => {
    if (!isReady) return maths.comes();
    setWrong(!maths.draw(code, own.current!, isBlock));
  }, [code, isBlock, isReady]);
  const drawn = <span ref={own} className={isBlock ? "fml scroll" : "fmi"} role="math" aria-label={spelled(code)} hidden={isWrong} />;
  const written = isWrong && <span className="c">{spelled(code)}</span>;
  if (!isBlock) return <>{drawn}{written}</>;
  return (
    <span className="fmw">
      {drawn}{written}
      {!isInside && <button type="button" className={`ib sm cbc ${isDone ? "on" : ""}`} aria-label="Copy the LaTeX" title="Copy the LaTeX" onClick={copy}><Icon of={isDone ? "CHECK" : "COPY"} /></button>}
    </span>
  );
}
