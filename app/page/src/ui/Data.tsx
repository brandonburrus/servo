import { type ReactNode, type RefObject, memo, useMemo, useRef, useState } from "react";
import { type Colored, colored, inked } from "../model/colors";
import { type Fold, LEVELS, foldsOf, spread } from "../model/folds";
import { spelled } from "../model/seen";
import { LINES_MOST } from "../model/spoken";
import { Box, useCut } from "./Box";
import { Ui } from "./icons";

/** So wide a tab is in a block of code. */
const TAB = 8;
const inkOf = (line: Colored[]) => line.map((it, n) => <span key={n} style={inked(it.color)}>{it.text}</span>);
const indentOf = (line: Colored[]) => {
  let at = 0;
  for (const it of /^\s*/.exec(line.map((one) => one.text).join(""))![0]) at += it === "\t" ? TAB - (at % TAB) : 1;
  return at;
};

const Row = memo(function Row({ at, line, isOut, fold, isShut, last, flip }: {
  at: number; line: Colored[]; isOut: boolean; fold: Fold | undefined; isShut: boolean;
  /** What closes it, behind the word for what is folded. */
  last: string | null; flip: (at: number, isAll: boolean) => void;
}) {
  return (
    <div className="dln" hidden={isOut}>
      {fold && (
        <button
          type="button" className="dar" style={{ "--in": indentOf(line) } as React.CSSProperties} aria-expanded={!isShut}
          aria-label={`${isShut ? "Show" : "Hide"} ${fold.says}`} onClick={(event) => flip(at, event.altKey)}
        ><Ui of="chevron-down" size={12} /></button>
      )}
      {inkOf(line)}
      {isShut && <span className="dsh"><button type="button" className="dsay" tabIndex={-1} onClick={(event) => flip(at, event.altKey)}>{fold!.says}</button>{last}</span>}
    </div>
  );
});

/** The lines of JSON or YAML, whose parts open and close. What is deep in it begins closed. */
export function useData(code: string, language: string, own: RefObject<Element | null>) {
  const text = useMemo(() => spread(code, language), [code, language]);
  const { lines, folds, begins } = useMemo(() => {
    const folds = new Map(foldsOf(text, language).map((it) => [it.from, it]));
    // What shows at first decides what is cut, so that a part that opens takes no other away.
    const begins: number[] = [];
    const count = text.split("\n").length;
    for (let at = 0; at < count; at += 1) {
      begins.push(at);
      const it = folds.get(at);
      if (it && it.depth >= LEVELS) at = it.to;
    }
    return { lines: colored(spelled(text), language), folds, begins };
  }, [text, language]);
  const [pressed, setPressed] = useState<ReadonlyMap<number, boolean>>(new Map());
  const cut = useCut(begins.length, own);
  const isOpen = (at: number) => pressed.get(at) ?? folds.get(at)!.depth < LEVELS;
  const now = useRef({ folds, isOpen });
  now.current = { folds, isOpen };
  const flip = useMemo(() => (at: number, isAll: boolean) => {
    const { folds, isOpen } = now.current;
    const it = folds.get(at)!;
    const is = !isOpen(at);
    setPressed((was) => {
      const next = new Map(was).set(at, is);
      // With the Option key, all that is in it too.
      if (isAll) for (const one of folds.values()) if (one.from > it.from && one.to <= it.to) next.set(one.from, is);
      return next;
    });
  }, []);
  const end = cut.isCut ? begins[LINES_MOST]! : Infinity;
  let shut = -1;
  const rows: ReactNode = lines.map((line, at) => {
    const fold = folds.get(at);
    const isOut = at <= shut || at >= end;
    // A search goes to a line in it, which has to show.
    const isShut = !!fold && !cut.isSought && !isOpen(at);
    if (isShut && at > shut) shut = fold.to;
    return <Row key={at} at={at} line={line} isOut={isOut} fold={fold} isShut={isShut} last={isShut && fold.closes ? lines[fold.to]!.map((it) => it.text).join("").trim() : null} flip={flip} />;
  });
  return { rows, cut };
}

/** JSON or YAML in a block of its own. */
export function Data({ code, language, title }: { code: string; language: string; title: ReactNode }) {
  const own = useRef<HTMLFieldSetElement>(null);
  const { rows, cut } = useData(code, language, own);
  return <Box own={own} title={title} copies={() => code} className="dat" isCut={cut.isCut} foot={cut.button}><pre>{rows}</pre></Box>;
}
