// @ts-check
import { defineConfig } from 'astro/config';
import mdx from '@astrojs/mdx';
import sitemap from '@astrojs/sitemap';
import { unified } from '@astrojs/markdown-remark';
import { astroExpressiveCode, defineEcConfig } from 'astro-expressive-code';
import { tuiDark, tuiLight, tuiTokenTransformer } from './src/tui-theme.mjs';
import { remarkVersionLinks, rehypeDocEnhance } from './src/lib/markdown.ts';

const ecConfig = defineEcConfig({
  themes: [tuiLight, tuiDark],
  useDarkModeMediaQuery: false,
  minSyntaxHighlightingColorContrast: 0,
  defaultProps: {
    wrap: false,
    overridesByLang: {
      'ansi,bash,console,fish,nu,nushell,powershell,ps,ps1,psd1,psm1,sh,shell,shellscript,shellsession,zsh': {
        frame: 'none',
      },
      rust: { title: 'Rust' },
      json: { title: 'JSON' },
      jsonc: { title: 'JSONC' },
      toml: { title: 'TOML' },
      text: { title: 'Text' },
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
    codeFontSize: '0.84rem',
    codeLineHeight: '1.72',
    codePaddingBlock: '0.4375rem',
    codePaddingInline: '0.8125rem',
    codeBackground: 'var(--code-bg)',
    codeForeground: 'var(--code-fg)',
    codeSelectionBackground: 'var(--code-selected)',
    gutterForeground: 'var(--code-dim)',
    uiFontFamily: 'var(--sans)',
    uiFontSize: '0.74rem',
    uiFontWeight: '600',
    uiLineHeight: '1.2',
    uiPaddingBlock: '1.05rem',
    uiPaddingInline: '1rem',
    frames: {
      frameBoxShadowCssValue: 'none',
      editorBackground: 'var(--code-bg)',
      editorTabBarBackground: 'var(--code-band)',
      editorTabBarBorderColor: 'var(--code-border)',
      editorTabBarBorderBottomColor: 'var(--code-border)',
      editorTabBorderRadius: '10px',
      editorActiveTabBackground: 'var(--code-bg)',
      editorActiveTabForeground: 'var(--code-fg)',
      editorActiveTabBorderColor: 'var(--code-border)',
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

export default defineConfig({
  site: 'https://getservo.dev',
  trailingSlash: 'always',
  output: 'static',
  build: { format: 'directory' },
  devToolbar: { enabled: false },
  integrations: [
    astroExpressiveCode(ecConfig),
    mdx(),
    sitemap({
      filter: (page) => {
        if (page.includes('/404')) return false;
        const { pathname } = new URL(page);
        if (pathname === '/docs/' || pathname === '/reference/') return false;
        return !/^\/v\/[^/]+\/(docs|reference)\/$/.test(pathname);
      },
    }),
  ],
  markdown: {
    processor: unified({
      remarkPlugins: [remarkVersionLinks],
      rehypePlugins: [rehypeDocEnhance],
    }),
  },
});
