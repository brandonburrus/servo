import { type CSSProperties, createContext, createElement, useContext } from "react";
import drawn from "../design/icons.json";
import guides from "../design/guides.json";
import logos from "../design/logos.json";
import servers from "../design/server-logos.json";
import spaces from "../design/spaces.json";
import ui from "../design/ui.json";
import work from "../design/work.json";
import { CHATS } from "../model/sidebar";
import type { Kind } from "../model/words";

const styleOf = (text: string) =>
  Object.fromEntries(
    text.split(";").filter(Boolean).map((it) => {
      const [name, value] = it.split(":") as [string, string];
      return [name.trim().replace(/-(\w)/g, (_, c: string) => c.toUpperCase()), value.trim()];
    }),
  ) as CSSProperties;

/** The canvas's own icons, as elements. Their insides come from this repository and nowhere else. */
const icons = Object.fromEntries(
  Object.entries(drawn).map(([name, svg]) => {
    const [, head, inside] = /^<svg ([^>]*)>(.*)<\/svg>$/s.exec(svg.trim())!;
    const props: Record<string, unknown> = {};
    for (const [, key, value] of head!.matchAll(/([\w-]+)="([^"]*)"/g)) {
      if (key === "style") props.style = styleOf(value!);
      else if (key === "class") props.className = value;
      else props[key!.startsWith("aria-") ? key! : key!.replace(/-(\w)/g, (_, c: string) => c.toUpperCase())] = value;
    }
    return [name, createElement("svg", { ...props, dangerouslySetInnerHTML: { __html: inside! } })];
  }),
);
export const Icon = ({ of }: { of: keyof typeof drawn }) => icons[of]!;

export function Line({ d, size = 16, stroke = 1.5, color, low = 0 }: {
  d: string; size?: number; stroke?: number; color?: string | undefined;
  /** How far the middle of the drawing is under that of its box. */
  low?: number;
}) {
  return (
    <svg
      aria-hidden width={size} height={size} viewBox={`0 ${low} 16 16`} fill="none" stroke="currentColor"
      strokeWidth={stroke} strokeLinecap="round" strokeLinejoin="round" style={{ flex: "none", color }}
    >
      <path d={d} />
    </svg>
  );
}
/** The name of an icon: one of the app, or the one that a subject has in the docs and beside its command. */
export type IconName = keyof typeof ui | keyof typeof guides;
const drawnIn: Record<IconName, string> = { ...guides, ...ui };
/** To take the whole window. */
export const WIDE = "M10 2h4v4M14 2l-4.67 4.67M2 14l4.67 -4.67M6 14h-4v-4";

export const Ui = ({ of, ...rest }: { of: IconName; size?: number; stroke?: number; color?: string }) => (
  <Line d={drawnIn[of]} {...rest} />
);

/** The colors that a workspace can have, and where the design keeps each. */
export const COLORS: Record<string, string> = {
  gray: "--p0", red: "--p5", orange: "--p8", amber: "--p6", yellow: "--p9", lime: "--p10", green: "--p7",
  teal: "--p1", cyan: "--p11", blue: "--p2", indigo: "--p12", violet: "--p3", magenta: "--p4", rose: "--p13",
};
/** An icon that a workspace can have: how it is drawn, other words for it, and how far under the middle of its box it is. */
interface Drawn { d: string; says: string; low?: number }
/** Those icons, by category. They are from Lucide, and a name that was given away once has to stay. */
export const SPACE_ICONS = spaces as unknown as { name: string; icons: Record<string, Drawn> }[];
const drawnAs = new Map(SPACE_ICONS.flatMap((it) => Object.entries(it.icons)));
export const isSpaceIcon = (name: string) => drawnAs.has(name);
/** The categories with what matches every word, in the name of the icon, in other words for it, or in the category. */
export function iconsFor(text: string) {
  const words = text.toLowerCase().split(/[\s-]+/).filter(Boolean);
  return SPACE_ICONS.map(({ name, icons }) => ({
    name, icons: Object.keys(icons).filter((it) => {
      const says = `${it.replaceAll("-", " ")} ${icons[it]!.says} ${name.toLowerCase()}`;
      return words.every((word) => says.includes(word));
    }),
  })).filter((it) => it.icons.length);
}
/** Whether every workspace is a gray folder. */
export const PlainSpaces = createContext(false);

/** One of those icons, in the color of the text around it. */
export const ListedIcon = ({ of, size }: { of: string; size: number }) => {
  const it = drawnAs.get(of)!;
  return <Line d={it.d} low={it.low ?? 0} size={size} />;
};
/** The icon that the owner gave a workspace. */
export function SpaceIcon({ icon, color, size = 16, stroke }: {
  icon: string | null; color: string | null; size?: number; stroke?: number;
}) {
  const isPlain = useContext(PlainSpaces);
  if (icon === CHATS) return <Ui of="message-circle" color="var(--dim)" size={size} {...(stroke ? { stroke } : {})} />;
  const it = (!isPlain && icon && drawnAs.get(icon)) || drawnAs.get("folder")!;
  const own = !isPlain && color && COLORS[color.toLowerCase()];
  return <Line d={it.d} low={it.low ?? 0} size={size} color={own ? `var(${own})` : "var(--dim)"} {...(stroke ? { stroke } : {})} />;
}

export const WorkIcon = ({ kind }: { kind: Kind }) => (
  <svg aria-hidden width={14} height={14} viewBox="0 0 16 16">
    <path d={work[kind]} style={kind === "mcp" ? { fill: "currentColor", stroke: "none" } : {}} />
  </svg>
);

/** In place of a logo that there is none of. */
export const NoLogo = ({ size = 14 }: { size?: number }) => <Ui of="server" size={size} stroke={1.4} color="var(--dim)" />;

/** The logo of a provider, or the stand-in for one that has none. */
export function Logo({ provider, size = 14 }: { provider: string; size?: number }) {
  const found = Object.entries(logos).find(([name]) => provider.toLowerCase().startsWith(name.toLowerCase()));
  if (!found) return provider ? <NoLogo size={size} /> : null;
  return <Mark d={found[1]} size={size} />;
}
const Mark = ({ d, size }: { d: string; size: number }) => (
  <svg aria-hidden width={size} height={size} viewBox="0 0 24 24" fill="currentColor" fillRule="evenodd" style={{ flex: "none" }}>
    <path d={d} />
  </svg>
);

/** The logo of what an MCP server is for, which `logoOf` finds, or that of MCP. */
export const ServerLogo = ({ of, size = 19 }: { of: string | null; size?: number }) => (
  <Mark d={Object.entries(servers).find(([name]) => name === of)?.[1].d ?? logos.MCP} size={size} />
);
