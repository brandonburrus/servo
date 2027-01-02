import type * as Servo from "servo-protocol";
import { daysOld, isOld } from "./browser/age";
import { flowTitle } from "./flows";
import { type Range, hasHidden, short, spelled, spelledWith } from "./seen";
import { capital, sentence, sized } from "./words";
import { HERE } from "./system";

export interface Choice {
  kind: "no" | "always" | "session" | "once";
  name: string;
  /** What it lets happen, when its name alone does not say that. */
  detail?: string | undefined;
  answer: Servo.Answer;
}

/** What `This session` and `Always` allow from now on. */
export interface Rule {
  pattern: Servo.PermissionPattern;
  permission: Servo.PermissionId;
  /** Which parts of the question it is for, counted from 0. */
  items: number[];
}

export interface Question {
  id: Servo.QuestionId;
  choices: string[];
  /** What is said of each choice, in their order, and empty where nothing is. */
  notes: string[];
  /** The choices that start picked. */
  picked: string[];
  takesSeveral: boolean;
  /** Whether what the owner writes in the field is an answer. */
  takesWords: boolean;
  /** Whether the owner can say something beside their choice. */
  takesComment: boolean;
  allowsBlank: boolean;
  /** The choice that the model recommends, counted from 0. */
  recommended: number | null;
  /** The choice that is in view first, counted from 0. */
  first: number;
  /** What each choice would look like, in their order, and empty where nothing is. Empty when none has any. */
  previews: string[];
  /** What is asked, as Markdown, when the model says that it is. Its notes and previews are Markdown then too. */
  words: string | null;
}
/** One of several questions that are asked together. */
export interface Step extends Question {
  title: string;
  text: string;
}

/** Something that waits for the owner, as its card shows it. */
export interface Ask {
  order: number;
  title: string;
  reasons: string[];
  /** What a long question has to say before it asks, as Markdown, and what it says after. `title` is then what it asks. Where that is not known, `before` is all of it. */
  tells?: { before: string; after: string };
  /** The whole command, with everything in it visible. */
  command?: string;
  page?: string;
  /** All that would be saved or turned on, in its parts. */
  sheet?: { title: string; path: string[]; sections: Servo.QuestionSection[] };
  /** The workflow that would start. */
  flow?: Servo.WorkflowStart;
  /** What there is to know before answering, as Servo lays it out. */
  lines?: Servo.QuestionLine[];
  /** Its answers as buttons, when each is known. */
  bar?: Bar;
  warning?: string;
  /** What is wrong with the browser that it is about. */
  old?: string;
  /** The parts of `command` or `page` that deserve a second look. */
  marks: Range[];
  /** From left to right. `No` is first. */
  choices: Choice[];
  question?: Question;
  /** The questions, when it is several. `question` then only names all of them. */
  steps?: Step[];
  /** The model goes on without the answer, so it stays closed until the owner opens it. */
  isLater?: boolean;
  rules: Rule[];
  ports?: number[];
  /** The folder that it runs in. */
  dir?: string;
  /** The sandbox stopped it, and it wants to run again with more access. */
  isRerun?: boolean;
}

/** The answers to whether a widget may be on, in the words that Servo has for them. */
export interface Bar {
  no: string;
  /** Asks again, with the program of the widget or with what changed in it. */
  look: string | null;
  yes: string[];
}
const NOS = ["No", "Keep it off"];
const LOOKS: Record<string, string> = { "Look at the program": "Show the program", "Look at the changes": "Show the changes" };
const YES = "Turn it on";
const YESES = [YES, "Turn it on without your messages"];
/** What the button for `look` says. */
export const lookName = (look: string) => LOOKS[look] ?? look;

function barOf(choices: string[]): Bar | null {
  const no = choices.find((it) => NOS.includes(it));
  const look = choices.find((it) => it in LOOKS) ?? null;
  const yes = choices.filter((it) => YESES.includes(it));
  if (!no || !yes.includes(YES) || choices.length !== 1 + (look ? 1 : 0) + yes.length) return null;
  // What gives the most stands last, where the button of its kind is on every card.
  return { no, look, yes: yes.reverse() };
}
/** The widget that a question with such answers is about. */
export const widgetIn = (ask: Ask): string | null => (ask.bar && /^Turn on (\S+?)(?: again)?\?$/u.exec(ask.title)?.[1]) || null;

