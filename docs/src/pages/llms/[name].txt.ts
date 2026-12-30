// The pages of one part of the manual, as Markdown. `/llms.txt` lists the parts.
import type { APIRoute, GetStaticPaths } from 'astro';
import { llmsPart, type LlmsIndex } from '../../lib/llms';
import { manualIndexes } from '../../lib/nav';
import { manifest } from '../../lib/site';

export const getStaticPaths: GetStaticPaths = async () =>
  (await manualIndexes()).indexes.map((index) => ({ params: { name: index.name }, props: { index } }));

export const GET: APIRoute = ({ props, site }) =>
  new Response(llmsPart((props as { index: LlmsIndex }).index, manifest.current, site!), {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
