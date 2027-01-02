import { spelled } from "../model/seen";
import { sentence } from "../model/words";

/** A message of Servo, with what it has between backticks as code. */
export const Coded = ({ text }: { text: string }) =>
  spelled(sentence(text)).split(/`([^`\n]+)`/u).map((it, n) => (n % 2 ? <code key={n}>{it}</code> : it));

/** What is wrong and what helps, labeled as in the terminal, with both texts in one column. */
export const Told = ({ text, hint, isError = false }: { text: string; hint?: string | null | undefined; isError?: boolean }) => (
  <span className="told">
    <b style={{ color: isError ? "var(--bad)" : "var(--need)" }}>{isError ? "Error:" : "Warning:"}</b>
    <span><Coded text={text} /></span>
    {hint && <><span className="hint">Hint:</span><span className="hint"><Coded text={hint} /></span></>}
  </span>
);
