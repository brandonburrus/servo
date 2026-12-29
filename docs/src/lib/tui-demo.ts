export interface TuiDemoSegment {
  text: string;
  code?: boolean;
}

export interface TuiDemoTurn {
  n: number;
  prompt: string;
  /** The title line once this turn has ended. */
  context: string;
  cost: string;
  /** What closes the turn. */
  took: string;
  turnCost: string;
  /** The lines of the thought, each shown in place of the one before. */
  reasoning: string[];
  thoughtMs: number;
  command: {
    description: string;
    command: string;
    durationMs: number;
  };
  reply: TuiDemoSegment[];
}

export const tuiDemoTurns: TuiDemoTurn[] = [
  {
    n: 1,
    prompt: 'Find title validation.',
    context: '2% context',
    cost: '$0.01',
    took: '5s',
    turnCost: '$0.01',
    reasoning: [
      'Title validation is probably in src/todos.ts or the todo tests.',
      'Search both for validateTitle.',
    ],
    thoughtMs: 2100,
    command: {
      description: 'Search for title validation and tests',
      command: 'rg -n "validateTitle" src tests',
      durationMs: 600,
    },
    reply: [
      { text: 'Title validation lives in ' },
      { text: 'src/todos.ts', code: true },
      { text: ', and ' },
      { text: 'tests/todo.test.ts', code: true },
      { text: ' covers it.' },
    ],
  },
  {
    n: 2,
    prompt: 'Run the todo tests.',
    context: '3% context',
    cost: '$0.02',
    took: '5s',
    turnCost: '$0.01',
    reasoning: ['Run the todo suite and confirm that every test passes.'],
    thoughtMs: 1100,
    command: {
      description: 'Run the todo test suite',
      command: 'npm test -- todo',
      durationMs: 1400,
    },
    reply: [
      { text: 'All 12 todo tests pass, with title validation covered in ' },
      { text: 'tests/todo.test.ts', code: true },
      { text: '.' },
    ],
  },
];

export function elapsed(ms: number): string {
  if (ms < 1_000) return `${ms}ms`;
  if (ms < 60_000) return `${(ms / 1_000).toFixed(1)}s`;
  return `${Math.floor(ms / 60_000)}m ${String(Math.floor((ms % 60_000) / 1_000)).padStart(2, '0')}s`;
}

/** A folded group with one command says what that command did, not that one ran. */
export function summaryText(thoughtMs: number, did?: string): string {
  const thought = `Thought for ${elapsed(thoughtMs)}`;
  return did ? `${thought}, then: ${did}` : thought;
}
