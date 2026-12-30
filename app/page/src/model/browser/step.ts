/** One line of the `browser` command, read. */
export type Step =
  | { do: "open"; address: string; isNew: boolean }
  | { do: "read"; all: boolean; find?: string; from?: string }
  | { do: "click" | "hover"; ref: string }
  | { do: "select"; ref: string; option: string }
  | { do: "type"; ref: string; text: string; clear: boolean; enter: boolean }
  | { do: "press"; key: string }
  | { do: "scroll"; to: string }
  | { do: "wait"; text?: string; gone?: string; address?: string; idle: boolean; timeout: number }
  | { do: "picture"; ref?: string; full: boolean }
  | { do: "console"; errors: boolean }
  | { do: "network"; id?: string; failed: boolean }
  | { do: "size"; size: [number, number] | null }
  | { do: "back" | "forward" | "reload" | "tabs" }
  | { do: "close"; tab?: string }
  | { do: "eval"; script: string }
  | { do: "upload"; ref: string; files: string[] }
  | { do: "hand-over"; why: string };

/** The line was used wrongly. */
export class Misused extends Error {}

const WAIT = { usual: 10, most: 120 };

interface Shape {
  usage: string;
  /** Options, and whether each has a value. */
  options?: Record<string, boolean>;
  /** How many words it takes, at least and at most. */
  words: [number, number];
}

const SHAPES: Record<Step["do"], Shape> = {
  open: { usage: "open <address> [--new]", options: { new: false }, words: [1, 1] },
  read: { usage: "read [--all] [--find TEXT] [--from REF]", options: { all: false, find: true, from: true }, words: [0, 0] },
  click: { usage: "click <ref>", words: [1, 1] },
  hover: { usage: "hover <ref>", words: [1, 1] },
  select: { usage: "select <ref> <option>", words: [2, 2] },
  type: { usage: "type <ref> <text> [--clear] [--enter]", options: { clear: false, enter: false }, words: [2, 2] },
  press: { usage: "press <key>", words: [1, 1] },
  scroll: { usage: "scroll <ref>|up|down", words: [1, 1] },
  wait: {
    usage: "wait --text T | --gone T | --address A | --idle [--timeout S]",
    options: { text: true, gone: true, address: true, idle: false, timeout: true }, words: [0, 0],
  },
  picture: { usage: "picture [<ref>] [--full]", options: { full: false }, words: [0, 1] },
  console: { usage: "console [--errors]", options: { errors: false }, words: [0, 0] },
  network: { usage: "network [<id>] [--failed]", options: { failed: false }, words: [0, 1] },
  size: { usage: "size <width>x<height>|full", words: [1, 1] },
  back: { usage: "back", words: [0, 0] },
  forward: { usage: "forward", words: [0, 0] },
  reload: { usage: "reload", words: [0, 0] },
  tabs: { usage: "tabs", words: [0, 0] },
  close: { usage: "close [<tab>]", words: [0, 1] },
  eval: { usage: "eval <script>", words: [1, 1] },
  upload: { usage: "upload <ref> <file>...", words: [2, 50] },
  "hand-over": { usage: "hand-over <why>", words: [1, 1] },
};

export const USAGE = Object.values(SHAPES).map((it) => `browser ${it.usage}`).join("\n");

/** What follows `browser` on the line. After `--` nothing is an option. */
export function stepOf(args: string[]): Step {
  const [name = "", ...rest] = args;
  const shape = Object.hasOwn(SHAPES, name) ? SHAPES[name as Step["do"]] : undefined;
  if (!shape) throw new Misused(name ? `there is no \`browser ${name}\`` : `usage:\n${USAGE}`);
  const wrong = (why: string) => new Misused(`${why}\nusage: browser ${shape.usage}`);
  const words: string[] = [];
  const given: Record<string, string | true> = {};
  for (let at = 0; at < rest.length; at += 1) {
    const it = rest[at]!;
    if (it === "--") {
      words.push(...rest.slice(at + 1));
      break;
    }
    if (!it.startsWith("--")) {
      words.push(it);
      continue;
    }
    const [, option = "", value] = /^--([^=]*)(?:=([\s\S]*))?$/.exec(it)!;
    const takes = shape.options && Object.hasOwn(shape.options, option) ? shape.options[option] : undefined;
    if (takes === undefined) throw wrong(`\`${it}\` is not an option of it. Text that starts with -- goes after \`--\``);
    if (!takes && value !== undefined) throw wrong(`--${option} takes no value`);
    const own = takes ? (value ?? rest[++at]) : true;
    if (own === undefined || own === "") throw wrong(`--${option} needs a value`);
    given[option] = own;
  }
  const [least, most] = shape.words;
  if (words.length < least) throw wrong("something is missing");
  if (words.length > most) throw wrong("there is too much. Text with spaces needs quotes");
  const text = (option: string) => given[option] as string | undefined;
  const [first = "", second = ""] = words;
  switch (name as Step["do"]) {
    case "open": return { do: "open", address: first, isNew: "new" in given };
    case "read": return { do: "read", all: "all" in given, find: text("find"), from: text("from") };
    case "click": case "hover": return { do: name as "click", ref: first };
    case "select": return { do: "select", ref: first, option: second };
    case "type": return { do: "type", ref: first, text: second, clear: "clear" in given, enter: "enter" in given };
    case "press": return { do: "press", key: first };
    case "scroll": return { do: "scroll", to: first };
    case "wait": {
      const what = ["text", "gone", "address", "idle"].filter((it) => it in given);
      if (what.length !== 1) throw wrong("it waits for one thing");
      const timeout = Number(text("timeout") ?? WAIT.usual);
      if (!(timeout > 0 && timeout <= WAIT.most)) throw wrong(`--timeout is in seconds, at most ${WAIT.most}`);
      return { do: "wait", text: text("text"), gone: text("gone"), address: text("address"), idle: "idle" in given, timeout };
    }
    case "picture": {
      if (words.length && "full" in given) throw wrong("it is of one thing or of the whole page");
      return { do: "picture", ref: words[0], full: "full" in given };
    }
    case "console": return { do: "console", errors: "errors" in given };
    case "network": return { do: "network", id: words[0], failed: "failed" in given };
    case "size": {
      if (first === "full") return { do: "size", size: null };
      const [, width, height] = /^(\d+)x(\d+)$/.exec(first) ?? [];
      const size: [number, number] = [Number(width), Number(height)];
      if (!size.every((it) => it >= 100 && it <= 4000)) throw wrong("a size is such as 390x844, from 100 to 4000");
      return { do: "size", size };
    }
    case "back": case "forward": case "reload": case "tabs": return { do: name as "back" };
    case "close": return { do: "close", tab: words[0] };
    case "eval": return { do: "eval", script: first };
    case "upload": return { do: "upload", ref: first, files: words.slice(1) };
    case "hand-over": return { do: "hand-over", why: first };
  }
}
