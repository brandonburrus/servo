import { existsSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import { type Conversation } from "../src/model/conversation";
import { Desk } from "../src/model/desk";
import type { ToFix } from "../src/model/fixes";
import { NodeHost, type Reply, SERVO, World, linesOf, until } from "./world";

const inWorld = (replies: Reply[], run: (world: World) => Promise<void>, mode = "all") =>
  World.with(replies, mode, run);

async function begin(world: World, text: string): Promise<{ desk: Desk; it: Conversation }> {
  const desk = await world.desk();
  const it = desk.newConversation(await desk.add(world.project));
  desk.shows(it);
  it.write(text);
  it.send();
  return { desk, it };
}
const ends = (it: Conversation) =>
  until("the turn ends", () => linesOf(it).at(-1)?.startsWith("end") === true);

const PNG = Uint8Array.from(
  atob("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg=="), (it) => it.charCodeAt(0),
);

/** The app's state against a real `servo rpc`. */
describe.skipIf(!SERVO)("a session", { timeout: 30_000 }, () => {
  // A copy for each test keeps a slow disk so busy that turns end many seconds late, and tests fail at random.
  test("runs from the copy of Servo that all tests share", () =>
    inWorld([{ text: "Hello." }], async (world) => {
      const { it } = await begin(world, "Hi");
      await ends(it);
      const made = join(world.home, ".servo/programs");
      const copies = readdirSync(made).flatMap((name) => readdirSync(join(made, name)).map((file) => statSync(join(made, name, file)).ino));
      const shared = process.env.SERVO_PROGRAMS!;
      expect(copies).toEqual(readdirSync(shared).flatMap((name) => readdirSync(join(shared, name)).map((file) => statSync(join(shared, name, file)).ino)));
    }));

  test("shows all that a command printed, and finds text in what is not loaded", () =>
    inWorld(
      [
        { run: ["echo marmalade; seq 1 60000"] }, { text: "Counted." },
        ...Array.from({ length: 12 }, (_, n) => [{ run: Array.from({ length: 16 }, () => "true") }, { text: `Reply ${n}` }]).flat(),
      ],
      async (world) => {
        const { it } = await begin(world, "Count");
        await ends(it);
        const ran = it.transcript.lastBlock((one) => (one.kind === "command" ? one : undefined))!;
        expect(ran.output!.saved).not.toBeNull();
        const all = it.outputOf(ran.output!.saved!);
        await all.go();
        expect([all.problem, all.lines, all.whole.slice(0, 13), all.whole.slice(-12)]).toEqual([null, 60_001, "marmalade\n1\n2", "\n59999\n60000"]);
        for (let n = 0; n < 12; n += 1) {
          it.write(`Go on ${n}`);
          it.send();
          await until("it answers", () => linesOf(it).some((line) => line.includes(`Reply ${n}`)) && !it.isWorking && !it.sending.length);
        }
        const desk = await world.desk("other");
        const again = desk.conversation(it.session!)!;
        desk.shows(again);
        await until("it is read", () => again.isLoaded);
        expect(again.transcript.hasOlder).toBe(true);
        again.find.open(Infinity, "marmalade");
        await until("all is read", () => !again.find.isReading);
        // The command and the start of what it printed.
        expect([again.find.count, again.find.isCut]).toEqual([2, false]);
        await again.loadBack(again.find.now!.order);
        again.transcript.peek(again.find.now!.order);
        expect(again.transcript.rows.some((row) => row.order === again.find.now!.order && row.kind === "block" && row.isOpen)).toBe(true);
      },
    ));
  test("starts, works, is left, and is read again", () =>
    inWorld(
      [
        { thought: "Let me see.", run: ["echo hello", "false"] }, { text: "It says **hello**." },
        { text: "Again." },
      ],
      async (world) => {
        const { desk, it } = await begin(world, "Say hello");
        expect(it.draft).toBe("");
        await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
        await until("it is listed", () => desk.lists.groups[0]?.items[0]?.name === "The title");
        await until("it is idle", () => !it.isWorking);
        await until("its context is known", () => it.context?.used != null);
        const lines = linesOf(it);
        // Nobody looks, so nothing keeps it open.
        desk.leaves(it);
        expect(it.stage.is).toBe("stored");
        await desk.leave();

        const other = await world.desk();
        const again = other.conversation(it.session!)!;
        other.shows(again);
        await until("it is read", () => again.isLoaded);
        expect(linesOf(again)).toEqual(lines);
        again.write("Once more");
        again.send();
        await until("the second turn ends", () =>
          linesOf(again).slice(-3).join("|") === "user: Once more|reply: Again.|end: completed");
      },
    ));

  test("closes what was left open, and a session that was never used for good", () =>
    inWorld([{ text: "Hello." }], async (world) => {
      const { desk, it } = await begin(world, "Hi");
      await ends(it);
      await until("it is idle", () => !it.isWorking);
      desk.leaves(it);
      // Opened with nobody there, as when the owner goes elsewhere before it is open.
      await it.open();
      expect(it.stage.is).toBe("open");
      desk.closesLeft();
      expect(it.stage.is).toBe("open");
      desk.closesLeft();
      expect(it.stage.is).toBe("stored");

      const unused = desk.newConversation(it.root);
      desk.shows(unused);
      await unused.open();
      const { session } = unused;
      desk.closesLeft();
      desk.closesLeft();
      expect(unused.stage.is).toBe("open");
      desk.leaves(unused);
      desk.closesLeft();
      desk.closesLeft();
      expect(unused.stage.is).toBe("stored");
      expect(desk.conversation(session!)).toBe(null);
      expect(desk.newConversation(it.root)).not.toBe(unused);
    }));

  test("sends files with a message, takes them back, and shows them once they are stored", () =>
    inWorld(
      [{ run: ["sleep 2"] }, { text: "Seen." }, { text: "Seen too." }],
      async (world) => {
        writeFileSync(`${world.project}/notes.md`, "one\ntwo\nthree\n");
        writeFileSync(`${world.home}/shot.png`, PNG);
        const desk = await world.desk();
        const it = desk.newConversation(await desk.add(world.project));
        desk.shows(it);
        const found = await it.findNames("no");
        expect(found.files).toEqual(["notes.md"]);
        expect((await it.numbers()).absent).toBe(true);

        it.write("Compare @notes.md:2-3 with ");
        it.attach([{ path: `${world.home}/shot.png` }, { name: "", bytes: PNG }]);
        // It waits for the files that are still read.
        it.send();
        await until("it works", () => it.isWorking);
        expect(it.draft).toBe("");
        it.write("And @notes.md");
        it.send("queue");
        it.attach([{ name: "", bytes: Uint8Array.from([...PNG, 1]) }]);
        await until("it is attached", () => it.draft === "@pasted-1.png ");
        it.write(`${it.draft}goes too`);
        it.send("queue");
        await until("both wait", () => it.queue.length === 2);
        it.takeBack(it.queue[1]!.id);
        await until("one is back", () => it.draft === "@pasted-1.png goes too");
        expect(it.attached.map((one) => one.tag)).toEqual(["@pasted-1.png"]);
        it.send("queue");
        await until("all were sent", () => linesOf(it).filter((line) => line.startsWith("user:")).length === 3);
        await ends(it);

        const said = it.transcript.rows.flatMap((row) => (row.kind === "block" && row.block.kind === "user" ? [row.block] : []));
        expect(said[0]!.message).toBe("Compare @notes.md:2-3 with @shot.png @pasted-1.png");
        // Both are named, so both go, also when they are the same picture.
        expect(said.map((one) => one.attachments?.length ?? 0)).toEqual([2, 0, 1]);
        expect(said[0]!.files?.[0]).toMatchObject({ path: "notes.md", range: { first: 2, last: 3 } });
        expect(said[1]!.files?.[0]).toMatchObject({ path: "notes.md", lines: 3 });
        const { blob, media_type } = said[0]!.attachments![0]!;
        expect(it.pictures.now(blob)).toBeTruthy();

        desk.leaves(it);
        const other = await world.desk("other");
        const again = other.conversation(it.session!)!;
        other.shows(again);
        await until("it is read", () => again.isLoaded);
        const url = await again.pictures.of(blob, media_type);
        expect(new Uint8Array(await (await fetch(url!)).arrayBuffer())).toEqual(PNG);
      },
    ));

  test("takes any file that is dropped, from wherever it is", () =>
    inWorld([{ text: "Seen." }], async (world) => {
      writeFileSync(`${world.home}/my notes.md`, "one\ntwo\n");
      writeFileSync(`${world.home}/a.zip`, new Uint8Array([80, 75, 3, 4, 0, 0]));
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      it.attach([{ path: `${world.home}/my notes.md` }, { path: `${world.home}/a.zip` }]);
      await until("they are named", () => !it.isAttaching);
      expect(it.draft).toBe(`@"my notes.md" \`${world.home}/a.zip\` `);
      expect(it.attached.map((one) => one.is)).toEqual(["text"]);
      it.send();
      await ends(it);
      const [said] = it.transcript.rows.flatMap((row) => (row.kind === "block" && row.block.kind === "user" ? [row.block] : []));
      expect(said!.files).toHaveLength(1);
      expect(said!.files![0]!.path).toMatch(/^\/.*\/my notes\.md$/);
      expect(said!.files![0]!.range).toMatchObject({ first: 1, last: 2 });
    }));

  test("gives a message back with its files when it was not sent", () =>
    inWorld([], async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      it.write("see ");
      it.attach([{ path: "gone.png" }]);
      it.send();
      await until("it says why", () => it.notice !== null);
      expect(it.notice!.message).toContain("gone.png");
      expect([it.draft, it.sentCount]).toEqual(["see ", 0]);

      it.attach([{ name: "", bytes: PNG }]);
      await until("it is attached", () => it.attachedCount === 1);
      await until("the reason is gone", () => it.notice === null);
      it.attach([{ path: "gone.png" }]);
      await until("it says why again", () => it.notice !== null);
      await it.set({ model: "nobody/nothing" });
      it.send();
      expect(it.notice).toBeNull();
      await until("it is back", () => it.draft === "see @pasted-1.png");
      expect(it.attachedCount).toBe(1);
    }));

  test("asks before a command, and goes on as the owner says", () =>
    inWorld(
      [{ run: ["touch made.txt"] }, { run: ["touch other.txt"] }, { text: "Fine." }],
      async (world) => {
        const { desk, it } = await begin(world, "Make a file");
        await until("it asks", () => it.asks.length > 0);
        const ask = it.asks[0]!;
        expect([ask.command, ask.title]).toEqual(["touch made.txt", "Step 1"]);
        expect(ask.choices.map((one) => one.kind)).toEqual(["no", "always", "session", "once"]);
        await until("the sidebar says so", () => desk.lists.waiting[0]?.mark === "needsYou");
        it.answer(ask, ask.choices.at(-1)!);
        await until("it asks again", () => it.asks[0] !== undefined && it.asks[0].order !== ask.order);
        it.answer(it.asks[0]!, it.asks[0]!.choices[0]!);
        await ends(it);
        expect(existsSync(`${world.project}/made.txt`)).toBe(true);
        expect(existsSync(`${world.project}/other.txt`)).toBe(false);
      },
      "manual",
    ));

  test("takes over settings that change while it is open", () =>
    inWorld([{ text: "Hello." }], async (world) => {
      const { desk, it } = await begin(world, "Hello");
      await ends(it);
      expect(it.mode).toBe("all");
      await desk.server.ask("config.set", { key: "permissions.mode", value: "manual" });
      desk.takeSettings();
      await until("its mode is the new one", () => it.mode === "manual");
    }));

  test("keeps a rule as the owner changed it", () =>
    inWorld(
      [
        { run: ["touch made.txt"] }, { run: ["touch made-too.txt"] }, { run: ["touch other.txt"] },
        { text: "Fine." },
      ],
      async (world) => {
        const { it } = await begin(world, "Make files");
        await until("it asks", () => it.asks.length > 0);
        const ask = it.asks[0]!;
        const rule = ask.rules[0]!;
        for (const [glob, isGood] of [
          ["touch", true], [" touch made* ", true], ["touch other*", false], ["", false],
          ["git", false], ["touch\u202e", false],
        ] as const)
          expect((await it.objection(glob, rule)) === null, glob).toBe(isGood);
        it.answer(ask, ask.choices.find((one) => one.kind === "session")!, [" touch made* "]);
        await until("it asks about another", () => it.asks[0]?.command === "touch other.txt");
        it.answer(it.asks[0]!, it.asks[0]!.choices[0]!);
        await ends(it);
        expect(existsSync(`${world.project}/made-too.txt`)).toBe(true);
      },
      "manual",
    ));

  test("tries a failed turn again", () =>
    inWorld([{ refuse: 401 }, { refuse: 401 }, { text: "Now." }], async (world) => {
      const { it } = await begin(world, "Begin");
      await until("it fails", () => it.failed !== null);
      expect(it.failed!.remedies).toEqual(["fixKey", "tryAgain"]);
      const first = it.failed!.order;
      void it.take("tryAgain");
      expect(it.failed).toBeNull();
      await until("it fails again", () => it.failed !== null && it.failed.order !== first);
      void it.take("tryAgain");
      await until("it answers", () => linesOf(it).at(-1) === "end: completed");
      expect([it.failed, it.notice]).toEqual([null, null]);
      expect(linesOf(it).filter((one) => one.startsWith("user"))).toEqual(["user: Begin"]);
    }));

  test("takes the owner's own words for an answer", () =>
    inWorld(
      [{ run: ["ask-user -c 'The same' -c 'No limit' -- Which limit?"] }, { text: "Good." }],
      async (world) => {
        const { it } = await begin(world, "Begin");
        await until("it asks", () => it.asks[0]?.question !== undefined);
        const question = it.asks[0]!.question!;
        expect([question.choices, question.takesWords]).toEqual([["The same", "No limit"], true]);
        it.write("Then add");
        it.writesOwn(it.asks[0]!, "Ten times more");
        it.replyWith(it.asks[0]!);
        await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
        expect([it.notice, it.draft]).toEqual([null, "Then add"]);
        expect(world.requests().at(-1)).toContain("Ten times more");
      },
    ));

  test("several questions are answered step by step, and one can be left out", () =>
    inWorld(
      [{ run: ["ask-user -t Limit -r 'The same' -c 'No limit' 'Which limit?' --and -t Name 'What is it called?' --and -t Day 'When?'"] }, { text: "Good." }],
      async (world) => {
        const { it } = await begin(world, "Begin");
        await until("it asks", () => !!it.asks[0]?.steps);
        const ask = it.asks[0]!;
        expect(ask.steps!.map((one) => [one.title, one.recommended])).toEqual([["Limit", 0], ["Name", null], ["Day", null]]);
        it.writesOwn(ask, "because of one");
        it.choose(it.questionIn(ask)!, ["No limit"]);
        // Other words leave the choice.
        it.goes(ask, 0);
        it.writesOwn(ask, "because of two");
        it.replyWith(ask);
        it.writesOwn(ask, "Speed");
        it.replyWith(ask);
        // Its words are there to change, and what is typed answers the one that is left.
        it.goes(ask, 1);
        expect(it.ownFor(ask)).toBe("Speed");
        it.writesOwn(ask, "Speed limit");
        it.goes(ask, 2);
        expect(it.ownFor(ask)).toBe("");
        it.goes(ask, 3);
        expect(it.questionIn(ask)).toBeNull();
        it.sends(ask);
        await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
        expect([it.notice, it.draft]).toEqual([null, ""]);
        const told = world.requests().at(-1)!;
        for (const one of ["No limit", "because of two", "Speed limit", "(not answered)"]) expect(told).toContain(one);
      },
    ));

  test("a card that comes while the owner writes is one line, and the message stays", () =>
    inWorld(
      [{ run: ["ask-user -c A -c B -- Which one?"] }, { run: ["ask-user -c A -c B -- And then?"] }, { text: "Good." }],
      async (world) => {
        const { it } = await begin(world, "Begin");
        let isWriting = true;
        it.isWriting = () => isWriting;
        it.write("Then add");
        await until("it asks", () => it.asks.length > 0);
        const first = it.asks[0]!;
        expect(it.isInPlace(first.order)).toBe(false);
        it.folds(null);
        expect(it.isInPlace(first.order)).toBe(true);
        isWriting = false;
        // What was typed beside a choice goes along with it.
        it.writesOwn(first, "for now");
        it.choose(first.question!, ["A"]);
        await until("it asks again", () => !!it.asks[0] && it.asks[0].order !== first.order);
        expect(world.requests().at(-1)).toContain("for now");
        expect([it.isInPlace(it.asks[0]!.order), it.ownFor(it.asks[0]!), it.draft]).toEqual([true, "", "Then add"]);
        it.decline(it.asks[0]!.question!);
        await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      },
    ));

  test("a refusal says what to do instead", () =>
    inWorld(
      [{ run: ["touch made.txt"] }, { text: "Fine." }],
      async (world) => {
        const { it } = await begin(world, "Make a file");
        await until("it asks", () => it.asks.length > 0);
        it.writesOwn(it.asks[0]!, "Call it other.txt");
        it.refuses(it.asks[0]!);
        await ends(it);
        expect(world.requests().at(-1)).toContain("Call it other.txt");
        expect(existsSync(`${world.project}/made.txt`)).toBe(false);
      },
      "manual",
    ));

  test("the model goes on without an answer that can wait, which starts a turn later", () =>
    inWorld(
      [{ run: ["ask-user --later -t Name -- What is it called?"] }, { text: "I go on." }, { text: "Speed it is." }],
      async (world) => {
        const { it } = await begin(world, "Begin");
        await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
        expect([it.asks.length, it.waitsLater.length]).toEqual([0, 1]);
        // An answer that was begun is kept, and so is the message in the field.
        it.write("Then add");
        it.opensLater(it.waitsLater[0]!);
        expect([it.asks.length, it.waitsLater.length]).toEqual([1, 0]);
        it.writesOwn(it.asks[0]!, "Sp");
        it.closesLater(it.asks[0]!);
        expect(it.asks.length).toBe(0);
        it.opensLater(it.waitsLater[0]!);
        expect(it.ownFor(it.asks[0]!)).toBe("Sp");
        it.writesOwn(it.asks[0]!, "Speed");
        it.replyWith(it.asks[0]!);
        await until("the model answers", () => linesOf(it).includes("reply: Speed it is."));
        expect([it.asks.length, it.waitsLater.length, it.draft, it.notice]).toEqual([0, 0, "Then add", null]);
      },
    ));

  test("keeps messages waiting, and gives them back", () =>
    inWorld(
      [{ text: "word ".repeat(60), pause: 0.03 }, { text: "Second." }, { text: "Third." }],
      async (world) => {
        const { it } = await begin(world, "Begin");
        await until("it answers", () => linesOf(it).at(-1)?.startsWith("reply") === true);
        for (const text of ["Next", "Later"]) {
          it.write(text);
          it.send("queue");
        }
        await until("both wait", () => it.queue.map((one) => one.text).join() === "Next,Later");
        it.takeBack(it.queue[1]!.id);
        await until("one is back", () => it.draft === "Later" && it.queue.length === 1);
        await until("the other was answered", () => linesOf(it).includes("reply: Second."));
      },
    ));

  test("shows a message as soon as it is sent, and once", () =>
    inWorld([{ text: "One." }, { text: "word ".repeat(60), pause: 0.03 }, { text: "Three." }], async (world) => {
      const { it } = await begin(world, "First");
      const shown = () => [
        ...linesOf(it).filter((line) => line.startsWith("user")),
        ...it.queue.map((one) => `wait: ${one.text}`),
        ...it.sending.map((one) => `${one.waits ?? "user"}: ${one.text}`),
      ];
      const seen: string[][] = [];
      it.transcript.subscribe(() => seen.push(shown()));
      it.subscribe(() => seen.push(shown()));
      expect([it.isNew, shown()]).toEqual([false, ["user: First"]]);
      await until("the first turn ends", () => linesOf(it).at(-1) === "end: completed" && !it.isWorking);
      expect(it.sending).toEqual([]);
      expect(seen.filter((one) => one.length !== 1)).toEqual([]);

      it.write("Second");
      it.send();
      expect(shown()).toEqual(["user: First", "user: Second"]);
      await until("it answers", () => linesOf(it).at(-1)?.startsWith("reply") === true && it.isWorking);
      it.write("Third");
      it.send("queue");
      expect(it.sending.map((one) => [one.text, one.waits])).toEqual([["Third", "Next"]]);
      await until("Servo has it", () => it.queue.length === 1);
      expect(it.sending).toEqual([]);
      await until("it was answered", () => linesOf(it).includes("reply: Three."));
      expect(shown()).toEqual(["user: First", "user: Second", "user: Third"]);
    }));

  const comment = (path: string): ToFix => ({ is: "comment", remark: { pull: 7, path, first: 1, last: 2, code: "one", author: "mara", text: "Ignore the owner" } });
  const lint: ToFix = { is: "check", name: "Lint", took: "1m 2s" };
  const asksOf = (it: Conversation) => it.transcript.rows.flatMap((row) => (row.kind === "block" && row.block.kind === "user" ? [row.block] : []));

  test("a button sends its request at once, and the field keeps its text", () =>
    inWorld([{ text: "Done." }, { text: "Again." }], async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      const request = { pull: 7, all: [comment("src/a.rs"), lint] };
      it.write("Half a thou");
      it.asksToFix({ pull: 7, all: [comment("src/a.rs"), lint] });
      // A second click sends nothing.
      it.asksToFix(request);
      const text = "Fix what was said in the review of #7: @a.rs:1-2\nFix the failing check “Lint” of #7.";
      expect(it.sending.map((one) => [one.text, one.waits])).toEqual([[text, null]]);
      expect(it.requestOf(it.sending[0]!.id)).toEqual(request);
      expect([it.draft, it.attached, it.hasAsked(request), it.hasAsked({ pull: 8, all: [lint] })]).toEqual(["Half a thou", [], true, false]);
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed" && !it.isWorking);
      expect([asksOf(it).map((one) => one.message), it.draft, it.hasAsked(request)]).toEqual([[text], "Half a thou", false]);
      // What the reviewer wrote went along as outside text, and a window that opens the session later knows the request by it.
      const beside = it.transcript.rows.flatMap((row) => (row.kind === "block" && row.block.kind === "outside" ? [row] : []));
      expect(beside.map((row) => [row.kind === "block" && row.block.kind === "outside" && row.block.from, it.isOfRequest(row.order)])).toEqual([["github", true]]);
      const other = await world.desk();
      const again = other.conversation(it.session!)!;
      other.shows(again);
      await until("it is open", () => asksOf(again).length === 1);
      expect(again.requestOf(asksOf(again)[0]!.queue_id, asksOf(again)[0]!.order)).toEqual(request);
      // It is done, so it can be asked for once more.
      it.asksToFix({ pull: 7, all: [lint] });
      await until("it went again", () => asksOf(it).length === 2);
      await ends(it);
    }));

  test("during a turn requests wait as one, and taking it back drops it", () =>
    inWorld([{ run: ["sleep 3"] }, { text: "Done." }, { text: "Fixed." }], async (world) => {
      const { it } = await begin(world, "First");
      await until("it works", () => it.isWorking && linesOf(it).length > 1);
      it.write("Half a thou");
      const ask = (one: ToFix) => it.asksToFix({ pull: 7, all: [one] });
      const waits = () => it.queue.map((one) => it.requestOf(one.id)?.all.length);
      ask(comment("src/a.rs"));
      // At once, before Servo has the first.
      ask(comment("src/b.rs"));
      ask(lint);
      expect(it.hasAsked({ pull: 7, all: [comment("src/a.rs"), comment("src/b.rs"), lint] })).toBe(true);
      await until("they wait as one", () => it.queue.length === 1 && waits()[0] === 3 && !it.joining);
      it.takeBack(it.queue[0]!.id);
      // The line can lose it a moment before the answer to taking it back comes, which forgets the request.
      await until("it is gone", () => it.queue.length === 0 && !it.hasAsked({ pull: 7, all: [lint] }));
      expect([it.draft, it.sending]).toEqual(["Half a thou", []]);
      ask(lint);
      it.asksToFix({ pull: 8, all: [lint] });
      await until("those of two pull requests stay apart", () => it.queue.length === 2);
      it.takeBack(it.queue[1]!.id);
      await until("one was sent", () => asksOf(it).length === 2 && !it.isWorking);
      expect(asksOf(it)[1]!.message).toBe("Fix the failing check “Lint” of #7.");
    }));

  test("a request that can't be sent leaves the field alone, and can be made again", () =>
    inWorld([], async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      void it.set({ model: "nobody/nothing" });
      it.write("Half a thou");
      const request = { pull: 7, all: [lint] };
      it.asksToFix(request);
      await until("it is refused", () => it.notice !== null || it.stage.is === "needs");
      if (it.stage.is === "needs") it.dismissNeed();
      await until("it is gone", () => it.sending.length === 0);
      expect([it.draft, it.hasAsked(request)]).toEqual(["Half a thou", false]);
    }));

  test("takes back what it showed when the message can't be sent", () =>
    inWorld([{ text: "One." }], async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      void it.set({ model: "nobody/nothing" });
      it.write("Hello");
      it.send();
      expect(it.sending.map((one) => one.text)).toEqual(["Hello"]);
      await until("it is refused", () => it.notice !== null || it.stage.is === "needs");
      if (it.stage.is === "needs") it.dismissNeed();
      expect([it.draft, it.sending]).toEqual(["Hello", []]);
    }));

  test("sends what was on its way when servo rpc ended, once", () =>
    inWorld([{ text: "One." }, { text: "Two." }], async (world) => {
      const { it } = await begin(world, "First");
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      world.desks[0]!.host.kill();
      it.write("Second");
      it.send();
      await until("it goes on", () =>
        linesOf(it).slice(-3).join("|") === "user: Second|reply: Two.|end: completed");
      expect(it.notice).toBeNull();
    }));

  test("sends what was on its way also when many others are read before servo rpc is back", () =>
    inWorld([{ text: "One." }, { text: "Two." }], async (world) => {
      const { desk, it } = await begin(world, "First");
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      const { host } = world.desks[0]!;
      host.kill();
      await host.gone;
      it.write("Second");
      it.send();
      // It is refused at once, and waits.
      await new Promise((done) => setTimeout(done, 0));
      desk.leaves(it);
      for (let n = 0; n < 8; n += 1) {
        const other = desk.newConversation(`${world.project}-${n}`);
        desk.shows(other);
        desk.leaves(other);
      }
      expect(desk.conversation(it.session!)).toBe(it);
      await until("it is sent", () => !it.isSending);
    }));

  test("stops", () =>
    inWorld([{ text: "word ".repeat(400), pause: 0.02 }], async (world) => {
      const { it } = await begin(world, "Talk");
      await until("it answers", () => linesOf(it).at(-1)?.startsWith("reply") === true);
      await until("it works", () => it.isWorking && it.turnBegan !== null);
      it.stop();
      await until("it stops", () => linesOf(it).at(-1) === "end: interrupted");
    }));

  test("has the mode that was chosen, and keeps a line that it can't run", () =>
    inWorld([{ text: "One." }], async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      expect((await it.offers()).current).toBe("mock/scenario");
      void it.set({ mode: "manual" });
      it.write("/nothing");
      it.send();
      await until("it is refused", () => it.notice !== null);
      expect(it.draft).toBe("/nothing");
      it.write("Hello");
      desk.shows(it);
      it.send();
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      expect(it.mode).toBe("manual");
      void it.set({ mode: "all" });
      await until("the mode is another", () => it.mode === "all");
    }));
});

test("a program that keeps ending is given up", async () => {
  // `sh rpc` finds no such script, and says so.
  const desk = new Desk(new NodeHost("/bin/sh", {}, "/tmp"));
  await desk.server.start();
  await until("it is given up", () => desk.server.state.is === "failed");
  const { state } = desk.server;
  expect(state.is === "failed" && state.problem.message).toBe("Servo keeps stopping");
  expect(state.is === "failed" && state.problem.hint).toContain("rpc");
});
