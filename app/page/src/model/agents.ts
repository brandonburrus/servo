import type * as Servo from "servo-protocol";
import { isLive } from "./conversation";

/** The agent above `it`, if it is known. */
const aboveOf = (it: Servo.AgentInfo, all: Servo.AgentInfo[]) => {
  const end = it.id.lastIndexOf(".");
  return end < 0 ? undefined : all.find((one) => one.id === it.id.slice(0, end));
};

/** The run of a workflow that `it` works for, itself or through the agent above it. */
export function flowOf(it: Servo.AgentInfo, all: Servo.AgentInfo[]): Servo.RunOfWorkflow | null {
  const above = aboveOf(it, all);
  return it.workflow ?? (above ? flowOf(above, all) : null);
}

export interface FlowAgents { of: Servo.RunOfWorkflow; all: Servo.AgentInfo[] }

/** The agents of each workflow, the newest run first, and the others. What is at work in a workflow stands over what has ended, with those that an agent started below it. */
export function groupsOf(all: Servo.AgentInfo[]): { flows: FlowAgents[]; others: Servo.AgentInfo[] } {
  const flows = new Map<number, { of: Servo.RunOfWorkflow; trees: Servo.AgentInfo[][] }>();
  const others: Servo.AgentInfo[] = [];
  for (const it of all) {
    const of = flowOf(it, all);
    if (!of) {
      others.push(it);
      continue;
    }
    const flow = flows.get(of.number) ?? { of, trees: [] };
    flows.set(of.number, flow);
    const above = aboveOf(it, all);
    const tree = above && flow.trees.find((one) => one.includes(above));
    if (tree) tree.push(it);
    else flow.trees.push([it]);
  }
  const first = (tree: Servo.AgentInfo[]) => tree.some(isLive);
  return {
    flows: [...flows.values()].sort((a, b) => b.of.number - a.of.number).map(({ of, trees }) => {
      const newest = [...trees].reverse();
      return { of, all: [...newest.filter(first), ...newest.filter((it) => !first(it))].flat() };
    }),
    others,
  };
}
