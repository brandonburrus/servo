import type { CallKind } from "../model/calls";
import { type IconName, Ui } from "./icons";

/** What each kind of call is named, with its icon. Its color is in `app.css`. */
export const CALLS: Record<CallKind, [icon: IconName, words: string]> = {
  question: ["message-circle-question-mark", "Question"], plan: ["list-todo", "Plan"], permission: ["key-round", "Permission"],
  warning: ["triangle-alert", "Warning"], error: ["circle-x", "Error"],
};

/** What a session calls its owner for, in one icon. It looks the same wherever the session is named. */
export const CallIcon = ({ of, size = 16 }: { of: CallKind; size?: number }) => (
  <span className={`calls is-${of}`} role="img" aria-label={CALLS[of][1]} title={CALLS[of][1]}><Ui of={CALLS[of][0]} size={size} /></span>
);
