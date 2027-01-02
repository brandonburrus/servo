import { useEffect, useState } from "react";
import type * as Servo from "servo-protocol";
import { EVENTS, type HookDraft, NEW_HOOK, draftOf as hookDraft, eventOf, isSame, writtenOf } from "../model/own-hooks";
import { backOf } from "../model/own-pages";
import { NEW_SKILL, type SkillDraft, draftOf as skillDraft } from "../model/own-skills";
import type { Group, Row } from "../model/pages";
import { short, spelled } from "../model/seen";
import type { Json } from "../model/settings";
import { ONLY, hooksIn } from "../model/work-pages";
import type { Shown } from "./Details";
import { Ends, Gone, NAME, Removing, SPELLED, Waiting, useDoing } from "./Forms";
import { Wrong } from "./ProviderForm";
import { Groups } from "./SettingRows";
import { SHOW_FILE } from "../model/system";

/** One skill, or a new one. */
export function Skill({ settings, part, go }: Shown) {
  const { root, name } = part;
  const { skills } = settings;
  const [old, setOld] = useState<Servo.SkillText | null>(null);
  const [draft, setDraft] = useState<SkillDraft | null>(name ? null : NEW_SKILL);
  const { isBusy, problem, does } = useDoing();
  const all = skills.of(root);
  const path = all?.find((it) => it.name === name)?.path;
  const isReady = settings.server.state.is === "ready";
  useEffect(() => {
    if (isReady && !all) void skills.read(root);
  }, [isReady, !all]);
  useEffect(() => {
    if (path && !draft) void does(async () => {
      const text = await skills.text(root, path);
      setOld(text);
      setDraft(skillDraft(text));
    });
  }, [path]);
  if (!draft) {
    if (problem) return <Wrong problem={problem} />;
    return all && !path ? <Gone what="skill" /> : <Waiting label="Reading the skill" />;
  }
  const set = (change: Partial<SkillDraft>) => setDraft({ ...draft, ...change });
  const id = draft.name.trim();
  const isTaken = !name && all?.some((it) => it.name === id);
  const leave = () => go(backOf(part));
  const groups: Group[] = [
    {
      name: "", rows: [
        ...(name ? [] : [{
          id: "name", label: "Name", control: { is: "text", at: draft.name, hint: "release-notes", set: (text) => set({ name: text }) },
          ...(id && !NAME.test(id) ? { warn: SPELLED } : isTaken ? { warn: "There is one with this name" } : {}),
        } satisfies Row]),
        { id: "about", label: "When to use it", control: { is: "text", at: draft.about, hint: "Writes release notes. Use when a version is about to ship.", set: (about) => set({ about }) } },
        {
          id: "starts", label: "Who starts it", help: draft.starts === "model" || draft.starts === "nobody" ? undefined : `You do with /${id || "its-name"}`,
          control: { is: "segments", at: draft.starts, choices: [{ id: "both", name: "You and Servo" }, { id: "owner", name: ONLY.owner }, { id: "model", name: ONLY.model }, ...(old?.skill.starts === "nobody" ? [{ id: "nobody", name: ONLY.nobody }] : [])], set: (it) => set({ starts: it as Servo.SkillStarts }) },
        },
        ...(draft.starts === "model" || draft.starts === "nobody" ? [] : [{
          id: "hint", label: "What to type after it", help: "Shown in the message field", control: { is: "text", at: draft.hint, hint: "[version]", set: (hint) => set({ hint }) },
        } satisfies Row]),
      ],
    },
    { name: "Instructions", rows: [{ id: "text", label: "Instructions", control: { is: "area", at: draft.text, hint: "What to do, step by step", set: (text) => set({ text }) } }] },
  ];
  const where = old ? spelled(short(old.skill.path)) : `${root === null ? "~/.servo" : `${spelled(short(root))}/.servo`}/skills/${id || "name"}/SKILL.md`;
  const files = old?.skill.files ?? 0;
  return (
    <>
      <Groups groups={groups} go={go} />
      {files > 0 && !settings.host.isAway && (
        <div className="card2">
          <div className="srow">
            <span style={{ flex: 1 }}><span className="lb">{files === 1 ? "1 more file" : `${files} more files`} in its folder</span><span className="hp">The instructions can name them</span></span>
            <button type="button" className="ch lt" onClick={() => settings.host.reveal(old!.skill.path)}>{SHOW_FILE}</button>
          </div>
        </div>
      )}
      {problem && <Wrong problem={problem} />}
      <Ends note={`Saved as ${where}. ${root === null ? "The terminal uses it too." : "Everyone who works on the project gets it."}`}>
        <button
          type="button" className="ch go" disabled={isBusy || (!name && !NAME.test(id)) || isTaken || !draft.about.trim() || !draft.text.trim()}
          onClick={() => void does(async () => {
            await skills.save(root, draft, old);
            leave();
          })}
        >{name ? "Save" : "Add skill"}</button>
      </Ends>
      {old && (
        <Removing
          label="Delete this skill" help={files ? "The other files in its folder stay" : "Its file goes too"} name="Delete" asks={`Delete ${spelled(name)}?`} says={`${where} is deleted. This can’t be undone`}
          run={() => void does(async () => {
            await skills.remove(root, old);
            leave();
          })}
        />
      )}
    </>
  );
}

