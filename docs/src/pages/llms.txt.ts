// The index of the current pages as Markdown, per https://llmstxt.org.
import type { APIRoute } from 'astro';
import { flattenedNav, latestEntries, sectionNavGroups } from '../lib/nav';
import { manifest } from '../lib/site';
import { SECTION_ORDER } from '../lib/versioning';

export const GET: APIRoute = async ({ site }) => {
  const entries = await latestEntries();
  const lines = [
    '# Servo',
    '',
    `> The manual for Servo ${manifest.current}, an AI agent for your terminal. Each link is one page as Markdown.`,
  ];
  for (const section of SECTION_ORDER) {
    for (const group of sectionNavGroups(entries, manifest.current, section)) {
      lines.push('', `## ${group.label}`, '');
      for (const page of flattenedNav([group])) {
        const url = new URL(page.href.replace(/\/$/, '.md'), site);
        lines.push(`- [${page.title}](${url}): ${page.description}`);
      }
    }
  }
  return new Response(`${lines.join('\n')}\n`, {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
};
