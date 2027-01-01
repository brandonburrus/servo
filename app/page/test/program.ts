import { mkdtempSync, renameSync, rmSync } from "node:fs";
import { join } from "node:path";
import { SERVO, World, until } from "./world";

/**
 * Have Servo make the copy of itself that its sessions run from, once for all tests. Each test has a home of its own,
 * where Servo would make that copy again. A build for tests has 360 MB, so a slow disk was always busy, and a
 * turn, which ends only once it is on the disk, took more than ten seconds on a slow one.
 */
export default async function setup() {
  if (!SERVO) return;
  const kept = mkdtempSync("/tmp/servo-programs-");
  const end = () => rmSync(kept, { recursive: true, force: true });
  try {
    await World.with([{ text: "Hello." }], "all", async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      it.write("Hi");
      it.send();
      await until("the first turn ends", () => it.transcript.lastBlock((one) => (one.kind === "turn_end" ? one : undefined)) !== undefined, 60_000);
      await desk.stop([it.id]);
      renameSync(join(world.home, ".servo/programs"), join(kept, "programs"));
    });
  } catch (error) {
    end();
    throw error;
  }
  // The workers, which start after this, have it too.
  process.env.SERVO_PROGRAMS = join(kept, "programs");
  return end;
}
