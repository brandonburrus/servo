// When each page last changed, for the sitemap.
import { execFileSync } from 'node:child_process';
import { docRouteSlug, sectionOfKey } from './versioning.ts';

const COMMIT = '>';

function routeOf(file: string): string | undefined {
  if (file === 'src/pages/index.astro') return '/';
  if (file.startsWith('content/changelog/')) return '/changelog/';
  const key = file.match(/^content\/latest\/(.+)\.mdx?$/)?.[1];
  return key && key !== 'home' ? `/${sectionOfKey(key)}/${docRouteSlug(key)}/` : undefined;
}

/** Reads `git log --name-only`, newest commit first, into the date each route last changed. */
export function parseLastModified(log: string): Map<string, string> {
  const dates = new Map<string, string>();
  let date = '';
  for (const line of log.split('\n')) {
    if (line.startsWith(COMMIT)) date = line.slice(COMMIT.length);
    const route = routeOf(line);
    if (route && !dates.has(route)) dates.set(route, date);
  }
  return dates;
}

/** Empty in a shallow clone, where git dates every file to the oldest commit it has. */
export function lastModified(): Map<string, string> {
  const git = (...args: string[]) => execFileSync('git', args, { encoding: 'utf8', maxBuffer: 2 ** 28 });
  if (git('rev-parse', '--is-shallow-repository').trim() === 'true') return new Map();
  return parseLastModified(
    git(
      'log', `--format=${COMMIT}%cI`, '--name-only', '--relative', '--',
      'content/latest', 'content/changelog', 'src/pages/index.astro',
    ),
  );
}
