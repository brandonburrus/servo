const root = document.documentElement;

/* Pagefind stays loaded across client-side navigations. */
let pagefind = null;
let pagefindLoading = null;

let pageCleanup = null;

function initPage() {
  const controller = new AbortController();
  const { signal } = controller;
  const copyTimers = new Set();

  /* ---------- Theme ---------- */
  const themeButtons = Array.from(document.querySelectorAll('.theme-toggle'));

  function currentTheme() {
    if (root.dataset.theme === 'dark' || root.dataset.theme === 'light') return root.dataset.theme;
    return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  }

  function reflectTheme(theme) {
    const next = theme === 'dark' ? 'light' : 'dark';
    for (const button of themeButtons) {
      const label = button.querySelector('.theme-label');
      if (label) label.textContent = next === 'dark' ? 'Dark' : 'Light';
      button.setAttribute('aria-label', `Switch to ${next} theme`);
    }
  }

  /* ---------- Footer docking ---------- */
  const footer = document.querySelector('.liquid-root--footer');
  if (footer) {
    let footerTicking = false;
    let footerObserver = null;
    const updateFooter = () => {
      footerTicking = false;
      const maxScroll = Math.max(0, document.documentElement.scrollHeight - window.innerHeight);
      const atBottom = window.scrollY >= maxScroll - 1;
      const gap = parseFloat(getComputedStyle(root).getPropertyValue('--footer-gap')) || 0;
      if (atBottom) {
        const height = Math.ceil(footer.getBoundingClientRect().height);
        document.body.style.setProperty('--footer-dock-space', `${height + gap}px`);
        document.body.classList.add('has-footer-docked');
        footer.dataset.docked = 'true';
      } else if (footer.dataset.docked === 'true') {
        document.body.classList.remove('has-footer-docked');
        document.body.style.removeProperty('--footer-dock-space');
        delete footer.dataset.docked;
      }
      /* The sidebar gives up the part of the screen that the footer takes. */
      const visible = Math.max(0, window.innerHeight - footer.getBoundingClientRect().top + gap);
      document.body.style.setProperty('--footer-visible', `${visible}px`);
    };
    const onFooterScroll = () => {
      if (!footerTicking) {
        footerTicking = true;
        requestAnimationFrame(updateFooter);
      }
    };
    updateFooter();
    footerObserver = new ResizeObserver(onFooterScroll);
    footerObserver.observe(footer);
    const main = document.querySelector('main');
    if (main) footerObserver.observe(main);
    window.addEventListener('scroll', onFooterScroll, { passive: true, signal });
    window.addEventListener('resize', onFooterScroll, { passive: true, signal });
    signal.addEventListener(
      'abort',
      () => {
        footerObserver?.disconnect();
        document.body.classList.remove('has-footer-docked');
        document.body.style.removeProperty('--footer-dock-space');
      },
      { once: true },
    );
  }

  /* ---------- Videos ---------- */
  function setLoading(frame, loading) {
    frame.toggleAttribute('data-loading', loading);
    frame.setAttribute('aria-busy', String(loading));
  }

  /* Only the poster of the page's theme loads, so a theme change can start another one. */
  function reflectPoster(link) {
    if (!link.isConnected) return;
    const poster = link.querySelector(`.doc-video-poster--${currentTheme()}`);
    setLoading(link.parentElement, !poster.complete);
  }

  /* iPhones on iOS 27 refuse a video that has an English <track> when it starts to load, with
     MEDIA_ERR_SRC_NOT_SUPPORTED. So its captions join once its metadata is there, and leave
     before it gets another source. */
  function addCaptions(player) {
    const captions = document.createElement('track');
    captions.kind = 'captions';
    captions.srclang = 'en';
    captions.label = 'English';
    captions.src = player.dataset.captions;
    player.append(captions);
    if (player.dataset.captionsMode) captions.track.mode = player.dataset.captionsMode;
  }

  function setSource(player, source) {
    const captions = player.querySelector('track');
    if (captions) {
      player.dataset.captionsMode = captions.track.mode;
      captions.remove();
    }
    player.src = source;
  }

  /* Both editions of a video are cut alike, so a theme change goes on at the same moment. */
  function matchVideo(player, theme) {
    const source = player.dataset[theme];
    if (!source || player.getAttribute('src') === source) return;
    const { currentTime, paused, ended, playbackRate } = player;
    player.removeAttribute('poster');
    setLoading(player.parentElement, true);
    setSource(player, source);
    player.addEventListener(
      'loadedmetadata',
      () => {
        player.currentTime = currentTime;
        player.playbackRate = playbackRate;
        if (!paused && !ended) player.play().catch(() => {});
      },
      { once: true, signal },
    );
  }

  function matchVideos(theme) {
    for (const player of document.querySelectorAll('.doc-video-player')) matchVideo(player, theme);
    for (const link of document.querySelectorAll('.doc-video-open')) reflectPoster(link);
  }

  for (const link of document.querySelectorAll('.doc-video-open')) {
    for (const poster of link.querySelectorAll('.doc-video-poster')) {
      poster.addEventListener('load', () => reflectPoster(link), { signal });
      poster.addEventListener('error', () => reflectPoster(link), { signal });
    }
    reflectPoster(link);
    link.addEventListener(
      'click',
      (event) => {
        /* A modified click opens the file in a tab of its own, as any link does. */
        if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        const player = document.createElement('video');
        player.className = 'doc-video-player';
        player.controls = true;
        player.playsInline = true;
        player.dataset.light = link.dataset.light;
        player.dataset.dark = link.dataset.dark;
        player.setAttribute('aria-label', link.dataset.title);
        player.dataset.captions = link.dataset.captions;
        player.addEventListener('loadedmetadata', () => addCaptions(player), { signal });
        setSource(player, link.dataset[currentTheme()]);
        player.poster = link.querySelector(`.doc-video-poster--${currentTheme()}`).src;
        const frame = link.parentElement;
        const note = frame.parentElement.querySelector('.doc-video-note');
        note.textContent = '';
        /* A browser that saves data can stop at the metadata of a paused video. */
        player.addEventListener('loadedmetadata', () => player.paused && setLoading(frame, false), { signal });
        player.addEventListener('loadeddata', () => setLoading(frame, false), { signal });
        player.addEventListener(
          'error',
          () => {
            const focused = document.activeElement === player;
            player.replaceWith(link);
            reflectPoster(link);
            if (focused) link.focus();
            note.textContent = 'The video did not load. Check your connection, then try again.';
          },
          { signal },
        );
        link.replaceWith(player);
        setLoading(frame, true);
        player.focus();
        player.play().catch(() => {});
      },
      { signal },
    );
  }

  reflectTheme(currentTheme());

  for (const button of themeButtons) {
    button.addEventListener(
      'click',
      () => {
        const next = currentTheme() === 'dark' ? 'light' : 'dark';
        root.dataset.theme = next;
        try {
          localStorage.setItem('servo-theme', next);
        } catch (error) {}
        reflectTheme(next);
        matchVideos(next);
      },
      { signal },
    );
  }

  /* ---------- Mobile nav ---------- */
  const menuToggle = document.getElementById('menu-toggle');
  const mobileNav = document.getElementById('mobile-nav');
  const mobileBackdrop = document.querySelector('.mobile-nav-backdrop');
  const reduceMotionQuery = window.matchMedia('(prefers-reduced-motion: reduce)');

  function revealInContainer(element, container, behavior) {
    if (!element || !container) return;
    const margin = 12;
    const rect = element.getBoundingClientRect();
    const box = container.getBoundingClientRect();
    if (rect.top < box.top + margin) {
      container.scrollTo({ top: container.scrollTop - (box.top + margin - rect.top), behavior });
    } else if (rect.bottom > box.bottom - margin) {
      container.scrollTo({ top: container.scrollTop + (rect.bottom - (box.bottom - margin)), behavior });
    }
  }

  function setMenu(open, returnFocus = false) {
    if (!menuToggle || !mobileNav) return;
    mobileNav.dataset.open = open ? 'true' : 'false';
    if (mobileBackdrop) mobileBackdrop.dataset.open = open ? 'true' : 'false';
    menuToggle.setAttribute('aria-expanded', String(open));
    menuToggle.setAttribute('aria-label', open ? 'Close navigation' : 'Open navigation');
    root.classList.toggle('menu-open', open);
    if (open) {
      const current = mobileNav.querySelector('[aria-current="page"]');
      if (current) revealInContainer(current, mobileNav, 'auto');
    } else if (returnFocus) {
      menuToggle.focus();
    }
  }

  menuToggle?.addEventListener('click', () => setMenu(mobileNav?.dataset.open !== 'true'), { signal });
  mobileBackdrop?.addEventListener('click', () => setMenu(false, true), { signal });
  mobileNav?.addEventListener(
    'click',
    (event) => {
      const target = event.target;
      if (!(target instanceof Element)) return;
      if (target.closest('a')) setMenu(false);
    },
    { signal },
  );
  document.addEventListener(
    'keydown',
    (event) => {
      if (event.key === 'Escape' && mobileNav?.dataset.open === 'true') {
        setMenu(false, true);
      }
    },
    { signal },
  );
  document.addEventListener(
    'pointerdown',
    (event) => {
      if (mobileNav?.dataset.open !== 'true') return;
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (mobileNav.contains(target) || menuToggle?.contains(target)) return;
      setMenu(false);
    },
    { signal },
  );
  window.addEventListener(
    'resize',
    () => {
      if (mobileNav?.dataset.open === 'true' && window.innerWidth > 980) setMenu(false);
    },
    { signal },
  );

  /* ---------- Sidebar disclosures ---------- */
  const sidebarStorageKey = 'servo-docs-sidebar';
  let savedSidebar = {};
  try {
    const parsed = JSON.parse(sessionStorage.getItem(sidebarStorageKey) ?? '{}');
    if (parsed && typeof parsed === 'object') savedSidebar = parsed;
  } catch (error) {}

  function saveSidebar() {
    try {
      sessionStorage.setItem(sidebarStorageKey, JSON.stringify(savedSidebar));
    } catch (error) {}
  }

  function setSidebarState(slug, expanded) {
    for (const button of document.querySelectorAll('.sidebar-disclosure')) {
      if (button.dataset.sidebarSlug !== slug) continue;
      button.setAttribute('aria-expanded', String(expanded));
    }
    for (const panel of document.querySelectorAll('.sidebar-children')) {
      if (panel.dataset.sidebarPanel !== slug) continue;
      panel.dataset.collapsed = expanded ? 'false' : 'true';
      panel.inert = !expanded;
    }
  }

  const sidebarSlugs = new Set(
    Array.from(document.querySelectorAll('.sidebar-disclosure'), (button) => button.dataset.sidebarSlug).filter(Boolean),
  );
  for (const slug of sidebarSlugs) {
    const trail = Array.from(document.querySelectorAll('.sidebar-item')).some(
      (item) => item.dataset.sidebarSlug === slug && item.dataset.sidebarTrail === 'true',
    );
    const fallback = Array.from(document.querySelectorAll('.sidebar-disclosure')).some(
      (button) => button.dataset.sidebarSlug === slug && button.getAttribute('aria-expanded') === 'true',
    );
    const expanded = trail || (typeof savedSidebar[slug] === 'boolean' ? savedSidebar[slug] : fallback);
    setSidebarState(slug, expanded);
  }

  for (const button of document.querySelectorAll('.sidebar-disclosure')) {
    button.addEventListener(
      'click',
      () => {
        const slug = button.dataset.sidebarSlug;
        if (!slug) return;
        const expanded = button.getAttribute('aria-expanded') === 'false';
        savedSidebar[slug] = expanded;
        saveSidebar();
        setSidebarState(slug, expanded);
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

  /* ---------- Changelog release picker ---------- */
  const releasePicker = document.querySelector('details.changelog-picker');
  if (releasePicker) {
    const releaseLabel = releasePicker.querySelector('.changelog-picker-current');
    const releaseLinks = Array.from(releasePicker.querySelectorAll('.version-options a[data-release]'));

    const selectRelease = (anchor) => {
      const target = releaseLinks.find((link) => link.dataset.release === anchor);
      if (!target) return;
      for (const link of releaseLinks) {
        if (link === target) link.setAttribute('aria-current', 'true');
        else link.removeAttribute('aria-current');
      }
      if (releaseLabel && target.dataset.releaseLabel) {
        releaseLabel.textContent = target.dataset.releaseLabel;
      }
    };

    const syncReleaseFromHash = () => {
      let anchor = window.location.hash.slice(1);
      try {
        anchor = decodeURIComponent(anchor);
      } catch (error) {}
      if (anchor) selectRelease(anchor);
    };

    syncReleaseFromHash();
    for (const link of releaseLinks) {
      link.addEventListener(
        'click',
        () => {
          selectRelease(link.dataset.release ?? '');
          releasePicker.open = false;
        },
        { signal },
      );
    }
    window.addEventListener('hashchange', syncReleaseFromHash, { signal });
    document.addEventListener(
      'click',
      (event) => {
        if (releasePicker.open && !releasePicker.contains(event.target)) releasePicker.open = false;
      },
      { signal },
    );
    document.addEventListener(
      'keydown',
      (event) => {
        if (event.key !== 'Escape' || !releasePicker.open) return;
        releasePicker.open = false;
        releasePicker.querySelector('summary')?.focus();
      },
      { signal },
    );
  }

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

  /* ---------- Table of contents active section ---------- */
  const tocNavs = Array.from(document.querySelectorAll('.docs-toc'));
  if (tocNavs.length) {
    const links = tocNavs.flatMap((toc) => Array.from(toc.querySelectorAll('a[href^="#"]')));
    const seen = new Set();
    const headings = links
      .map((link) => link.getAttribute('href')?.slice(1) ?? '')
      .filter((id) => {
        if (!id || seen.has(id)) return false;
        seen.add(id);
        return Boolean(document.getElementById(id));
      })
      .map((id) => document.getElementById(id));
    let activeId = null;
    let ticking = false;
    const update = () => {
      ticking = false;
      const offset = 120;
      let active = headings[0];
      for (const heading of headings) {
        if (heading.getBoundingClientRect().top <= offset) active = heading;
      }
      const nextId = active?.id ?? null;
      const changed = nextId !== activeId;
      activeId = nextId;
      for (const link of links) {
        if (activeId && link.getAttribute('href') === `#${activeId}`) {
          link.dataset.active = 'true';
          link.setAttribute('aria-current', 'location');
        } else {
          delete link.dataset.active;
          link.removeAttribute('aria-current');
        }
      }
      if (changed && activeId) {
        const behavior = reduceMotionQuery.matches ? 'auto' : 'smooth';
        for (const toc of tocNavs) {
          if (toc.closest('.docs-toc-inline')) continue;
          const link = toc.querySelector(`a[href="#${CSS.escape(activeId)}"]`);
          if (link) revealInContainer(link, toc, behavior);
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

  /* Keep the current page visible in the section index. */
  const currentPageLink = document.querySelector('.docs-sidebar [aria-current="page"]');
  if (currentPageLink) {
    revealInContainer(currentPageLink, currentPageLink.closest('.sidebar-body'), 'auto');
  }

  /* ---------- Search ---------- */
  const dialog = document.getElementById('search-dialog');
  const trigger = document.getElementById('search-trigger');
  const input = document.getElementById('search-input');
  const closeButton = document.getElementById('search-close');
  const versionSelect = document.getElementById('search-version');
  const resultsEl = document.getElementById('search-results');
  const countEl = document.getElementById('search-count');
  const moreButton = document.getElementById('search-more');

  const SEARCH_UNAVAILABLE =
    'Search is unavailable in this build. Run "npm run build" and "npm run preview" so Pagefind can generate the index.';

  let searchToken = 0;
  let selectedIndex = -1;
  let debounceTimer;
  let activeResults = [];
  let activeVersion = 'all';
  let renderedCount = 0;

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

  function setExpanded(expanded) {
    input?.setAttribute('aria-expanded', String(expanded));
  }

  function setStatus(message) {
    if (!resultsEl) return;
    resultsEl.innerHTML = '';
    const p = document.createElement('p');
    p.className = 'search-status';
    p.setAttribute('role', 'status');
    p.textContent = message;
    resultsEl.appendChild(p);
    selectedIndex = -1;
    input?.removeAttribute('aria-activedescendant');
    setExpanded(false);
    if (countEl) countEl.textContent = '';
    if (moreButton) moreButton.hidden = true;
    activeResults = [];
    renderedCount = 0;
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
        link.setAttribute('aria-selected', 'true');
        input?.setAttribute('aria-activedescendant', link.id);
        link.scrollIntoView({ block: 'nearest' });
      } else {
        delete link.dataset.selected;
        link.setAttribute('aria-selected', 'false');
      }
    });
  }

  function updateResultMeta() {
    const total = activeResults.length;
    if (countEl) {
      if (!total) {
        countEl.textContent = '0 results';
      } else if (renderedCount < total) {
        countEl.textContent = `${renderedCount} of ${total}`;
      } else {
        countEl.textContent = `${total} result${total === 1 ? '' : 's'}`;
      }
    }
    if (moreButton) {
      moreButton.hidden = renderedCount >= total || total === 0;
      moreButton.textContent = `Load ${Math.min(20, total - renderedCount)} more`;
    }
  }

  function buildResult(data, index) {
    const link = document.createElement('a');
    link.className = 'search-result';
    link.href = data.url;
    link.id = `search-result-${index}`;
    link.setAttribute('role', 'option');
    link.setAttribute('aria-selected', 'false');

    const head = document.createElement('span');
    head.className = 'search-result-head';

    const title = document.createElement('span');
    title.className = 'search-result-title';
    title.textContent = (data.meta?.title ?? 'Untitled').replace(/\s+\|\s+Servo AI coding agent$/, '');

    const versionValue = data.meta?.version ?? '';
    head.append(title);
    if (versionValue && activeVersion === 'all') {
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
    return link;
  }

  async function appendResults(start) {
    if (!resultsEl) return;
    const slice = activeResults.slice(start, start + 20);
    const items = await Promise.all(slice.map((result) => result.data()));
    for (let offset = 0; offset < items.length; offset += 1) {
      resultsEl.appendChild(buildResult(items[offset], start + offset));
    }
    renderedCount = start + items.length;
    setExpanded(renderedCount > 0);
    updateResultMeta();
  }

  async function renderResults(query, version, results) {
    if (!resultsEl) return;
    resultsEl.innerHTML = '';
    selectedIndex = -1;
    activeVersion = version;
    activeResults = results;
    renderedCount = 0;
    input?.removeAttribute('aria-activedescendant');

    if (!results.length) {
      if (countEl) countEl.textContent = '0 results';
      const p = document.createElement('p');
      p.className = 'search-status';
      p.setAttribute('role', 'status');
      p.textContent = version === 'all'
        ? `No pages match "${query}".`
        : `No pages match "${query}" in ${version} docs. Try All versions.`;
      resultsEl.appendChild(p);
      setExpanded(false);
      if (moreButton) moreButton.hidden = true;
      return;
    }
    await appendResults(0);
    setSelected(0);
  }

  async function loadMore() {
    if (!resultsEl || renderedCount >= activeResults.length) return;
    const start = renderedCount;
    if (moreButton) moreButton.disabled = true;
    try {
      await appendResults(start);
      const stillMore = renderedCount < activeResults.length;
      if (!stillMore) {
        input?.focus();
      }
    } finally {
      if (moreButton) moreButton.disabled = false;
    }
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
      await renderResults(query, selectedVersion, search.results);
    } catch (error) {
      if (token !== searchToken) return;
      setStatus(SEARCH_UNAVAILABLE);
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
      if (input && !input.value.trim()) setStatus(SEARCH_UNAVAILABLE);
    }
  }

  function closeSearch() {
    if (dialog?.open) dialog.close();
  }

  trigger?.addEventListener('click', openSearch, { signal });
  closeButton?.addEventListener('click', closeSearch, { signal });
  moreButton?.addEventListener('click', loadMore, { signal });
  dialog?.addEventListener(
    'click',
    (event) => {
      if (event.target === dialog) closeSearch();
    },
    { signal },
  );
  dialog?.addEventListener('close', () => setExpanded(false), { signal });
  dialog?.addEventListener(
    'keydown',
    (event) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        closeSearch();
      }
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
    root.classList.remove('menu-open');
    for (const timer of copyTimers) clearTimeout(timer);
    copyTimers.clear();
    clearTimeout(debounceTimer);
    searchToken += 1;
  };
}

let bootedInSwap = false;
let pendingNavFocus = false;

function focusMainAndAnnounce() {
  const main = document.getElementById('main');
  if (main) {
    main.focus({ preventScroll: true });
  }
  const announcer = document.getElementById('page-announcer');
  if (announcer) {
    announcer.textContent = '';
    window.setTimeout(() => {
      if (announcer.isConnected) announcer.textContent = document.title;
    }, 50);
  }
}

function bootPage() {
  pageCleanup?.();
  pageCleanup = initPage();
  if (pendingNavFocus) {
    pendingNavFocus = false;
    requestAnimationFrame(focusMainAndAnnounce);
  }
}

function bindLifecycle() {
  if (window.__servoDocsLifecycle) return;
  window.__servoDocsLifecycle = true;

  document.addEventListener('astro:before-swap', (event) => {
    const nextRoot = event.newDocument?.documentElement;
    if (nextRoot && root.dataset.theme) nextRoot.dataset.theme = root.dataset.theme;
    bootedInSwap = false;
    pendingNavFocus = true;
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
