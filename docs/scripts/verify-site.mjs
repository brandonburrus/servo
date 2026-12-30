#!/usr/bin/env node
// Verifies the built site: every local href/src resolves to a file in dist,
// every archived release has an entry page, and deployment artifacts exist.
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, extname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { readManifest, videosRequired } from './videos.mjs';

const DOCS_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const IGNORED_SCHEMES = /^(?:[a-z][a-z0-9+.-]*:|\/\/)/i;

function walk(dir, files = []) {
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    if (statSync(full).isDirectory()) walk(full, files);
    else files.push(full);
  }
  return files;
}

function localTarget(dist, raw) {
  const decoded = decodeURIComponent(raw);
  const pathname = decoded.split('#')[0].split('?')[0];
  if (!pathname.startsWith('/')) return null;
  const clean = pathname.replace(/^\/+/, '');
  const candidates = [];
  if (pathname.endsWith('/')) candidates.push(join(dist, clean, 'index.html'));
  else {
    candidates.push(join(dist, clean));
    candidates.push(join(dist, clean, 'index.html'));
    if (!extname(clean)) candidates.push(join(dist, `${clean}.html`));
  }
  return candidates.find((candidate) => existsSync(candidate) && statSync(candidate).isFile()) ?? null;
}

/** The most a fetched index may take of a model's context. */
const MAX_INDEX_BYTES = 10 * 1024;

/** A page that says `hidden: true` is in no sidebar, so no index lists it either. */
function isHidden(root, page) {
  const source = join(root, 'content/latest', page.replace(/^\/docs\//, '/').replace(/\.md$/, '.mdx'));
  return existsSync(source) && /^---\n(?:(?!---).*\n)*?hidden: true\n/.test(readFileSync(source, 'utf8'));
}

/** `llms.txt` and the indexes it links to are small, their links work, and they miss no page. */
function verifyMarkdownIndex(dist, root) {
  if (!existsSync(join(dist, 'llms.txt'))) return ['missing llms.txt'];
  const errors = [];
  const listed = new Set(['/llms.txt']);
  // A set gives what is added to it while it is walked, so this follows each index once.
  for (const path of listed) {
    if (!/^\/llms(\/[^/]+)?\.txt$/.test(path)) continue;
    const name = path.slice(1);
    const text = readFileSync(join(dist, name), 'utf8');
    const size = Buffer.byteLength(text);
    if (size > MAX_INDEX_BYTES) errors.push(`${name}: ${size} bytes, over the ${MAX_INDEX_BYTES} an index may have`);
    const links = [...text.matchAll(/\]\(https:\/\/getservo\.dev([^)]*)\)/g)].map((link) => link[1]);
    if (links.length === 0) errors.push(`${name} links to no page`);
    for (const link of links) {
      if (localTarget(dist, link)) listed.add(link);
      else errors.push(`${name}: broken link "${link}"`);
    }
  }
  for (const section of ['docs', 'reference']) {
    const folder = join(dist, section);
    if (!existsSync(folder)) continue;
    for (const file of readdirSync(folder, { recursive: true })) {
      const page = `/${section}/${file.replaceAll('\\', '/')}`;
      if (page.endsWith('.md') && !listed.has(page) && !isHidden(root, page)) errors.push(`llms.txt: no index lists "${page}"`);
    }
  }
  return errors;
}

/** Search engines see one edition: archives stay out of the index, and current titles are distinct. */
function verifyIndexing(dist, htmlFiles) {
  const errors = [];
  const pagesByTitle = new Map();
  for (const file of htmlFiles) {
    const html = readFileSync(file, 'utf8');
    const page = `/${relative(dist, file).replaceAll('\\', '/')}`;
    const noindex = /<meta name="robots" content="noindex"/.test(html);
    if (page.startsWith('/v/')) {
      if (!noindex) errors.push(`${page}: archived page must be noindex`);
      continue;
    }
    const title = html.match(/<title>([^<]*)<\/title>/)?.[1];
    if (noindex || !title) continue;
    if (pagesByTitle.has(title)) {
      errors.push(`${page}: title "${title}" is already used by ${pagesByTitle.get(title)}`);
    } else pagesByTitle.set(title, page);
  }
  for (const name of readdirSync(dist).filter((name) => /^sitemap.*\.xml$/.test(name))) {
    const archived = readFileSync(join(dist, name), 'utf8').match(/<loc>[^<]*\/v\/[^<]*<\/loc>/g) ?? [];
    if (archived.length > 0) errors.push(`${name}: lists ${archived.length} archived pages`);
  }
  return errors;
}