type Ran = (call: Servo.CallId) => Servo.CommandBlock | undefined;

/** The card for `block`. `ran` finds the command that it is about. */
export function askOf(block: Servo.Block, ran: Ran): Ask | null {
  const call = (id: Servo.CallId | null | undefined) => (id == null ? undefined : ran(id));
  switch (block.kind) {
    case "question": return asked(block);
    case "permission": return permission(block, call(block.call_id));
    case "sandbox": return rerun(block, call(block.call_id));
    case "grant": return grant(block, call(block.call_id));
    default: return null;
  }
}

const empty = (order: number, title: string): Ask => ({
  order, title, reasons: [], marks: [], choices: [], rules: [],
});
const unique = <T>(all: T[]): T[] => {
  const seen = new Set<string>();
  return all.filter((it) => {
    const key = JSON.stringify(it);
    return !seen.has(key) && seen.add(key);
  });
};
const oneLine = (text: string) => spelled(text).replaceAll("\n", " ");

function asked(it: Servo.BlockCommon & Servo.QuestionBlock): Ask {
  const isMarkdown = !!it.markdown && !it.asks;
  // Servo has the sentence that stands for a long one on one line.
  const ask = empty(it.order, spelled((isMarkdown && it.text) || it.question));
  if (it.agent) ask.reasons.push(`Agent ${spelled(it.agent.id)} (${spelled(it.agent.label)})`);
  if (it.workflow) ask.reasons.push(`Asked by the workflow ${flowTitle(it.workflow)}`);
  else if (it.title && it.title !== it.question && !it.steps?.length) ask.reasons.push(spelled(it.title));
  const tells = isMarkdown ? null : tellsOf(it);
  if (tells) Object.assign(ask, tells);
  if (it.warning) ask.warning = spelled(it.warning);
  const choices = it.choices ?? [];
  ask.question = { ...questionOf(it.question_id, it), allowsBlank: !!it.allow_blank };
  if (it.later) ask.isLater = true;
  if (it.steps?.length) {
    ask.steps = it.steps.map((one) => ({ ...questionOf(it.question_id, one), title: spelled(one.title), text: spelled(one.question) }));
    ask.question.takesWords = false;
  }
  if (it.page) Object.assign(ask.question, { takesSeveral: false, picked: [], takesWords: false });
  // The field shows what is typed in it, and a secret is not to be shown.
  if (it.secret) ask.reasons.push("This app cannot hide what you type. Answer it in a terminal");
  if (it.lines?.length) ask.lines = it.lines;
  const bar = it.multiple ? null : barOf(choices);
  if (bar) {
    ask.bar = bar;
    if (ask.lines?.some((line) => line.type === "row" && line.widget)) ask.reasons.push("Servo made this widget. This is what it shows");
  }
  const { page } = it;
  const isWhole = !page || areDrawn(page.sections);
  if (page && isWhole) ask.sheet = { title: page.about, path: page.path, sections: page.sections };
  if (!isWhole || !areKnown(ask.lines ?? [])) {
    // What it asks for is not all known, so only the choice that changes nothing is left. A page has it last.
    const no = it.page ? choices.length - 1 : choices.findIndex((one) => NOS.includes(one));
    ask.question.choices = choices.filter((_, n) => n === no);
    ask.question.notes = ask.question.notes.filter((_, n) => n === no);
    delete ask.bar;
    delete ask.lines;
    ask.reasons.push("This app is too old to show all of it. Answer it in a terminal");
  }
  return ask;
}

/** A question longer than this is not read as one line. */
const LONG = 240;
/** Whether `words` need more than the line that is the title of a card. */
export const isLong = (words: string) => words.length > LONG || words.includes("\n");
/**
 * A long question in its parts: what it asks, when that is the sentence on its last line, and all that stands before it. The
 * first is the title of its card, so that it is in view however much there is to read.
 */