/** One hook of the owner, by its place among them, or a new one. */
export function Hook({ settings, part, go }: Shown) {
  const all = hooksIn(settings);
  const at = part.name === "" ? null : Number(part.name);
  const [old] = useState(at === null ? null : all[at] ?? null);
  const [draft, setDraft] = useState<HookDraft>(old ? hookDraft(old) : NEW_HOOK);
  const { isBusy, problem, does } = useDoing();
  if (at !== null && !old) return settings.isRead ? <Gone what="hook" /> : <Waiting label="Reading the hook" />;
  const set = (change: Partial<HookDraft>) => setDraft({ ...draft, ...change });
  const event = eventOf(draft.event);
  const next = writtenOf(draft, old);
  const isWeb = draft.type === "http";
  const leave = () => go(backOf(part));
  // Another window may have changed them meanwhile, so the hook is looked for again.
  const write = (change: (hooks: typeof all, place: number) => typeof all) => void does(async () => {
    await settings.read();
    const now = hooksIn(settings);
    const place = old ? now.findIndex((it) => isSame(it as unknown as Json, old as unknown as Json)) : -1;
    if (old && place < 0) throw new Error("This hook was changed elsewhere meanwhile. Open it again from the list.");
    const hooks = change(now, place);
    settings.set("hooks.handlers", hooks.length ? (hooks as unknown as Json) : null);
    leave();
  });
  const groups: Group[] = [
    {
      name: "", rows: [
        {
          id: "event", label: "When", help: event?.may,
          control: {
            is: "menu", at: draft.event, set: (it) => set({ event: it, only: "" }),
            choices: [...(event ? [] : [{ id: draft.event, name: draft.event }]), ...EVENTS.map((it) => ({ id: it.id, name: it.name, group: it.group }))],
          },
        },
        ...(event?.of || draft.only ? [{
          id: "only", label: "Only for", help: `${event?.of ?? "What it is about"}, as a regular expression`,
          control: { is: "text", at: draft.only, hint: event?.hint ?? "", set: (only) => set({ only }) },
        } satisfies Row] : []),
      ],
    },
    {
      name: "What it does", rows: [
        { id: "type", label: "What it does", control: { is: "segments", at: draft.type, choices: [{ id: "command", name: "Run a program" }, { id: "http", name: "Ask a web address" }], set: (it) => set({ type: it as HookDraft["type"], line: "" }) } },
        {
          id: "line", label: isWeb ? "Address" : "Program", help: isWeb ? "Gets what happened as JSON" : "Gets what happened as JSON on its input",
          control: { is: "text", at: draft.line, isCode: true, hint: isWeb ? "https://hooks.example.com/servo" : "/usr/local/bin/check --strict", set: (line) => set({ line }) },
          ...(draft.line.trim() && !next ? { warn: isWeb ? "It begins with https://, or http://localhost" : "Write its whole path, and close each quote" } : {}),
        },
        { id: "seconds", label: "Give up after", help: "Seconds", control: { is: "number", at: draft.seconds, from: 1, to: 600, step: 5, set: (seconds) => set({ seconds: seconds ?? 30 }) } },
      ],
    },
  ];
  return (
    <>
      <Groups groups={groups} go={go} />
      {problem && <Wrong problem={problem} />}
      <Ends note={isWeb ? "In every project, and in the terminal too." : "Runs outside the sandbox, with your rights, in every project and in the terminal too."}>
        <button type="button" className="ch go" disabled={isBusy || !next} onClick={() => write((hooks, place) => (old ? hooks.map((it, n) => (n === place ? next! : it)) : [...hooks, next!]))}>{old ? "Save" : "Add hook"}</button>
      </Ends>
      {old && <Removing label="Remove this hook" help="The program stays" asks="Remove this hook?" says="It doesn’t run any more" run={() => write((hooks, place) => hooks.filter((_, n) => n !== place))} />}
    </>
  );
}
