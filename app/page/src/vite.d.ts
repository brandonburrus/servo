declare module "highlighter" {
  const hljs: {
    getLanguage(name: string): { name: string } | undefined;
    highlight(code: string, options: { language: string; ignoreIllegals: boolean }): { value: string };
  };
  export default hljs;
}