export function partsOf(words: string): { asks: string | null; before: string } {
  const at = words.lastIndexOf("\n") + 1;
  const last = words.slice(at).trim();
  const asks = at > 0 && last.length <= LONG && last.endsWith("?") && !/^([-*+>|#]|\d+[.)])\s?/u.test(last);
  return asks ? { asks: last, before: words.slice(0, at).trim() } : { asks: null, before: words };
}
/** Whether only the card of `ask` shows all that it asks. */
export const hasMore = (ask: Ask) => !!ask.tells || isLong(ask.question?.words ?? "");
function tellsOf({ question, asks }: Servo.QuestionBlock): Pick<Ask, "title" | "tells"> | null {
  if (!isLong(question.trim())) return null;
  // What is asked can also stand in what the question quotes, and Servo takes the last that it wrote itself.
  const at = asks ? question.lastIndexOf(asks) : -1;
  if (at < 0) return { title: spelled(question), tells: { before: spelled(question), after: "" } };
  return { title: spelled(asks!), tells: { before: spelled(question.slice(0, at).trim()), after: spelled(question.slice(at + asks!.length).trim()) } };
}

function questionOf(id: Servo.QuestionId, it: Servo.QuestionStep | Servo.QuestionBlock): Question {
  const choices = it.choices ?? [];
  const recommended = it.recommended ?? null;
  return {
    id, choices, recommended, first: it.first || recommended || 0, takesSeveral: !!it.multiple,
    notes: choices.map((_, n) => {
      const said = [it.groups?.[n], it.about?.[n], it.details?.[n]];
      return said.filter((one) => !!one).map((one) => spelled(one!)).join(" · ");
    }),
    picked: it.multiple ? choices.filter((_, n) => it.picked?.includes(n)) : [],
    takesWords: !it.only_choices && !it.secret && (!choices.length || !!it.own_words),
    takesComment: "workflow" in it && !!it.workflow && choices.length > 0 && !it.only_choices && !it.multiple,
    allowsBlank: false,
    words: it.markdown && !it.asks ? spelled(it.question).trim() : null,
    previews: it.previews?.some(Boolean) ? choices.map((_, n) => it.previews![n] ?? "") : [],
  };
}

/** Whether this version draws all that is in `sections`. A yes to what it leaves out would be a yes to something unseen. */
export const areDrawn = (sections: Servo.QuestionSection[]) =>
  sections.every(({ lines }) => lines.every((it) => ["field", "text", "note", "added", "removed"].includes(it.type)));

/** Whether this version can show each of `lines` whole. */
export const areKnown = (lines: Servo.QuestionLine[]) =>
  lines.every((it) => ["field", "text", "note", "added", "removed"].includes(it.type) || (it.type === "row" && it.row.every((one) => one.kind !== "unknown")));

/** The program of a widget, or what changed in it, or `null` when this version can't show all that there is to know. */
export function linesOfPage({ lines, sections }: Servo.WidgetOffer): string | null {
  return areKnown(lines) ? (laidOut(sections)?.trim() ?? null) : null;
}

/** Only Servo's own titles start at the edge, so that no text in `sections` can pass for one. */
function laidOut(sections: Servo.QuestionSection[]): string | null {
  let text = "";
  const add = (line: string, sign = "  ") => {
    for (const part of spelled(line).split("\n")) text += `\n${sign}${part}`;
  };
  for (const section of sections) {
    text += `\n\n${oneLine(section.title)}`;
    for (const line of section.lines) {
      switch (line.type) {
        case "field": add(`${line.name}: ${line.value}`); break;
        case "text":
        case "note": add(line.text); break;
        case "added": add(line.text, "  + "); break;
        case "removed": add(line.text, "  - "); break;
        default: return null;
      }
    }
  }
  return text;
}

function permission(
  it: Servo.BlockCommon & Servo.PermissionBlock, call: Servo.CommandBlock | undefined,
): Ask {
  const items = it.items ?? [];
  const said = call?.description ? spelled(call.description) : null;
  const view = it.view && `Let the “${spelled(it.view.title)}” view run this?`;
  const ask = empty(it.order, view ?? said ?? (it.rerun ? "Run the command again" : "Run a command"));
  const places = items.flatMap(({ start, end }) =>
    start != null && end != null && start <= end ? [{ from: start, to: end }] : [],
  );
  const shown = spelledWith(it.line, places);
  ask.command = shown.text;
  ask.marks = shown.marks;
  const { reasons } = ask;
  const cause = items.length === 1 ? items[0]!.cause : null;
  if (cause?.type === "start") {
    // It is about what would begin, not about the line that begins it.
    const { workflow: flow } = cause;
    ask.title = flow ? `Start the workflow ${flowTitle(flow.workflow)}?` : spelled(cause.question);
    delete ask.command;
    ask.marks = [];
    if (flow) {
      ask.flow = flow;
      if (flow.warning) ask.warning = spelled(sentence(flow.warning));
      if (flow.description) reasons.push(spelled(sentence(flow.description)));
    } else ask.page = cause.about.map(spelled).join("\n");
  }
  if (it.agent) reasons.push(`Agent ${spelled(it.agent.id)} (${spelled(it.agent.label)})`);
  const dir = it.shell?.dir ?? it.agent?.dir ?? call?.dir;
  if (dir) {
    ask.dir = dir;
    reasons.push(`In ${spelled(short(dir))}`);
  }
  if (it.shell) reasons.push(`In the shell ${spelled(it.shell.name)}`);
  if (it.unreadable) reasons.push(`Servo could not read all of it: ${spelled(it.unreadable)}`);
  for (const item of cause?.type === "start" ? [] : items) {
    const why = because(item.cause);
    if (item.kind === "file" && item.path) {
      const does = item.access === "write" ? "writes" : "reads";
      reasons.push(`It ${does} ${spelled(short(item.path))}. ${why}`);
    } else reasons.push(why);
  }
  ask.reasons = unique(reasons);

  const answer = (answer: Servo.PermissionAnswer): Servo.Answer => ({
    answer, permission_id: it.permission_id,
  });
  const no: Choice = { kind: "no", name: "No", answer: answer({ deny: { reason: null } }) };
  const once: Choice = { kind: "once", name: "Once", answer: answer("once") };
  // An answer that outlasts the line needs a glob for every part of it, which the owner can read.
  const globs = items.flatMap((item): Servo.PermissionPattern[] =>
    item.suggested && !hasHidden(item.suggested)
      ? [{ access: item.access ?? null, kind: item.kind, pattern: item.suggested }]
      : [],
  );
  if (it.unreadable || !globs.length || globs.length !== items.length) {
    ask.choices = ask.flow ? [{ ...no, name: "Cancel" }, { ...once, name: "Start" }] : [no, once];
    return ask;
  }
  const kept = unique(globs);
  const detail = kept.map((glob) => glob.pattern).join(", ");
  const session: Choice = {
    kind: "session", name: "This session", detail, answer: answer({ session: kept }),
  };
  const always: Choice = {
    kind: "always", name: "Always", detail, answer: answer({ always: kept }),
  };
  ask.choices = items.every(canBeAlways) ? [no, always, session, once] : [no, session, once];
  if (ask.flow) {
    // Its name is all that is kept, and this card has it.
    always.name = `Always allow ${flowTitle(ask.flow.workflow)}`;
    ask.choices = [{ ...no, name: "Cancel" }, always, { ...once, name: "Start" }];
    return ask;
  }
  ask.rules = kept.map((pattern) => ({
    pattern, permission: it.permission_id,
    items: globs.flatMap((glob, at) => (JSON.stringify(glob) === JSON.stringify(pattern) ? [at] : [])),
  }));
  return ask;
}

/** Whether an entry in the owner's config can settle it. */
const canBeAlways = (item: Servo.PermissionItem) =>
  item.kind === "command" && item.suggested != null &&
  (item.cause.type === "mode" || item.cause.type === "reviewer" || item.cause.type === "start");

export const lead = ({ pattern }: Rule) =>
  pattern.kind !== "file" ? "From now on, allow"
  : `From now on, allow ${pattern.access === "write" ? "writing" : "reading"}`;

/** What a rule covers when `glob` stands in it. */
export function covers({ pattern }: Rule, glob: string): string {
  if (/[*?[{]/.test(glob)) return "This covers everything that it matches.";
  // Anything may follow the glob of a command.
  return pattern.kind === "file"
    ? "This covers only this file."
    : "This covers every command that starts with it.";
}

/** The answer of `choice` when the owner wrote `globs` in place of those of the rules. */
export function answerWith(ask: Ask, choice: Choice, globs: string[]): Servo.Answer {
  const permission = ask.rules[0]?.permission;
  if (!permission || globs.length !== ask.rules.length) return choice.answer;
  const patterns = unique(ask.rules.map((rule, at) => ({ ...rule.pattern, pattern: globs[at]!.trim() })));
  if (choice.kind === "session") return { answer: { session: patterns }, permission_id: permission };
  if (choice.kind === "always") return { answer: { always: patterns }, permission_id: permission };
  return choice.answer;
}

/** Whether the model can be told why `ask` is refused. */
export const takesReason = ({ choices: [no] }: Ask): boolean => no?.kind === "no" && "permission_id" in no.answer;
/** The answer `no` with what the owner has to say to the model. */
export function refusedWith(no: Choice, words: string): Servo.Answer {
  const reason = words.trim();
  return reason && "permission_id" in no.answer ? { ...no.answer, answer: { deny: { reason } } } : no.answer;
}

export function because(cause: Servo.PermissionCause): string {
  const from = (source: string | null | undefined) =>
    !source ? "" : source === "-c" ? " from -c" : ` in ${spelled(short(source))}`;
  switch (cause.type) {
    case "entry": return `Asked by the entry “${spelled(cause.entry)}”${from(cause.source)}`;
    case "mode": return `Asked by the mode ${capital(cause.mode)}${from(cause.source)}`;
    case "guard": return sentence(spelled(cause.reason));
    case "reviewer": {
      const reason = spelled(cause.reason);
      if (cause.failed) return `The permission reviewer could not check it: ${reason}`;
      const before =
        cause.flagged <= 1 ? ""
        : cause.flagged === 2 ? ", after 1 other command"
        : `, after ${cause.flagged - 1} other commands`;
      return `Flagged by the permission reviewer${before}: ${reason}`;
    }
    default: return "Asked by a permission rule";
  }
}

function grant(
  it: Servo.BlockCommon & Servo.GrantBlock, call: Servo.CommandBlock | undefined,
): Ask {
  const { request } = it;
  const choice = (kind: Choice["kind"], name: string, decision: Servo.GrantDecision): Choice => ({
    kind, name, answer: { decision, grant_id: it.grant_id },
  });
  const no = choice("no", "No", "deny");
  const once = choice("once", "Once", "once");
  const lasting = [
    no, choice("always", "Always in this project", "project"), choice("session", "This session", "session"), once,
  ];
  switch (request.type) {
    case "listen": return listens(it, request, call, lasting);
    case "site": {
      const ask = empty(it.order, `Open ${spelled(request.site)}?`);
      ask.page = spelled(request.address);
      ask.reasons = ["Servo can read, click and type there. What it reads goes to your model."];
      if (isOld()) ask.old = `The browser is ${daysOld()} days old. Security holes fixed since then are still open in it.`;
      ask.choices = lasting;
      return ask;
    }
    case "script": {
      const ask = empty(it.order, `Run a script on ${spelled(request.site)}?`);
      ask.page = spelled(request.script);
      ask.reasons = ["It can do there whatever you can do on the page, with your sign-ins."];
      ask.choices = [no, once];
      return ask;
    }
    case "upload": {
      const { files } = request;
      const ask = empty(it.order, `Give ${files.length === 1 ? "a file" : `${files.length} files`} to ${spelled(request.site)}?`);
      ask.page = files.map((file) => spelled(short(file))).join("\n");
      ask.reasons = ["The site can keep what it is given."];
      ask.choices = [no, once];
      return ask;
    }
    case "page_site": {
      const ask = empty(it.order, `Let “${spelled(request.page)}” load from ${spelled(request.site)}?`);
      ask.page = `https://${spelled(request.site)}`;
      ask.reasons = ["The page can also send there whatever is on it."];
      ask.choices = [no, { ...once, name: "Yes, for this page" }];
      return ask;
    }
    case "download": {
      const { size } = request;
      const ask = empty(it.order, `Download ${spelled(request.name)}?`);
      ask.page = spelled(request.address);
      ask.reasons = [
        `${size == null ? "From" : `${sized(size)} from`} ${spelled(request.site)}. It goes into this session’s own folder, marked as downloaded.`,
        ...(size == null ? ["Its size isn’t known, and Servo stops at 500 MB."] : []),
      ];
      ask.choices = [no, { ...once, name: "Allow" }];
      return ask;
    }
    default: {
      // What it lets happen is not known, so nobody can allow it here.
      const ask = empty(it.order, "Something that this app is too old to show");
      return { ...ask, reasons: ["Answer it in a terminal, or update the app"], choices: [no] };
    }
  }
}

function listens(
  it: Servo.BlockCommon & Servo.GrantBlock, { ports, command }: Extract<Servo.GrantRequest, { type: "listen" }>,
  call: Servo.CommandBlock | undefined, choices: Choice[],
): Ask {
  const named =
    ports.length > 1
      ? `ports ${ports.slice(0, -1).join(", ")} and ${ports.at(-1)}`
      : `port ${ports[0] ?? "?"}`;
  const ask = empty(it.order, `Let this job listen on ${named}?`);
  ask.command = spelled(command);
  ask.ports = ports;
  if (it.agent) ask.reasons.push(`Agent ${spelled(it.agent.id)} (${spelled(it.agent.label)})`);
  const dir = it.agent?.dir ?? call?.dir;
  if (dir) ask.reasons.push(`In ${spelled(short(dir))}`);
  ask.reasons.push(`Programs on ${HERE} can then connect to it`);
  ask.choices = choices;
  return ask;
}

/** The most parts of a grant that a card names. A longer one can't be taken unread. */
const MOST_GRANTS = 8;
const MOST_DENIALS = 4;

function rerun(
  it: Servo.BlockCommon & Servo.SandboxBlock, call: Servo.CommandBlock | undefined,
): Ask {
  const { detail } = it;
  const ask = empty(it.order, call?.description ? spelled(call.description) : "Run a command");
  ask.isRerun = true;
  if (call) ask.command = spelled(call.command);
  if (call?.dir) ask.reasons.push(`In ${spelled(short(call.dir))}`);
  if (detail.denials.length || detail.exit_code != null) {
    const denied = detail.denials
      .slice(0, MOST_DENIALS)
      .map((one) => `${spelled(one.operation)} ${spelled(short(one.target))}`);
    const more = detail.denials.length - denied.length;
    if (more > 0) denied.push(`and ${more} more`);
    ask.reasons.push(`The sandbox refused: ${denied.join(", ")}`);
    ask.reasons.push("Running it again does twice what it already did");
  } else {
    ask.reasons.push("It reads a secret, which the sandbox blocks");
  }
  const answer = (decision: Servo.ApprovalDecision): Servo.Answer => ({
    approval_id: it.approval_id, decision,
  });
  ask.choices = [{ kind: "no", name: "No", answer: answer("deny") }];
  if (detail.grant) {
    const allowed = named(detail.grant);
    if (allowed)
      ask.choices.push({
        kind: "once", name: "Once, and allow this", detail: allowed, answer: answer("allow_once"),
      });
    else ask.reasons.push("What it asks for is too long to show");
  }
  // A run with no sandbox would get around the rule that denied the file.
  if (detail.guarded) {
    ask.reasons.push("A deny rule covers part of it, so it stays in the sandbox");
  } else {
    const isOnly = ask.choices.length === 1;
    ask.choices.splice(1, 0, {
      kind: isOnly ? "once" : "always", name: "Once, without the sandbox",
      answer: answer("allow_unsandboxed"),
    });
  }
  return ask;
}

function named(grant: Servo.Capabilities): string | null {
  const write = grant.write ?? [];
  const allowed = write.length ? [`write ${write.map((it) => spelled(short(it))).join(", ")}`] : [];
  let count = write.length;
  if (grant.network === "open") allowed.push("network access");
  else if (grant.network && Array.isArray(grant.network.hosts)) {
    count += grant.network.hosts.length;
    allowed.push(`connect to ${grant.network.hosts.map(spelled).join(", ")}`);
  } else if (grant.network) return null;
  return count > MOST_GRANTS || !allowed.length ? null : allowed.join(" and ");
}
