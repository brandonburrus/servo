import type * as Servo from "servo-protocol";
import { spelled } from "./seen";

/** What a new session goes on from: a branch, which gets a worktree, or a worktree that is there. */
export type From = { base: string } | { cwd: string };

/** Servo never fetches by itself, so only what this computer has can be started from. */
export function fromPull(now: Servo.Branches, { branch, fork, number }: Servo.OpenPull): From | { why: string } {
  if (fork) return { why: `#${number} comes from a fork, and its branch isn’t on this computer. Fetch it with Git first.` };
  const there = now.worktrees?.find((it) => it.branch === branch);
  if (there) return { cwd: there.path };
  const known = now.branches?.find((it) => it.name === branch);
  if (known || now.current === branch) return { base: known?.remote ? `origin/${branch}` : branch };
  return { why: `The branch ${spelled(branch)} isn’t on this computer yet. Run git fetch, and try again.` };
}

export const fromBranch = ({ name, remote }: Servo.BranchRow): From => ({ base: remote ? `origin/${name}` : name });
