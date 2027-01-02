import { drawerOf } from "./diagram";
import { languageOf } from "./diff";
import type { Kind } from "./blocks";

/** What a file shows as, when that is more than its lines. */
export type FileKind = "pdf" | "picture" | "svg" | "audio" | "video" | "table" | "notebook" | "database" | "font" | "archive" | "code" | "other";

const MEDIA: Record<string, [is: FileKind, type: string, name: string]> = {
  pdf: ["pdf", "application/pdf", "PDF"],
  png: ["picture", "image/png", "PNG"], jpg: ["picture", "image/jpeg", "JPEG"], jpeg: ["picture", "image/jpeg", "JPEG"], gif: ["picture", "image/gif", "GIF"],
  webp: ["picture", "image/webp", "WebP"], avif: ["picture", "image/avif", "AVIF"], bmp: ["picture", "image/bmp", "BMP"], ico: ["picture", "image/x-icon", "ICO"],
  heic: ["picture", "image/heic", "HEIC"], tif: ["picture", "image/tiff", "TIFF"], tiff: ["picture", "image/tiff", "TIFF"],
  svg: ["svg", "image/svg+xml", "SVG"],
  mp3: ["audio", "audio/mpeg", "MP3"], wav: ["audio", "audio/wav", "WAV"], m4a: ["audio", "audio/mp4", "M4A"], aac: ["audio", "audio/aac", "AAC"],
  ogg: ["audio", "audio/ogg", "Ogg"], opus: ["audio", "audio/ogg", "Opus"], flac: ["audio", "audio/flac", "FLAC"], aiff: ["audio", "audio/aiff", "AIFF"], aif: ["audio", "audio/aiff", "AIFF"],
  mp4: ["video", "video/mp4", "MP4"], m4v: ["video", "video/mp4", "MP4"], mov: ["video", "video/quicktime", "QuickTime"], webm: ["video", "video/webm", "WebM"],
  csv: ["table", "text/csv", "CSV"], tsv: ["table", "text/tab-separated-values", "TSV"],
  ipynb: ["notebook", "application/json", "Jupyter"],
  sqlite: ["database", "", "SQLite"], sqlite3: ["database", "", "SQLite"], db: ["database", "", "SQLite"], db3: ["database", "", "SQLite"],
  ttf: ["font", "font/ttf", "TrueType"], otf: ["font", "font/otf", "OpenType"], woff: ["font", "font/woff", "WOFF"], woff2: ["font", "font/woff2", "WOFF2"],
  zip: ["archive", "", "ZIP"], jar: ["archive", "", "JAR"], whl: ["archive", "", "Python wheel"], vsix: ["archive", "", "VS Code extension"], nupkg: ["archive", "", "NuGet package"],
  tar: ["archive", "", "TAR"], tgz: ["archive", "", "TAR, gzip"], gz: ["archive", "", "Gzip"], crate: ["archive", "", "Rust crate"], gem: ["archive", "", "Ruby gem"],
};
const endOf = (path: string) => /\.([^./]+)$/.exec(path)?.[1]?.toLowerCase() ?? "";
const mediaOf = (path: string) => (/\.tar\.gz$/i.test(path) ? MEDIA.tgz : Object.hasOwn(MEDIA, endOf(path)) ? MEDIA[endOf(path)] : undefined);

/** The type of the file, for the browser. */
export const typeOf = (path: string): string => mediaOf(path)?.[1] ?? "";
/** What people call its format. */
export const formatOf = (path: string): string => {
  const end = endOf(path);
  return mediaOf(path)?.[2] ?? (/^[a-z\d]{1,8}$/.test(end) ? `${end.toUpperCase()} file` : "File");
};

const begins = (head: Uint8Array, text: string, at = 0) => [...text].every((it, n) => head[at + n] === it.charCodeAt(0));
/**
 * What a file without lines is. Its name says it, and the first bytes have the last word where they are sure, so that what has another
 * name or none shows, too, and a text that is called `.db` is not taken for a database.
 */
export function kindOfBytes(path: string, head: Uint8Array): FileKind {
  if (begins(head, "%PDF-")) return "pdf";
  if (begins(head, "SQLite format 3\0")) return "database";
  if (begins(head, "\x89PNG") || begins(head, "GIF8") || begins(head, "\xff\xd8\xff") || (begins(head, "RIFF") && begins(head, "WEBP", 8))) return "picture";
  const is = mediaOf(path)?.[0];
  if (begins(head, "PK\x03\x04") || begins(head, "PK\x05\x06")) return "archive";
  if (begins(head, "\x1f\x8b") || begins(head, "ustar", 257)) return "archive";
  return is === "pdf" || is === "database" || is === "archive" || is === undefined ? "other" : is;
}

/** The ones of `Kind` that a whole file shows as well as a block does. Of a script, all lines are commands, so its lines say as much. */
const CODE: ReadonlySet<Kind> = new Set(["data", "records", "secret", "cron", "paper", "diff", "log", "page", "http"]);
export const showsAs = (kind: Kind | null): boolean => kind !== null && CODE.has(kind);

/** What a file is by its name alone. */
export const kindByName = (path: string): FileKind => mediaOf(path)?.[0] ?? "other";

/** What a text shows as by its name, without a look into it. */
export function kindOfText(path: string): FileKind | null {
  const is = mediaOf(path)?.[0];
  if (is === "svg" || is === "table" || is === "notebook") return is;
  return null;
}
/** The language that a block with the text of this file would have. */
export function codeOf(path: string): string | null {
  const name = path.split("/").at(-1)!.toLowerCase();
  // It is there to be read, with no values of anybody in it.
  if (/\.(?:example|sample|template|dist)$/.test(name)) return null;
  if (/^\.env(?:\.|$)|\.env$/.test(name)) return "dotenv";
  if (/^id_(?:rsa|dsa|ecdsa|ed25519)$/.test(name)) return "pem";
  const known: Record<string, string> = { ".npmrc": "npmrc", ".pypirc": "credentials", credentials: "credentials", ".netrc": "netrc", _netrc: "netrc", ".pgpass": "pgpass", ".htpasswd": "htpasswd", ".envrc": "envrc", crontab: "crontab" };
  const end = endOf(path);
  const ends: Record<string, string> = { mmd: "mermaid", mermaid: "mermaid", dot: "dot", gv: "dot", puml: "plantuml", plantuml: "plantuml", patch: "diff", diff: "diff", log: "log", http: "http", rest: "http", tex: "latex", htm: "html", html: "html", jsonl: "jsonl", ndjson: "ndjson", cron: "crontab", ovpn: "pem" };
  return (Object.hasOwn(known, name) ? known[name]! : Object.hasOwn(ends, end) ? ends[end]! : null) ?? languageOf(path);
}
/** Whether files in `language` are drawings in words. */
export const isDrawn = (language: string | null) => drawerOf(language) !== null;
