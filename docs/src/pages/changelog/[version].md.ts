import type { APIRoute } from 'astro';
import { getCollection } from 'astro:content';
import { markdownResponse } from '../../lib/markdown-pages';

export async function getStaticPaths() {
  const entries = await getCollection('changelog');
  return entries.map((entry) => ({ params: { version: entry.data.version }, props: { entry } }));
}

export const GET: APIRoute = ({ props }) => markdownResponse(props.entry);
