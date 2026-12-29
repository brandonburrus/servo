import { memo } from "react";
import { iconOf } from "../model/file-icon";

const found = import.meta.glob<string>(
  ["/node_modules/material-icon-theme/icons/*.svg", "!/node_modules/material-icon-theme/icons/folder*.svg"],
  { eager: true, query: "?url", import: "default" },
);
const urls = new Map(
  Object.entries(found).map(([path, url]) => [/([^/]+?)(\.clone)?\.svg$/.exec(path)![1]!, url]),
);

/** The icon of a file, by its path or name alone. Folders have Lucide's. */
export const FileIcon = memo(function FileIcon({ path, size = 18 }: { path: string; size?: number }) {
  const { dark, light } = iconOf(path);
  const draw = (name: string, className?: string) => (
    <img src={urls.get(name) ?? urls.get("file")} alt="" width={size} height={size} className={className} style={{ flex: "none" }} />
  );
  return light ? <>{draw(dark, "in-dark")}{draw(light, "in-light")}</> : draw(dark);
});
