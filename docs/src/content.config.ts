import { defineCollection } from 'astro:content';
import { glob } from 'astro/loaders';
import { existsSync, readdirSync } from 'node:fs';
import { z } from 'astro/zod';

const docSchema = z.object({
  title: z.string(),
  description: z.string(),
  order: z.number().default(100),
  hidden: z.boolean().default(false),
});

const latest = defineCollection({
  loader: glob({
    pattern: '**/*.{md,mdx}',
    base: './content/latest',
    // The `.md` pages are made from each body.
    retainBody: true,
    generateId: ({ entry }) => entry.replace(/\.(md|mdx)$/, ''),
  }),
  schema: docSchema,
});

const archivesEnabled = process.env.SERVO_DOCS_ARCHIVES !== '0';

function hasArchivedDocs(): boolean {
  if (!archivesEnabled) return false;
  const dir = new URL('../content/versions/', import.meta.url);
  if (!existsSync(dir)) return false;
  const walk = (url: URL): boolean =>
    readdirSync(url, { withFileTypes: true }).some((entry) => {
      if (entry.isDirectory()) return walk(new URL(`${entry.name}/`, url));
      return /\.(md|mdx)$/.test(entry.name);
    });
  return walk(dir);
}

const archivedLoader = hasArchivedDocs()
  ? glob({
      pattern: '**/*.{md,mdx}',
      base: './content/versions',
      retainBody: false,
      generateId: ({ entry }) => entry.replace(/\.(md|mdx)$/, ''),
    })
  : {
      name: 'empty-archives',
      // `astro check` and a full build leave the archives in the cache, and a page that is in
      // the store is compiled, shown or not.
      load: async ({ store }: { store: { clear: () => void } }) => store.clear(),
    };

const versioned = defineCollection({
  loader: archivedLoader,
  schema: docSchema,
});

const changelog = defineCollection({
  loader: glob({ pattern: '**/*.{md,mdx}', base: './content/changelog' }),
  schema: z.object({
    title: z.string(),
    description: z.string(),
    version: z.string(),
    date: z.union([z.string(), z.date()]).transform((value) =>
      typeof value === 'string' ? value : value.toISOString().slice(0, 10),
    ),
  }),
});

export const collections = { latest, versioned, changelog };
