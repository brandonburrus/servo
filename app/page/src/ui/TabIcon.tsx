import guides from "../design/guides.json";
import type { Part } from "../model/conversation";
import { Line, Ui } from "./icons";

const ICONS = { Plan: "list-todo", Files: "files", Changes: "file-diff", Terminal: "terminal", Agents: "diamond", Browser: "globe", "Pull requests": "git-pull-request" } as const satisfies Record<Exclude<Part, "Workflow">, string>;

/** The icon of a part of the side panel, or that of the page of a widget. */
export const TabIcon = ({ of, size = 14 }: { of: Part | null; size?: number }) =>
  of === "Workflow" ? <Line d={guides.workflow} size={size} /> : <Ui of={of ? ICONS[of] : "widget"} size={size} />;
