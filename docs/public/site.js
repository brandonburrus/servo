const root = document.documentElement;

/* Pagefind stays loaded across client-side navigations. */
let pagefind = null;
let pagefindLoading = null;

let pageCleanup = null;

function initPage() {
  const controller = new AbortController();
  const { signal } = controller;
  const copyTimers = new Set();
  let revealObserver = null;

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
    window.addEventListener('scroll', onHeaderScroll, { passive: true, signal });
  }

  reflectTheme(currentTheme());

  themeButton?.addEventListener(
    'click',
    () => {
      const next = currentTheme() === 'dark' ? 'light' : 'dark';
      root.dataset.theme = next;
      try {
        localStorage.setItem('servo-theme', next);
      } catch (error) {}
      reflectTheme(next);
    },
    { signal },
  );

  /* ---------- Mobile nav ---------- */
  const menuToggle = document.getElementById('menu-toggle');
  const mobileNav = document.getElementById('mobile-nav');

  function setMenu(open) {
    if (!menuToggle || !mobileNav) return;
    mobileNav.dataset.open = open ? 'true' : 'false';
    menuToggle.setAttribute('aria-expanded', String(open));
    menuToggle.setAttribute('aria-label', open ? 'Close navigation' : 'Open navigation');
  }

  menuToggle?.addEventListener('click', () => setMenu(mobileNav?.dataset.open !== 'true'), { signal });
  mobileNav?.addEventListener(
    'click',
    (event) => {
      if (event.target.closest('a')) setMenu(false);
    },
    { signal },
  );
  document.addEventListener(
    'keydown',
    (event) => {
      if (event.key === 'Escape' && mobileNav?.dataset.open === 'true') {
        setMenu(false);
        menuToggle?.focus();
      }
    },
    { signal },
  );

  const docsMenuToggle = document.getElementById('docs-menu-toggle');
  const docsSidebar = docsMenuToggle?.closest('.docs-sidebar');

  function setDocsMenu(open) {
    if (!docsMenuToggle || !docsSidebar) return;
    docsSidebar.dataset.open = open ? 'true' : 'false';
    docsMenuToggle.setAttribute('aria-expanded', String(open));
    docsMenuToggle.setAttribute('aria-label', open ? 'Hide documentation index' : 'Show documentation index');
  }

  setDocsMenu(false);
  docsMenuToggle?.addEventListener('click', () => setDocsMenu(docsSidebar?.dataset.open !== 'true'), { signal });
  docsSidebar?.addEventListener(
    'click',
    (event) => {
      if (event.target.closest('.sidebar-body a')) setDocsMenu(false);
    },
    { signal },
  );

  for (const button of document.querySelectorAll('.sidebar-disclosure')) {
    button.addEventListener(
      'click',
      () => {
        const item = button.closest('.sidebar-item');
        const panelId = button.getAttribute('aria-controls');
        const panel = panelId ? document.getElementById(panelId) : null;
        if (!item || !panel) return;
        const collapsed = button.getAttribute('aria-expanded') !== 'false';
        button.setAttribute('aria-expanded', String(!collapsed));
        panel.dataset.collapsed = String(collapsed);
        panel.inert = collapsed;
      },
      { signal },
    );
  }

  /* ---------- Version switcher ---------- */
  const detailsList = Array.from(document.querySelectorAll('details.version-switcher'));
  for (const details of detailsList) {
    const search = details.querySelector('.version-search-input');
    const options = Array.from(details.querySelectorAll('.version-options li'));
    const empty = details.querySelector('.version-empty');

    const applyFilter = () => {
      const query = search?.value.trim().toLowerCase() ?? '';
      let visible = 0;
      for (const option of options) {
        const matches = !query || (option.dataset.version ?? '').includes(query);
        option.hidden = !matches;
        if (matches) visible += 1;
      }
      if (empty) empty.hidden = visible > 0;
    };

    search?.addEventListener('input', applyFilter, { signal });
    search?.addEventListener(
      'keydown',
      (event) => {
        if (event.key !== 'Enter') return;
        const first = options.find((option) => !option.hidden);
        const link = first?.querySelector('a');
        if (!link) return;
        event.preventDefault();
        link.click();
      },
      { signal },
    );
    details.addEventListener(
      'toggle',
      () => {
        if (search) search.value = '';
        applyFilter();
        if (details.open && search) requestAnimationFrame(() => search.focus());
      },
      { signal },
    );
  }

  document.addEventListener(
    'click',
    (event) => {
      for (const details of detailsList) {
        if (details.open && !details.contains(event.target)) details.open = false;
      }
    },
    { signal },
  );
  document.addEventListener(
    'keydown',
    (event) => {
      if (event.key !== 'Escape') return;
      for (const details of detailsList) {
        if (details.open) {
          details.open = false;
          details.querySelector('summary')?.focus();
        }
      }
    },
    { signal },
  );

  /* ---------- Copy buttons ---------- */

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
    copyTimers.delete(button._copyTimer);
    button._copyTimer = setTimeout(() => {
      copyTimers.delete(button._copyTimer);
      button.dataset.copied = 'false';
      if (label) label.textContent = 'Copy';
    }, 1600);
    copyTimers.add(button._copyTimer);
  }

  for (const button of document.querySelectorAll('[data-copy-text]')) {
    button.addEventListener(
      'click',
      async () => {
        const copied = await writeClipboard(button.dataset.copyText ?? '');
        if (copied) flashCopied(button);
      },
      { signal },
    );
  }

  /* ---------- Progressive reveals ---------- */
  const reveals = Array.from(document.querySelectorAll('.enter, .reveal'));
  const reduceMotion = window.matchMedia('(prefers-reduced-motion: reduce)');

  if (reveals.length && !reduceMotion.matches && 'IntersectionObserver' in window) {
    root.dataset.motion = 'on';
    revealObserver = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          entry.target.dataset.revealed = 'true';
          revealObserver.unobserve(entry.target);
        }
      },
      { rootMargin: '0px 0px -8% 0px', threshold: 0.08 },
    );
    for (const element of reveals) revealObserver.observe(element);
    reduceMotion.addEventListener?.(
      'change',
      (event) => {
        if (!event.matches) return;
        delete root.dataset.motion;
        revealObserver?.disconnect();
      },
      { signal },
    );
  } else {
    delete root.dataset.motion;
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
    window.addEventListener('scroll', onScroll, { passive: true, signal });
    window.addEventListener('resize', onScroll, { signal });
  }

  /* ---------- Search ---------- */
  const dialog = document.getElementById('search-dialog');
  const trigger = document.getElementById('search-trigger');
  const input = document.getElementById('search-input');
  const closeButton = document.getElementById('search-close');
  const versionSelect = document.getElementById('search-version');
  const resultsEl = document.getElementById('search-results');
  const countEl = document.getElementById('search-count');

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
    input?.removeAttribute('aria-activedescendant');
    if (countEl) countEl.textContent = '';
  }

  function setSelected(index) {
    const links = Array.from(resultsEl?.querySelectorAll('.search-result') ?? []);
    if (!links.length) {
      selectedIndex = -1;
      input?.removeAttribute('aria-activedescendant');
      return;
    }
    selectedIndex = (index + links.length) % links.length;
    links.forEach((link, i) => {
      if (i === selectedIndex) {
        link.dataset.selected = 'true';
        input?.setAttribute('aria-activedescendant', link.id);
        link.scrollIntoView({ block: 'nearest' });
      } else {
        delete link.dataset.selected;
      }
    });
  }

  function renderResults(items, query, total) {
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
      input?.removeAttribute('aria-activedescendant');
      return;
    }
    const count = total ?? items.length;
    if (countEl) countEl.textContent = `${count} result${count === 1 ? '' : 's'}`;
    items.forEach((data, index) => {
      const link = document.createElement('a');
      link.className = 'search-result';
      link.href = data.url;
      link.id = `search-result-${index}`;

      const head = document.createElement('span');
      head.className = 'search-result-head';

      const title = document.createElement('span');
      title.className = 'search-result-title';
      title.textContent = (data.meta?.title ?? 'Untitled').replace(/\s+\|\s+Servo docs$/, '');

      const versionValue = data.meta?.version ?? '';
      head.append(title);
      if (versionValue) {
        const version = document.createElement('span');
        version.className = 'search-result-version';
        version.textContent = /^\d/.test(versionValue) ? `v${versionValue}` : versionValue;
        head.append(version);
      }

      const excerpt = document.createElement('span');
      excerpt.className = 'search-result-excerpt';
      excerpt.innerHTML = data.excerpt ?? '';
      link.append(head, excerpt);
      link.addEventListener('pointerenter', () => {
        if (selectedIndex !== index) setSelected(index);
      });
      resultsEl.appendChild(link);
    });
    setSelected(0);
  }

  async function runSearch() {
    const query = input?.value.trim() ?? '';
    const token = ++searchToken;
    if (!query) {
      setStatus('Type to search documentation, reference, and release notes.');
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
      const total = search.results.length;
      const items = await Promise.all(search.results.slice(0, 20).map((result) => result.data()));
      if (token !== searchToken) return;
      renderResults(items, query, total);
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

  trigger?.addEventListener('click', openSearch, { signal });
  closeButton?.addEventListener('click', closeSearch, { signal });
  dialog?.addEventListener(
    'click',
    (event) => {
      if (event.target === dialog) closeSearch();
    },
    { signal },
  );
  input?.addEventListener(
    'input',
    () => {
      clearTimeout(debounceTimer);
      debounceTimer = setTimeout(runSearch, 120);
    },
    { signal },
  );
  versionSelect?.addEventListener('change', runSearch, { signal });
  input?.addEventListener(
    'keydown',
    (event) => {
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
    },
    { signal },
  );
  document.addEventListener(
    'keydown',
    (event) => {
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
    },
    { signal },
  );

  return () => {
    controller.abort();
    revealObserver?.disconnect();
    delete root.dataset.motion;
    for (const timer of copyTimers) clearTimeout(timer);
    copyTimers.clear();
    clearTimeout(debounceTimer);
    searchToken += 1;
  };
}

let bootedInSwap = false;

function bootPage() {
  pageCleanup?.();
  pageCleanup = initPage();
}

function bindLifecycle() {
  if (window.__servoDocsLifecycle) return;
  window.__servoDocsLifecycle = true;

  document.addEventListener('astro:before-swap', (event) => {
    const nextRoot = event.newDocument?.documentElement;
    if (nextRoot && root.dataset.theme) nextRoot.dataset.theme = root.dataset.theme;
    bootedInSwap = false;
    pageCleanup?.();
    pageCleanup = null;
  });
  document.addEventListener('astro:after-swap', () => {
    bootedInSwap = true;
    bootPage();
  });
  document.addEventListener('astro:page-load', () => {
    if (bootedInSwap) return;
    bootPage();
  });
}

bindLifecycle();
