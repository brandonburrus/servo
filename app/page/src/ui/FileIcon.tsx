import { memo } from "react";
import { iconOf, iconOfLanguage } from "../model/file-icon";
import hljs from "../model/grammars";
import { Ui } from "./icons";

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

const Drawn = ({ of: { dark, light }, size }: { of: { dark: string; light?: string }; size: number }) => {
  const draw = (name: string, className?: string) => (
    <img src={urlOf(name)} alt="" width={size} height={size} className={className} style={{ flex: "none" }} />
  );
  return light ? <>{draw(dark, "in-dark")}{draw(light, "in-light")}</> : draw(dark);
};
/** The icon of a file, by its path or name alone. Folders have Lucide's. */
export const FileIcon = memo(function FileIcon({ path, size = 18 }: { path: string; size?: number }) {
  return <Drawn of={iconOf(path)} size={size} />;
});
/** What a block of code is, with the icon of its language or one of code where the theme has none. */
export const Named = memo(function Named({ language, says }: { language: string | null; says: string }) {
  const it = language === null ? null : iconOfLanguage(language);
  const drawn = it && urls.has(it.dark) ? <Drawn of={it} size={14} />
    : language && hljs.getLanguage(language) ? <Ui of={/^cron/i.test(language) ? "clock" : "code"} size={14} /> : null;
  return drawn ? <span className="cbf">{drawn}<span>{says}</span></span> : says;
});
