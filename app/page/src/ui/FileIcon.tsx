import { memo } from "react";
import { iconOf } from "../model/file-icon";

const found = import.meta.glob<string>(
  ["/node_modules/material-icon-theme/icons/*.svg", "!/node_modules/material-icon-theme/icons/folder*.svg"],
  { eager: true, query: "?url", import: "default" },
);
const urls = new Map(
  Object.entries(found).map(([path, url]) => [/([^/]+?)(\.clone)?\.svg$/.exec(path)![1]!, url]),
);

const urlOf = (name: string) => urls.get(name) ?? urls.get("file")!;

/** Where the page finds the icon of a file in a dark and a light window. */
export function iconUrlsOf(path: string): { dark: string; light: string } {
  const { dark, light } = iconOf(path);
  return { dark: urlOf(dark), light: urlOf(light ?? dark) };
}

/** The one for the window as it is now, for a picture that is drawn elsewhere. */
export const iconUrlOf = (path: string) => iconUrlsOf(path)[document.querySelector(".sv.light") ? "light" : "dark"];

/** The icon of a file, by its path or name alone. Folders have Lucide's. */
export const FileIcon = memo(function FileIcon({ path, size = 18 }: { path: string; size?: number }) {
  const { dark, light } = iconOf(path);
  const draw = (name: string, className?: string) => (
    <img src={urlOf(name)} alt="" width={size} height={size} className={className} style={{ flex: "none" }} />
  );
  return light ? <>{draw(dark, "in-dark")}{draw(light, "in-light")}</> : draw(dark);
});
