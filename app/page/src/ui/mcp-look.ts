import type { Look } from "../model/mcp-views";

/** What the standard calls a color, and what the app does. */
const COLORS: Record<string, string> = {
  "background-primary": "--sheet", "background-secondary": "--pane", "background-tertiary": "--up", "background-inverse": "--ink",
  "background-ghost": "--hov", "background-info": "--hov", "background-danger": "--del", "background-success": "--add", "background-warning": "--ask", "background-disabled": "--hov",
  "text-primary": "--ink", "text-secondary": "--dim", "text-tertiary": "--dim", "text-inverse": "--sheet", "text-info": "--blue", "text-danger": "--bad",
  "text-success": "--ok", "text-warning": "--need", "text-disabled": "--dim", "text-ghost": "--dim",
  "border-primary": "--hair", "border-secondary": "--hair", "border-tertiary": "--hair", "border-inverse": "--ink", "border-ghost": "--hair",
  "border-info": "--blue", "border-danger": "--bad", "border-success": "--ok", "border-warning": "--need", "border-disabled": "--hair",
  "ring-primary": "--accent", "ring-secondary": "--dim", "ring-inverse": "--sheet", "ring-info": "--blue", "ring-danger": "--bad", "ring-success": "--ok", "ring-warning": "--need",
};
const SIZES: Record<string, [number, number]> = {
  "text-xs": [11, 16], "text-sm": [13, 19], "text-md": [14, 21], "text-lg": [16, 24], "heading-xs": [13, 19], "heading-sm": [14, 20], "heading-md": [16, 22], "heading-lg": [18, 25],
  "heading-xl": [21, 28], "heading-2xl": [24, 32], "heading-3xl": [30, 38],
};
const FIXED: Record<string, string> = {
  "--font-weight-normal": "400", "--font-weight-medium": "500", "--font-weight-semibold": "600", "--font-weight-bold": "700",
  "--border-radius-xs": "4px", "--border-radius-sm": "6px", "--border-radius-md": "8px", "--border-radius-lg": "12px", "--border-radius-xl": "16px", "--border-radius-full": "9999px",
  "--border-width-regular": "1px", "--shadow-hairline": "0 0 0 1px rgba(0,0,0,.08)", "--shadow-sm": "0 1px 2px rgba(0,0,0,.12)", "--shadow-md": "0 4px 12px rgba(0,0,0,.16)", "--shadow-lg": "0 12px 32px rgba(0,0,0,.24)",
  ...Object.fromEntries(Object.entries(SIZES).flatMap(([name, [size, line]]) => [[`--font-${name}-size`, `${size}px`], [`--font-${name}-line-height`, `${line}px`]])),
};

/** How the app looks around `own`, in the words that views know. */
export function lookAround(own: Element, theme: Look["theme"]): Look {
  const style = getComputedStyle(own);
  const of = (name: string) => style.getPropertyValue(name).trim();
  const colors = Object.entries(COLORS).map(([name, mine]) => [`--color-${name}`, of(mine)] as const);
  return { theme, variables: { ...Object.fromEntries(colors), "--font-sans": of("--ui"), "--font-mono": of("--code"), ...FIXED } };
}
