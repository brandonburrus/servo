import { defineCollection } from 'astro:content';
import { glob } from 'astro/loaders';
import { existsSync, readdirSync } from 'node:fs';
import { z } from 'astro/zod';

export const AREAS = ['start', 'concepts', 'builders', 'guides', 'recipes', 'reference'] as const;

const docSchema = z.object({
  title: z.string(),
  description: z.string(),
  area: z.enum(['home', ...AREAS]),
  order: z.number().default(100),
  updated: z.string().optional(),
});

const latest = defineCollection({
  loader: glob({
    pattern: '**/*.{md,mdx}',
    base: './content/latest',
    retainBody: false,
    generateId: ({ entry }) => entry.replace(/\.(md|mdx)$/, ''),
  }),
  schema: docSchema,
});

function hasArchivedDocs(): boolean {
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
  : { name: 'empty-archives', load: async () => {} };

const versioned = defineCollection({
  loader: archivedLoader,
  schema: docSchema,
});

const changelog = defineCollection({
  loader: glob({ pattern: '**/*.{md,mdx}', base: './content/changelog', retainBody: false }),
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
