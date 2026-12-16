// @ts-check
import { defineConfig } from 'astro/config';
import mdx from '@astrojs/mdx';
import sitemap from '@astrojs/sitemap';
import { unified } from '@astrojs/markdown-remark';
import { servoDark, servoLight } from './src/shiki-theme.mjs';
import { remarkVersionLinks, remarkCodeTitle, rehypeDocEnhance } from './src/lib/markdown.ts';

/** @type {import('shiki').ShikiTransformer} */
const codeTitleTransformer = {
  name: 'servo-code-title',
  pre(node) {
    const raw = /** @type {{ __raw?: string } | undefined} */ (this.options.meta)?.__raw;
    const match = typeof raw === 'string' ? raw.match(/(?:^|\s)title="([^"]+)"/) : null;
    if (match) {
      node.properties = { ...node.properties, 'data-title': match[1] };
    }
  },
};

export default defineConfig({
  site: 'https://getservo.dev',
  trailingSlash: 'always',
  output: 'static',
  build: { format: 'directory' },
  integrations: [
    mdx(),
    sitemap({ filter: (page) => !page.includes('/404') }),
  ],
  markdown: {
    shikiConfig: {
      themes: { light: servoLight, dark: servoDark },
      defaultColor: false,
      wrap: false,
      transformers: [codeTitleTransformer],
    },
    processor: unified({
      remarkPlugins: [remarkVersionLinks, remarkCodeTitle],
      rehypePlugins: [rehypeDocEnhance],
    }),
  },
});
