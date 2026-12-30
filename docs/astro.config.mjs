// @ts-check
import { defineConfig } from 'astro/config';
import mdx from '@astrojs/mdx';
import sitemap from '@astrojs/sitemap';
import { unified } from '@astrojs/markdown-remark';
import { astroExpressiveCode, defineEcConfig } from 'astro-expressive-code';
import { tuiDark, tuiLight, tuiTokenTransformer } from './src/tui-theme.mjs';
import { lastModified } from './src/lib/last-modified.ts';
import { remarkVersionLinks, rehypeDocEnhance } from './src/lib/markdown.ts';
import { rehypePageStructure } from './src/lib/page-structure.ts';

const ecConfig = defineEcConfig({
  themes: [tuiLight, tuiDark],
  useDarkModeMediaQuery: false,
  minSyntaxHighlightingColorContrast: 0,
  defaultProps: {
    wrap: false,
    overridesByLang: {
      'ansi,bash,console,fish,nu,nushell,powershell,ps,ps1,psd1,psm1,sh,shell,shellscript,shellsession,zsh': {
        frame: 'none',
        wrap: true,
      },
      'json,jsonc': { wrap: true },
    },
  },
  frames: { extractFileNameFromCode: false },
  shiki: {
    engine: 'oniguruma',
    transformers: [tuiTokenTransformer()],
  },
  styleOverrides: {
    borderRadius: '14px',
    borderWidth: '1px',
    borderColor: 'var(--code-border)',
    codeFontFamily: 'var(--mono)',
    codeFontSize: '0.84375rem',
    codeLineHeight: '1.704',
    codePaddingBlock: '0.875rem',
    codePaddingInline: '1.125rem',
    codeBackground: 'var(--code-bg)',
    codeForeground: 'var(--code-fg)',
    codeSelectionBackground: 'var(--code-selected)',
    gutterForeground: 'var(--code-dim)',
    uiFontFamily: 'var(--sans)',
    uiFontSize: '0.74rem',
    uiFontWeight: '600',
    uiLineHeight: '1.2',
    uiPaddingBlock: '0.6rem',
    uiPaddingInline: '0.8125rem',
    frames: {
      frameBoxShadowCssValue: 'none',
      editorBackground: 'var(--code-bg)',
      editorTabBarBackground: 'var(--code-band)',
      editorTabBarBorderColor: 'var(--code-border)',
      editorTabBarBorderBottomColor: 'var(--code-border)',
      editorTabBorderRadius: '10px',
      editorActiveTabBackground: 'transparent',
      editorActiveTabForeground: 'var(--code-dim)',
      editorActiveTabBorderColor: 'transparent',
      editorActiveTabIndicatorHeight: '0px',
      terminalBackground: 'var(--code-bg)',
      terminalTitlebarBackground: 'var(--code-band)',
      terminalTitlebarForeground: 'var(--code-dim)',
      terminalTitlebarBorderBottomColor: 'var(--code-border)',
      terminalTitlebarDotsForeground: 'var(--code-dim)',
      terminalTitlebarDotsOpacity: '0.8',
      inlineButtonBackground: 'var(--code-band)',
      inlineButtonBackgroundIdleOpacity: '1',
      inlineButtonBackgroundHoverOrFocusOpacity: '1',
      inlineButtonBackgroundActiveOpacity: '1',
      inlineButtonForeground: 'var(--code-dim)',
      inlineButtonBorder: 'var(--code-border)',
      inlineButtonBorderOpacity: '1',
      tooltipSuccessBackground: 'var(--accent)',
      tooltipSuccessForeground: 'var(--on-accent)',
    },
  },
});

const modified = lastModified();

export default defineConfig({
  site: 'https://getservo.dev',
  trailingSlash: 'always',
  output: 'static',
  build: { format: 'directory' },
  devToolbar: { enabled: false },
  redirects: {
    // GitHub sends people here once they have installed Servo's app, so the address has to stay.
    '/github/': '/docs/customize/github/',
    '/reference/slash-commands/resume/': '/reference/slash-commands/sessions/',
    '/reference/slash-commands/system-prompt/': '/reference/slash-commands/inspect/',
    '/docs/interactive-sessions/': '/docs/use/steering-and-questions/',
    '/docs/concepts/background-jobs/': '/docs/use/background-jobs/',
    '/docs/concepts/budgets/': '/docs/use/budgets/',
    '/docs/concepts/checkpoints/': '/docs/use/checkpoints/',
    '/docs/concepts/compaction/': '/docs/use/context-management/',
    '/docs/concepts/configuration-and-trust/': '/docs/customize/configuration-and-trust/',
    '/docs/concepts/context-files/': '/docs/customize/instructions/',
    '/docs/concepts/hooks/': '/docs/customize/hooks/',
    '/docs/concepts/mcp/': '/docs/customize/mcp/',
    '/docs/concepts/plugins/': '/docs/customize/plugins/',
    '/docs/concepts/providers-and-models/': '/docs/use/models/',
    '/docs/concepts/sandboxing/': '/docs/use/permissions/',
    '/docs/use/sandbox-and-permissions/': '/docs/use/permissions/',
    '/docs/use/auto-review/': '/docs/use/permissions/',
    '/docs/concepts/secrets/': '/docs/customize/secrets/',
    '/docs/concepts/sessions/': '/docs/use/sessions/',
    '/docs/concepts/skills/': '/docs/customize/skills/',
    '/docs/concepts/worktrees/': '/docs/use/worktrees/',
    '/docs/architecture/': '/reference/architecture/',
    '/docs/architecture/agent-loop/': '/reference/architecture/agent-loop/',
    '/docs/architecture/plugin-architecture/': '/reference/architecture/plugin-architecture/',
    '/docs/architecture/session-events/': '/reference/architecture/session-events/',
    '/docs/architecture/session-storage/': '/reference/architecture/session-storage/',
    '/reference/keybinds/': '/reference/configuration/keybinds/',
    '/reference/themes/': '/reference/configuration/themes/',
  },
  integrations: [
    astroExpressiveCode(ecConfig),
    mdx(),
    sitemap({
      filter: (page) => {
        if (page.includes('/404')) return false;
        const { pathname } = new URL(page);
        if (pathname === '/docs/' || pathname === '/reference/') return false;
        // Archives are noindex: near-copies of the current pages would compete with them.
        // The notes of a candidate are noindex too: its release repeats them.
        return !pathname.startsWith('/v/') && !/^\/changelog\/.+-/.test(pathname);
      },
      serialize: (item) => ({ ...item, lastmod: modified.get(new URL(item.url).pathname) }),
    }),
  ],
  markdown: {
    processor: unified({
      remarkPlugins: [remarkVersionLinks],
      rehypePlugins: [rehypePageStructure, rehypeDocEnhance],
    }),
  },
});
