const root = document.documentElement;

/* ---------- Theme ---------- */
const themeButton = document.getElementById('theme-toggle');
const themeLabel = themeButton?.querySelector('.theme-label');

function currentTheme() {
  if (root.dataset.theme === 'dark' || root.dataset.theme === 'light') return root.dataset.theme;
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

function reflectTheme(theme) {
  if (!themeButton) return;
  const next = theme === 'dark' ? 'light' : 'dark';
  if (themeLabel) themeLabel.textContent = next === 'dark' ? 'Dark' : 'Light';
  themeButton.setAttribute('aria-label', `Switch to ${next} theme`);
}

/* ---------- Header scroll state ---------- */
const siteHeader = document.querySelector('.site-header');
if (siteHeader) {
  let headerTicking = false;
  const updateHeader = () => {
    headerTicking = false;
    siteHeader.dataset.scrolled = window.scrollY > 12 ? 'true' : 'false';
  };
  const onHeaderScroll = () => {
    if (!headerTicking) {
      headerTicking = true;
      requestAnimationFrame(updateHeader);
    }
  };
  updateHeader();
  window.addEventListener('scroll', onHeaderScroll, { passive: true });
}

reflectTheme(currentTheme());

themeButton?.addEventListener('click', () => {
  const next = currentTheme() === 'dark' ? 'light' : 'dark';
  root.dataset.theme = next;
  try {
    localStorage.setItem('servo-theme', next);
  } catch (error) {}
  reflectTheme(next);
});

/* ---------- Mobile nav ---------- */
const menuToggle = document.getElementById('menu-toggle');
const mobileNav = document.getElementById('mobile-nav');

function setMenu(open) {
  if (!menuToggle || !mobileNav) return;
  mobileNav.dataset.open = open ? 'true' : 'false';
  menuToggle.setAttribute('aria-expanded', String(open));
  menuToggle.setAttribute('aria-label', open ? 'Close navigation' : 'Open navigation');
}

menuToggle?.addEventListener('click', () => setMenu(mobileNav?.dataset.open !== 'true'));
mobileNav?.addEventListener('click', (event) => {
  if (event.target.closest('a')) setMenu(false);
});
document.addEventListener('keydown', (event) => {
  if (event.key === 'Escape' && mobileNav?.dataset.open === 'true') {
    setMenu(false);
    menuToggle?.focus();
  }
});

const docsMenuToggle = document.getElementById('docs-menu-toggle');
const docsSidebar = docsMenuToggle?.closest('.docs-sidebar');

function setDocsMenu(open) {
  if (!docsMenuToggle || !docsSidebar) return;
  docsSidebar.dataset.open = open ? 'true' : 'false';
  docsMenuToggle.setAttribute('aria-expanded', String(open));
  docsMenuToggle.setAttribute('aria-label', open ? 'Hide documentation index' : 'Show documentation index');
}

setDocsMenu(false);
docsMenuToggle?.addEventListener('click', () => setDocsMenu(docsSidebar?.dataset.open !== 'true'));
docsSidebar?.addEventListener('click', (event) => {
  if (event.target.closest('.sidebar-body a')) setDocsMenu(false);
});

/* ---------- Version switcher ---------- */
const detailsList = Array.from(document.querySelectorAll('details.version-switcher'));
document.addEventListener('click', (event) => {
  for (const details of detailsList) {
    if (details.open && !details.contains(event.target)) details.open = false;
  }
});
document.addEventListener('keydown', (event) => {
  if (event.key !== 'Escape') return;
  for (const details of detailsList) {
    if (details.open) {
      details.open = false;
      details.querySelector('summary')?.focus();
    }
  }
});

/* ---------- Copy buttons ---------- */
const COPY_ICON = '<svg xmlns="http://www.w3.org/2000/svg" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" class="icon copy-icon" aria-hidden="true"><rect width="14" height="14" x="8" y="8" rx="2" ry="2" /><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" /></svg>';
const CHECK_ICON = '<svg xmlns="http://www.w3.org/2000/svg" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" class="icon check-icon" aria-hidden="true"><path d="M20 6 9 17l-5-5" /></svg>';

async function writeClipboard(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch (error) {
    return false;
  }
}

function flashCopied(button) {
  button.dataset.copied = 'true';
  const label = button.querySelector('.copy-label');
  if (label) label.textContent = 'Copied';
  clearTimeout(button._copyTimer);
  button._copyTimer = setTimeout(() => {
    button.dataset.copied = 'false';
    if (label) label.textContent = 'Copy';
  }, 1600);
}

for (const button of document.querySelectorAll('[data-copy-text]')) {
  button.addEventListener('click', async () => {
    const copied = await writeClipboard(button.dataset.copyText ?? '');
    if (copied) flashCopied(button);
  });
}

for (const pre of document.querySelectorAll('pre[data-code-block]')) {
  const button = document.createElement('button');
  button.type = 'button';
  button.className = 'copy-button';
  button.innerHTML = `${COPY_ICON}${CHECK_ICON}<span class="copy-label">Copy</span>`;
  button.setAttribute('aria-label', 'Copy code to clipboard');
  button.addEventListener('click', async () => {
    const code = pre.querySelector('code')?.innerText ?? pre.innerText;
    let copied = await writeClipboard(code);
    if (!copied) {
      const selection = window.getSelection();
      const range = document.createRange();
      const target = pre.querySelector('code') ?? pre;
      range.selectNodeContents(target);
      selection?.removeAllRanges();
      selection?.addRange(range);
      copied = true;
    }
    if (copied) flashCopied(button);
  });
  pre.appendChild(button);
}

/* ---------- Progressive reveals ---------- */
const reveals = Array.from(document.querySelectorAll('.enter, .reveal'));
const reduceMotion = window.matchMedia('(prefers-reduced-motion: reduce)');

if (reveals.length && !reduceMotion.matches && 'IntersectionObserver' in window) {
  root.dataset.motion = 'on';
  const observer = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        entry.target.dataset.revealed = 'true';
        observer.unobserve(entry.target);
      }
    },
    { rootMargin: '0px 0px -8% 0px', threshold: 0.08 },
  );
  for (const element of reveals) observer.observe(element);
  reduceMotion.addEventListener?.('change', (event) => {
    if (!event.matches) return;
    delete root.dataset.motion;
    observer.disconnect();
  });
}

