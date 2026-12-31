import { spelled } from "../model/seen";
import { sentence } from "../model/words";

/** What is wrong and what helps, labeled as in the terminal, with both texts in one column. */
export const Told = ({ text, hint, isError = false }: { text: string; hint?: string | null | undefined; isError?: boolean }) => (
  <span className="told">
    <b style={{ color: isError ? "var(--bad)" : "var(--need)" }}>{isError ? "Error:" : "Warning:"}</b>
    <span>{spelled(sentence(text))}</span>
    {hint && <><span className="hint">Hint:</span><span className="hint">{spelled(sentence(hint))}</span></>}
  </span>
);
