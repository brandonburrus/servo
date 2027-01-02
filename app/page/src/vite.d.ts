declare module "highlighter" {
  /** A part of a grammar, as highlight.js takes it. */
  export interface Mode {
    scope?: string;
    begin?: string | RegExp | (string | RegExp)[];
    beginScope?: Record<number, string>;
    end?: string | RegExp;
    illegal?: RegExp;
    relevance?: number;
    keywords?: Record<string, string[] | RegExp>;
    contains?: Mode[];
  }
  const hljs: {
    getLanguage(name: string): { name: string } | undefined;
    highlight(code: string, options: { language: string; ignoreIllegals: boolean }): { value: string };
    registerLanguage(name: string, make: () => Mode): void;
    registerAliases(names: string[], of: { languageName: string }): void;
  };
  export default hljs;
}

declare module "@plantuml/core" {
  export function renderToString(lines: string[], done: (svg: string) => void, fails: (problem: string) => void, options?: { dark?: boolean; maxSvgSize?: number }): void;
}
