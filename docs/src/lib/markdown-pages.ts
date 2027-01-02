import { getCollection, type CollectionEntry } from 'astro:content';
import { docKeyOf } from './nav';
import { plainPage } from './plain-markdown';
import { docRouteSlug, parseDocKey, type Section } from './versioning';

/** One `.md` route for each current page of `section`, beside its HTML page. */
export async function markdownPaths(section: Section) {
  const entries = await getCollection('latest');
  return entries
    .filter((entry) => parseDocKey(docKeyOf(entry)).section === section)
    .map((entry) => {
      const key = docKeyOf(entry);
      const slug = section === 'docs' ? docRouteSlug(key) : parseDocKey(key).slug;
      return { params: { slug }, props: { entry } };
    });
}

export function markdownResponse(entry: CollectionEntry<'latest' | 'changelog'>): Response {
  return new Response(plainPage(entry.data, entry.body ?? ''), {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
}
