export interface TuiDemoSegment {
  text: string;
  code?: boolean;
}

export interface TuiDemoTurn {
  n: number;
  prompt: string;
  usage: string;
  reasoning: string;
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
    usage: '1.5k in · 84 out',
    reasoning:
      'Title validation is probably in src/todos.ts or the todo tests. Search both for validateTitle.',
    thoughtMs: 1200,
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
    usage: '2.2k in · 26 out',
    reasoning: 'Run the todo suite and confirm that every test passes.',
    thoughtMs: 900,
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

export const tuiDemoFinalUsage = '2.2k in · 26 out';

export function elapsed(ms: number): string {
  if (ms < 1_000) return `${ms}ms`;
  if (ms < 60_000) return `${(ms / 1_000).toFixed(1)}s`;
  return `${Math.floor(ms / 60_000)}m ${String(Math.floor((ms % 60_000) / 1_000)).padStart(2, '0')}s`;
}

export function summaryText(thoughtMs: number, commands = 0): string {
  const thought = `Thought for ${elapsed(thoughtMs)}`;
  if (commands === 0) return thought;
  return `${thought} and ran ${commands} ${commands === 1 ? 'command' : 'commands'}`;
}
