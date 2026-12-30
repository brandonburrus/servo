import type * as Servo from "servo-protocol";
import { describe, expect, test } from "vitest";
import { aboveOf } from "../src/model/conversation";
import { Jobs } from "../src/model/jobs";
import { Place } from "../src/model/place";
import { Problem } from "../src/model/server";
import type { Asks } from "../src/model/undo";
import { doingOf, isAgentAsking } from "../src/ui/Agents";
import { type Reply, SERVO, World, linesOf, until } from "./world";

const info = (id: string, more: Partial<Servo.AgentInfo> = {}) =>
  ({ id, label: `Agent ${id}`, state: "running", task: "Look around", depth: id.split(".").length, ...more }) as Servo.AgentInfo;

test("an agent says what it does, and then how it ended", () => {
  const all: Partial<Servo.AgentInfo>[] = [
    { activity: "Reading" }, {}, { state: "queued" }, { state: "finished" }, { state: "failed", reason: "No key" }, { state: "stopped" }, { state: "later" as Servo.AgentState },
  ];
  expect(all.map((it) => doingOf(info("1", it)))).toEqual(
    ["Reading", "Look around", "Waiting to start", "Look around", "Failed: No key", "Stopped", "later"],
  );
});

test("the agents above one are those whose names it begins with", () => {
  const all = ["1", "2", "2.1", "2.1.1", "2.10", "21"].map((id) => info(id));
  expect(aboveOf("2.1.1", all).map((it) => it.id)).toEqual(["2", "2.1"]);
  expect(aboveOf("21", all)).toEqual([]);
});

test("only a question that an agent asked counts as one of theirs", () => {
  const asked = (agent?: object | null) => ({ kind: "permission", agent }) as unknown as Servo.Block;
  expect([[], [asked()], [asked(null)], [asked(), asked({ id: "1", label: "Tests" })]].map(isAgentAsking)).toEqual([false, false, false, true]);
});

describe("the background jobs", () => {
  const job = (id: string, state: Servo.JobState): Servo.JobInfo => ({ id, command: "sleep 9", state, started_at_ms: 0 });
  const fake = (answers: Partial<Record<string, () => unknown>>) => {
    const calls: string[] = [];
    const asks = {
      ask: async (method: string) => {
        calls.push(method);
        return answers[method]?.();
      },
    } as unknown as Asks;
    return { calls, jobs: new Jobs(asks) };
  };
  const rest = () => new Promise((done) => setTimeout(done));

  test("are read once, and again when others run", async () => {
    const { calls, jobs } = fake({ "jobs.list": () => ({ jobs: [job("a", "finished")] }) });
    expect(jobs.isEmpty).toBe(true);
    jobs.run([]);
    jobs.run([]);
    await rest();
    expect([calls.length, jobs.isEmpty, jobs.count]).toEqual([1, false, 0]);
    jobs.run(["b"]);
    jobs.run(["b"]);
    expect([calls.length, jobs.count]).toEqual([2, 1]);
    await rest();
    jobs.drop();
    expect([jobs.isEmpty, jobs.count]).toEqual([true, 0]);
    // The next host is asked too.
    jobs.run([]);
    expect(calls.length).toBe(3);
  });

  test("say why one was not stopped", async () => {
    const { jobs } = fake({
      "jobs.list": () => ({ jobs: [job("a", "running")] }),
      "jobs.stop": () => {
        throw new Problem("It would not end");
      },
    });
    jobs.run(["a"]);
    await jobs.stop("a");
    expect([jobs.problem?.message, jobs.stopping.size]).toEqual(["It would not end", 0]);
  });

  test("are silent about a Servo that has no call for them", async () => {
    const { jobs } = fake({
      "jobs.list": () => {
        throw new Problem("No such method", undefined, "not_available");
      },
    });
    jobs.run([]);
    await rest();
    expect([jobs.problem, jobs.isEmpty]).toEqual([null, true]);
  });
});