/* ---------- Table of contents active section ---------- */
const toc = document.getElementById('docs-toc');
if (toc) {
  const links = Array.from(toc.querySelectorAll('a[href^="#"]'));
  const headings = links
    .map((link) => document.getElementById(link.getAttribute('href').slice(1)))
    .filter(Boolean);
  let ticking = false;
  const update = () => {
    ticking = false;
    const offset = 120;
    let active = headings[0];
    for (const heading of headings) {
      if (heading.getBoundingClientRect().top <= offset) active = heading;
    }
    for (const link of links) {
      if (active && link.getAttribute('href') === `#${active.id}`) {
        link.dataset.active = 'true';
      } else {
        delete link.dataset.active;
      }
    }
  };
  const onScroll = () => {
    if (!ticking) {
      ticking = true;
      requestAnimationFrame(update);
    }
  };
  update();
  window.addEventListener('scroll', onScroll, { passive: true });
  window.addEventListener('resize', onScroll);
}

/* ---------- Search ---------- */
const dialog = document.getElementById('search-dialog');
const trigger = document.getElementById('search-trigger');
const input = document.getElementById('search-input');
const closeButton = document.getElementById('search-close');
const versionSelect = document.getElementById('search-version');
const resultsEl = document.getElementById('search-results');
const countEl = document.getElementById('search-count');

let pagefind = null;
let pagefindLoading = null;
let searchToken = 0;
let selectedIndex = -1;
let debounceTimer;

async function loadPagefind() {
  if (pagefind) return pagefind;
  if (!pagefindLoading) {
    pagefindLoading = import(/* @vite-ignore */ '/pagefind/pagefind.js').then(async (mod) => {
      pagefind = mod;
      return mod;
    });
  }
  return pagefindLoading;
}

function setStatus(message) {
  if (!resultsEl) return;
  resultsEl.innerHTML = '';
  const p = document.createElement('p');
  p.className = 'search-status';
  p.textContent = message;
  resultsEl.appendChild(p);
  selectedIndex = -1;
  if (countEl) countEl.textContent = '';
}

