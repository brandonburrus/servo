// The index of the manual's parts, per https://llmstxt.org. Each part has its own in `llms/`.
import type { APIRoute } from 'astro';
import { llmsRoot } from '../lib/llms';
import { manualIndexes } from '../lib/nav';
import { manifest } from '../lib/site';

export const GET: APIRoute = async ({ site }) =>
  new Response(llmsRoot(await manualIndexes(), manifest.current, site!), {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