export function verifySite(dist, root = DOCS_ROOT, options = {}) {
  const archives = options.archives ?? process.env.SERVO_DOCS_ARCHIVES !== '0';
  const errors = [];
  // A build that could not reach the videos is whole without them, unless it is deployed.
  const optional = new Set(
    (options.videosRequired ?? videosRequired()) || !existsSync(join(root, 'videos.json'))
      ? []
      : Object.keys(readManifest(root).files).map((file) => `/videos/${file}`),
  );
  const htmlFiles = walk(dist).filter((file) => file.endsWith('.html'));
  if (htmlFiles.length === 0) errors.push('dist contains no HTML pages');

  for (const file of htmlFiles) {
    const html = readFileSync(file, 'utf8');
    const page = `/${relative(dist, file).replaceAll('\\', '/')}`;
    const attr = /(?:href|src)\s*=\s*"([^"]*)"/g;
    for (const match of html.matchAll(attr)) {
      const raw = match[1].trim();
      if (!raw || raw.startsWith('#') || IGNORED_SCHEMES.test(raw)) continue;
      if (!raw.startsWith('/')) {
        errors.push(`${page}: relative link "${raw}" (root-relative required)`);
        continue;
      }
      if (!localTarget(dist, raw) && !optional.has(raw)) errors.push(`${page}: broken local link "${raw}"`);
    }
    // A copied command with a typographic dash or quote in it does not run.
    for (const [, text] of html.matchAll(/data-copy-text="([^"]*)"/g)) {
      if (/[\u2013\u2014\u2018\u2019\u201c\u201d\u2026]/.test(text)) {
        errors.push(`${page}: copied text has typographic punctuation "${text}"`);
      }
    }
  }

  const manifest = JSON.parse(readFileSync(join(root, 'versions.json'), 'utf8'));
  for (const release of manifest.releases) {
    if (release.version === manifest.current) {
      if (!existsSync(join(dist, 'docs', 'index.html'))) errors.push('missing /docs/index.html');
    } else if (archives && release.archived) {
      if (!existsSync(join(dist, 'v', release.version, 'index.html'))) {
        errors.push(`missing archive entry /v/${release.version}/index.html`);
      }
    }
  }

  const cname = join(dist, 'CNAME');
  if (!existsSync(cname)) errors.push('missing dist/CNAME (custom domain)');
  else if (readFileSync(cname, 'utf8').trim() !== 'getservo.dev') {
    errors.push('dist/CNAME must name getservo.dev');
  }
  if (!existsSync(join(dist, 'pagefind', 'pagefind.js'))) errors.push('missing Pagefind index');
  if (!existsSync(join(dist, 'sitemap-index.xml'))) errors.push('missing sitemap');
  errors.push(...verifyMarkdownIndex(dist, root));
  errors.push(...verifyIndexing(dist, htmlFiles));

  return { htmlFiles: htmlFiles.length, errors };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const dist = join(DOCS_ROOT, 'dist');
  if (!existsSync(dist)) {
    console.error('verify-site: dist does not exist; run npm run build first');
    process.exit(1);
  }
  const result = verifySite(dist);
  if (result.errors.length > 0) {
    for (const error of result.errors) console.error(`verify-site: ${error}`);
    process.exit(1);
  }
  console.log(`verify-site: checked ${result.htmlFiles} pages, all local links resolve`);
}