function setSelected(index) {
  const links = Array.from(resultsEl?.querySelectorAll('.search-result') ?? []);
  if (!links.length) {
    selectedIndex = -1;
    return;
  }
  selectedIndex = (index + links.length) % links.length;
  links.forEach((link, i) => {
    if (i === selectedIndex) {
      link.dataset.selected = 'true';
      link.scrollIntoView({ block: 'nearest' });
    } else {
      delete link.dataset.selected;
    }
  });
}

function renderResults(items, query) {
  if (!resultsEl) return;
  resultsEl.innerHTML = '';
  selectedIndex = -1;
  if (!items.length) {
    if (countEl) countEl.textContent = '0 results';
    const p = document.createElement('p');
    p.className = 'search-status';
    p.textContent = versionSelect?.value === 'all'
      ? `No pages match "${query}".`
      : `No pages match "${query}" in ${versionSelect?.value} docs. Try All versions.`;
    resultsEl.appendChild(p);
    return;
  }
  if (countEl) countEl.textContent = `${items.length} result${items.length === 1 ? '' : 's'}`;
  items.forEach((data, index) => {
    const link = document.createElement('a');
    link.className = 'search-result';
    link.href = data.url;
    link.id = `search-result-${index}`;
    if (selectedIndex === index) link.dataset.selected = 'true';

    const title = document.createElement('span');
    title.className = 'search-result-title';
    title.textContent = (data.meta?.title ?? 'Untitled').replace(/\s+\|\s+Servo docs$/, '');

    const version = document.createElement('span');
    version.className = 'search-result-version';
    version.textContent = data.meta?.version ?? '';

    const excerpt = document.createElement('span');
    excerpt.className = 'search-result-excerpt';
    excerpt.innerHTML = data.excerpt ?? '';

    link.append(title, version, excerpt);
    resultsEl.appendChild(link);
  });
  setSelected(0);
}

async function runSearch() {
  const query = input?.value.trim() ?? '';
  const token = ++searchToken;
  if (!query) {
    setStatus('Type to search the docs.');
    return;
  }
  setStatus('Searching...');
  try {
    const pf = await loadPagefind();
    if (token !== searchToken) return;
    const selectedVersion = versionSelect?.value ?? 'all';
    const options = { excerptLength: 24 };
    if (selectedVersion !== 'all') options.filters = { version: selectedVersion };
    const search = await pf.search(query, options);
    if (token !== searchToken) return;
    const items = await Promise.all(search.results.slice(0, 20).map((result) => result.data()));
    if (token !== searchToken) return;
    renderResults(items, query);
  } catch (error) {
    if (token !== searchToken) return;
    setStatus('Search is unavailable in this build.');
  }
}

async function openSearch() {
  if (!dialog) return;
  if (!dialog.open) dialog.showModal();
  input?.focus();
  input?.select();
  try {
    await loadPagefind();
  } catch (error) {
    setStatus('Search is unavailable in this build.');
  }
}

function closeSearch() {
  if (dialog?.open) dialog.close();
}

trigger?.addEventListener('click', openSearch);
closeButton?.addEventListener('click', closeSearch);
dialog?.addEventListener('click', (event) => {
  if (event.target === dialog) closeSearch();
});
input?.addEventListener('input', () => {
  clearTimeout(debounceTimer);
  debounceTimer = setTimeout(runSearch, 120);
});
versionSelect?.addEventListener('change', runSearch);
input?.addEventListener('keydown', (event) => {
  if (event.key === 'ArrowDown') {
    event.preventDefault();
    setSelected(selectedIndex + 1);
  } else if (event.key === 'ArrowUp') {
    event.preventDefault();
    setSelected(selectedIndex - 1);
  } else if (event.key === 'Enter') {
    const selected = resultsEl?.querySelector('.search-result[data-selected="true"]') ?? resultsEl?.querySelector('.search-result');
    if (selected) {
      event.preventDefault();
      selected.click();
    }
  }
});
document.addEventListener('keydown', (event) => {
  const target = event.target;
  const typing =
    target instanceof HTMLElement &&
    (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.tagName === 'SELECT' || target.isContentEditable);
  if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') {
    event.preventDefault();
    openSearch();
  } else if (event.key === '/' && !typing && !dialog?.open) {
    event.preventDefault();
    openSearch();
  }
});
