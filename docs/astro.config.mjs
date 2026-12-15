// @ts-check
import { defineConfig } from 'astro/config';
import mdx from '@astrojs/mdx';
import sitemap from '@astrojs/sitemap';
import { unified } from '@astrojs/markdown-remark';
import { servoDark, servoLight } from './src/shiki-theme.mjs';
import { remarkVersionLinks, remarkCodeTitle, rehypeDocEnhance } from './src/lib/markdown.ts';

export default defineConfig({
  site: 'https://getservo.dev',
  trailingSlash: 'always',
  output: 'static',
  build: { format: 'directory' },
  integrations: [
    mdx(),
    sitemap({ filter: (page) => !page.includes('/404') && !page.includes('/design-preview') }),
  ],
  markdown: {
    shikiConfig: {
      themes: { light: servoLight, dark: servoDark },
      defaultColor: false,
      wrap: false,
    },
    processor: unified({
      remarkPlugins: [remarkVersionLinks, remarkCodeTitle],
      rehypePlugins: [rehypeDocEnhance],
    }),
  },
});