/** The app's state against a real `servo rpc`. */
describe.skipIf(!SERVO)("a session with others at work", { timeout: 30_000 }, () => {
  const inWorld = (replies: Reply[], run: (world: World, place: Place) => Promise<void>) =>
    World.with(replies, "all", async (world) => {
      const desk = await world.desk();
      const place = new Place(desk);
      place.new(await desk.add(world.project));
      await run(world, place);
    });
  const say = (place: Place, text: string) => {
    place.view!.write(text);
    place.view!.send();
  };

  test("enters an agent, tells it something, and goes back and forward", () =>
    inWorld(
      [
        { run: ["agent start --name Look 'Look around'"] }, { text: "Started." },
        { to: "Look around", text: "Looked." }, { to: "Look around", text: "Looked again." },
      ],
      async (_, place) => {
        say(place, "Begin");
        const root = place.conversation!;
        await until("the agent is there", () => root.agents.length === 1);
        place.enter("1");
        const agent = place.agent!;
        expect([place.view, agent.title, agent.above]).toEqual([agent, "Look", []]);
        await until("it answers", () => linesOf(agent).includes("reply: Looked."));
        await until("it ends", () => !agent.isWorking && agent.stage.is === "stored");
        expect(linesOf(agent)[0]).toBe("user: Look around");

        agent.write("!ls");
        agent.send();
        expect([agent.notice?.message, agent.draft]).toEqual(["Commands run in the session", "!ls"]);
        expect([agent.takesFiles, root.takesFiles]).toEqual([false, true]);
        say(place, "Once more");
        expect(agent.sending.map((it) => it.text)).toEqual(["Once more"]);
        await until("it answers again", () => linesOf(agent).includes("reply: Looked again."));
        expect(linesOf(agent)).toContain("user: Once more");
        await until("nothing waits", () => !agent.sending.length && !agent.isWorking);

        agent.write("a draft");
        place.move(-1);
        expect([place.agent, place.view]).toEqual([null, root]);
        expect(root.draft).toBe("");
        place.move(1);
        expect([place.agent, agent.draft]).toEqual([agent, "a draft"]);
        // The page with all sessions takes the place of both, and leads back to the agent.
        place.openAll();
        expect([place.view, place.agent, place.hall !== null, place.root]).toEqual([null, null, true, root.root]);
        place.move(-1);
        expect([place.view, place.conversation, place.hall]).toEqual([agent, root, null]);
        place.enter(null);
        expect(place.view).toBe(root);
      },
    ));

  test("shows all that a command of an agent printed, and finds text in what it did, also after it ended", () =>
    inWorld(
      [
        { run: ["agent start --name Count 'Count it'"] }, { text: "Started." },
        { to: "Count it", run: ["seq 1 60000"] }, { to: "Count it", text: "Counted." },
      ],
      async (world, place) => {
        say(place, "Begin");
        const root = place.conversation!;
        await until("the agent is there", () => root.agents.length === 1);
        const check = async (agent: NonNullable<typeof place.agent>) => {
          await until("it ends", () => linesOf(agent).includes("reply: Counted.") && !agent.isWorking);
          const { saved } = agent.transcript.blocks.map(({ block: it }) => (it.kind === "command" ? it.output : null)).find((it) => it?.saved)!;
          const all = agent.outputOf(saved!);
          await all.go();
          expect([all.problem, all.next, all.whole.trimEnd().split("\n").length]).toEqual([null, null, 60000]);
          // An older page comes from the agent, not from the session it is in.
          const last = agent.transcript.blocks.at(-1)!.block;
          const page = await new Promise<Servo.BlockPage | Problem>((done) => agent["pageBefore"](last.id, done));
          if (page instanceof Problem) throw page;
          expect(page.blocks.map((it) => it.kind)).toEqual(agent.transcript.blocks.slice(0, -1).map((it) => it.block.kind));
          agent.find.open(Infinity, "seq 1");
          await until("it is found", () => agent.find.count === 1);
        };
        place.enter("1");
        await check(place.agent!);
        // Another app has nothing of it yet, and opens the session for it.
        const other = await world.desk();
        const again = new Place(other);
        again.open(root.session!);
        await until("the agent is known", () => again.conversation!.agents.length === 1);
        again.enter("1");
        await check(again.agent!);
      },
    ));

  test("follows an agent again after servo rpc ended, and stops it", () =>
    inWorld(
      [{ run: ["agent start --name Wait 'Wait here'"] }, { text: "Started." }, { to: "Wait here", run: ["sleep 60"] }],
      async (world, place) => {
        say(place, "Begin");
        const root = place.conversation!;
        await until("the agent is there", () => root.agents.length === 1);
        place.enter("1");
        const agent = place.agent!;
        await until("it runs a command", () => linesOf(agent).some((it) => it.startsWith("command: sleep 60")));
        expect(agent.isWorking).toBe(true);
        world.desks[0]!.host.kill();
        await until("it is lost", () => agent.stage.is !== "open");
        await until("it is followed again", () => agent.stage.is === "open");
        agent.stop();
        await until("it is stopped", () => agent.info?.state === "stopped");
        expect([agent.isWorking, agent.notice]).toEqual([false, null]);
      },
    ));

  test("shows what a background job prints, and stops it", () =>
    inWorld(
      [{ text: "Hello." }, { run: ["job start --name Server -- sh -c 'echo up; sleep 60'"] }, { text: "Started." }],
      async (_, place) => {
        const root = place.conversation!;
        const { jobs } = root;
        say(place, "Hello");
        await until("it is said", () => linesOf(root).at(-1) === "end: completed");
        say(place, "/jobs");
        await until("it says that there are none", () => root.slash.said?.text === "No background jobs in this session");
        expect(place.areJobsOpen).toBe(false);
        say(place, "Begin");
        await until("the job is there", () => jobs.count === 1 && jobs.list.length === 1);
        expect(jobs.list[0]).toMatchObject({ name: "Server", state: "running" });
        const { id } = jobs.list[0]!;
        say(place, "/jobs");
        await until("they are shown", () => place.areJobsOpen);
        const leave = jobs.watch();
        jobs.show(id);
        await until("it printed", () => jobs.log?.text === "up\n");
        await jobs.stop(id);
        leave();
        await until("it is stopped", () => jobs.count === 0 && jobs.list[0]?.state === "stopped");
        expect(jobs.problem).toBe(null);
      },
    ));
});
