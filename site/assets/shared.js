/* KunTerminal Product Website — zero-dependency shared logic (i18n, theme, chrome, OS detection, Releases API) */
(function () {
  const REPO = 'laynotes/KunTerminal';
  const RELEASES_URL = `https://github.com/${REPO}/releases/latest`;
  const RELEASE_CACHE_KEY = 'kt_latest_release_v1';
  const RELEASE_CACHE_TTL = 10 * 60 * 1000;

  const SHARED_DICT = {
    zh: {
      'nav.home': '首页',
      'nav.features': '功能特性',
      'nav.scenarios': '应用场景',
      'nav.mcp': 'AI & MCP',
      'nav.demo': '交互体验',
      'nav.download': '下载',
      'nav.lang_switch': 'EN',
      'nav.lang_title': 'Switch to English',
      'nav.theme_title': '切换深色 / 浅色外观',
      'nav.github': 'GitHub',
      'footer.tagline': '纯 Rust 与 GPUI 打造的跨平台终端、SSH / SFTP、Cloud IDE 与 AI / MCP 运维工作台。',
      'footer.product': '产品',
      'footer.resources': '文档与源码',
      'footer.community': '发布与许可',
      'footer.docs_arch': '架构设计',
      'footer.docs_mcp': 'MCP 接入设计',
      'footer.docs_release': '打包与更新签名',
      'footer.releases': 'GitHub Releases',
      'footer.issues': '反馈与建议',
      'footer.license': 'MIT 开源许可',
      'footer.copy': '© KunTerminal · MIT 开源许可 · Rust + GPUI',
      'toast.copied': '已复制到剪贴板',
    },
    en: {
      'nav.home': 'Home',
      'nav.features': 'Features',
      'nav.scenarios': 'Scenarios',
      'nav.mcp': 'AI & MCP',
      'nav.demo': 'Live Demo',
      'nav.download': 'Download',
      'nav.lang_switch': '中',
      'nav.lang_title': '切换到简体中文',
      'nav.theme_title': 'Toggle light / dark theme',
      'nav.github': 'GitHub',
      'footer.tagline': 'Pure-Rust & GPUI cross-platform terminal, SSH / SFTP client, Cloud IDE, and AI / MCP ops workbench.',
      'footer.product': 'Product',
      'footer.resources': 'Docs & Source',
      'footer.community': 'Releases & License',
      'footer.docs_arch': 'Architecture',
      'footer.docs_mcp': 'MCP Design',
      'footer.docs_release': 'Packaging & Signing',
      'footer.releases': 'GitHub Releases',
      'footer.issues': 'Issues & Feedback',
      'footer.license': 'MIT License',
      'footer.copy': '© KunTerminal · MIT License · Rust + GPUI',
      'toast.copied': 'Copied to clipboard',
    },
  };

  const SVG = {
    sun: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M4.9 4.9l1.4 1.4m11.4 11.4 1.4 1.4M2 12h2m16 0h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg>',
    moon: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8z"/></svg>',
    github: '<svg viewBox="0 0 24 24" fill="currentColor"><path d="M12 .5a12 12 0 0 0-3.79 23.39c.6.11.82-.26.82-.58v-2.03c-3.34.73-4.04-1.61-4.04-1.61-.55-1.39-1.34-1.76-1.34-1.76-1.09-.75.08-.73.08-.73 1.2.08 1.84 1.24 1.84 1.24 1.07 1.83 2.81 1.3 3.49 1 .11-.78.42-1.3.76-1.6-2.67-.3-5.47-1.33-5.47-5.93 0-1.31.47-2.38 1.24-3.22-.12-.3-.54-1.52.12-3.18 0 0 1.01-.32 3.3 1.23a11.5 11.5 0 0 1 6.01 0c2.29-1.55 3.3-1.23 3.3-1.23.66 1.66.24 2.88.12 3.18.77.84 1.24 1.91 1.24 3.22 0 4.61-2.81 5.63-5.48 5.92.43.37.81 1.1.81 2.22v3.29c0 .32.22.7.83.58A12 12 0 0 0 12 .5z"/></svg>',
    menu: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4 7h16M4 12h16M4 17h16"/></svg>',
  };

  function getParams() {
    return new URLSearchParams(window.location.search || '');
  }

  function safeStorageGet(store, key) {
    try { return store.getItem(key); } catch (_) { return null; }
  }
  function safeStorageSet(store, key, val) {
    try { store.setItem(key, val); } catch (_) {}
  }

  let currentLang = null;
  let currentTheme = null;
  const listeners = [];

  function resolveInitialLang() {
    const q = getParams().get('lang');
    if (q === 'zh' || q === 'en') return q;
    const saved = safeStorageGet(localStorage, 'kt_site_lang');
    if (saved === 'zh' || saved === 'en') return saved;
    return (navigator.language || '').toLowerCase().startsWith('zh') ? 'zh' : 'en';
  }

  function resolveInitialTheme() {
    const q = getParams().get('theme');
    if (q === 'light' || q === 'dark') return q;
    const saved = safeStorageGet(localStorage, 'kt_site_theme');
    if (saved === 'light' || saved === 'dark') return saved;
    return window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  }

  function dictFor(lang) {
    const pageDict = (window.PAGE_I18N && window.PAGE_I18N[lang]) || {};
    return Object.assign({}, SHARED_DICT[lang] || SHARED_DICT.zh, pageDict);
  }

  function t(key) {
    const d = dictFor(getLang());
    return d[key] !== undefined ? d[key] : key;
  }

  function getLang() {
    if (!currentLang) currentLang = resolveInitialLang();
    return currentLang;
  }

  function getTheme() {
    if (!currentTheme) currentTheme = resolveInitialTheme();
    return currentTheme;
  }

  function urlWithParams(target) {
    const hashIdx = target.indexOf('#');
    const hash = hashIdx >= 0 ? target.slice(hashIdx) : '';
    const withoutHash = hashIdx >= 0 ? target.slice(0, hashIdx) : target;
    const qIdx = withoutHash.indexOf('?');
    const path = qIdx >= 0 ? withoutHash.slice(0, qIdx) : withoutHash;
    const params = new URLSearchParams(qIdx >= 0 ? withoutHash.slice(qIdx + 1) : '');
    params.set('lang', getLang());
    params.set('theme', getTheme());
    return `${path}?${params.toString()}${hash}`;
  }

  function updateSiteLinks() {
    document.querySelectorAll('[data-site-href]').forEach((el) => {
      const raw = el.getAttribute('data-site-href');
      if (raw) el.setAttribute('href', urlWithParams(raw));
    });
  }

  function applyI18n() {
    const lang = getLang();
    const d = dictFor(lang);
    document.documentElement.lang = lang === 'en' ? 'en' : 'zh-CN';
    if (window.PAGE_TITLE && window.PAGE_TITLE[lang]) {
      document.title = window.PAGE_TITLE[lang];
    }
    document.querySelectorAll('[data-i18n]').forEach((el) => {
      const k = el.getAttribute('data-i18n');
      if (d[k] !== undefined) el.textContent = d[k];
    });
    document.querySelectorAll('[data-i18n-html]').forEach((el) => {
      const k = el.getAttribute('data-i18n-html');
      if (d[k] !== undefined) el.innerHTML = d[k];
    });
    document.querySelectorAll('[data-i18n-title]').forEach((el) => {
      const k = el.getAttribute('data-i18n-title');
      if (d[k] !== undefined) el.setAttribute('title', d[k]);
    });
    document.querySelectorAll('[data-i18n-placeholder]').forEach((el) => {
      const k = el.getAttribute('data-i18n-placeholder');
      if (d[k] !== undefined) el.setAttribute('placeholder', d[k]);
    });
    const themeBtn = document.getElementById('kt-theme-btn');
    if (themeBtn) themeBtn.innerHTML = getTheme() === 'dark' ? SVG.sun : SVG.moon;
    updateSiteLinks();
  }

  function setLang(lang) {
    currentLang = lang === 'en' ? 'en' : 'zh';
    safeStorageSet(localStorage, 'kt_site_lang', currentLang);
    applyI18n();
    listeners.forEach((fn) => fn({ lang: currentLang, theme: getTheme() }));
  }

  function setTheme(theme) {
    currentTheme = theme === 'dark' ? 'dark' : 'light';
    safeStorageSet(localStorage, 'kt_site_theme', currentTheme);
    document.documentElement.dataset.theme = currentTheme;
    applyI18n();
    listeners.forEach((fn) => fn({ lang: getLang(), theme: currentTheme }));
  }

  function onChange(fn) {
    listeners.push(fn);
  }

  function mountChrome() {
    const body = document.body;
    const page = body.getAttribute('data-page') || 'home';
    const base = body.getAttribute('data-base') || './';
    const navItems = [
      ['home', base, 'nav.home'],
      ['features', `${base}features/`, 'nav.features'],
      ['scenarios', `${base}scenarios/`, 'nav.scenarios'],
      ['mcp', `${base}mcp/`, 'nav.mcp'],
      ['demo', `${base}guide/`, 'nav.demo'],
      ['download', `${base}download/`, 'nav.download'],
    ];

    const header = document.getElementById('site-header');
    if (header) {
      header.className = 'site-header';
      header.innerHTML = `
        <div class="container site-header-in">
          <a class="brand" data-site-href="${base}" href="${base}">
            <img src="${base}assets/appicon.png" alt="KunTerminal">
            <span>KunTerminal</span>
          </a>
          <nav class="site-nav" aria-label="Primary">
            ${navItems.map(([k, href, ik]) => `<a class="${page === k ? 'on' : ''}" data-site-href="${href}" href="${href}" data-i18n="${ik}"></a>`).join('')}
          </nav>
          <div class="site-actions">
            <button class="icon-btn lang-btn" id="kt-lang-btn" type="button" data-i18n="nav.lang_switch" data-i18n-title="nav.lang_title"></button>
            <button class="icon-btn" id="kt-theme-btn" type="button" data-i18n-title="nav.theme_title" aria-label="Theme"></button>
            <a class="icon-btn" href="https://github.com/${REPO}" target="_blank" rel="noopener" title="GitHub" aria-label="GitHub">${SVG.github}</a>
            <button class="icon-btn mobile-toggle" id="kt-menu-btn" type="button" aria-label="Menu">${SVG.menu}</button>
          </div>
        </div>
        <div class="mobile-drawer" id="kt-mobile-drawer">
          ${navItems.map(([k, href, ik]) => `<a class="${page === k ? 'on' : ''}" data-site-href="${href}" href="${href}" data-i18n="${ik}"></a>`).join('')}
        </div>`;

      document.getElementById('kt-lang-btn').addEventListener('click', () => {
        setLang(getLang() === 'zh' ? 'en' : 'zh');
      });
      document.getElementById('kt-theme-btn').addEventListener('click', () => {
        setTheme(getTheme() === 'dark' ? 'light' : 'dark');
      });
      document.getElementById('kt-menu-btn').addEventListener('click', () => {
        document.getElementById('kt-mobile-drawer').classList.toggle('open');
      });
    }

    const footer = document.getElementById('site-footer');
    if (footer) {
      footer.className = 'site-footer';
      footer.innerHTML = `
        <div class="container">
          <div class="footer-grid">
            <div class="footer-col">
              <a class="brand" data-site-href="${base}" href="${base}" style="margin-bottom:10px">
                <img src="${base}assets/appicon.png" alt="KunTerminal">
                <span>KunTerminal</span>
              </a>
              <p data-i18n="footer.tagline" style="max-width:340px;font-size:13px;color:var(--sub)"></p>
            </div>
            <div class="footer-col">
              <h4 data-i18n="footer.product"></h4>
              <a data-site-href="${base}features/" href="${base}features/" data-i18n="nav.features"></a>
              <a data-site-href="${base}scenarios/" href="${base}scenarios/" data-i18n="nav.scenarios"></a>
              <a data-site-href="${base}mcp/" href="${base}mcp/" data-i18n="nav.mcp"></a>
              <a data-site-href="${base}guide/" href="${base}guide/" data-i18n="nav.demo"></a>
              <a data-site-href="${base}download/" href="${base}download/" data-i18n="nav.download"></a>
            </div>
            <div class="footer-col">
              <h4 data-i18n="footer.resources"></h4>
              <a href="https://github.com/${REPO}/blob/main/docs/01-architecture.md" target="_blank" rel="noopener" data-i18n="footer.docs_arch"></a>
              <a href="https://github.com/${REPO}/blob/main/docs/08-mcp-design.md" target="_blank" rel="noopener" data-i18n="footer.docs_mcp"></a>
              <a href="https://github.com/${REPO}/blob/main/docs/07-release.md" target="_blank" rel="noopener" data-i18n="footer.docs_release"></a>
            </div>
            <div class="footer-col">
              <h4 data-i18n="footer.community"></h4>
              <a href="https://github.com/${REPO}/releases" target="_blank" rel="noopener" data-i18n="footer.releases"></a>
              <a href="https://github.com/${REPO}/issues" target="_blank" rel="noopener" data-i18n="footer.issues"></a>
              <a href="https://github.com/${REPO}" target="_blank" rel="noopener" data-i18n="footer.license"></a>
            </div>
          </div>
          <div class="footer-bottom">
            <span data-i18n="footer.copy"></span>
            <span class="mono" style="color:var(--muted)">Rust · GPUI · russh · alacritty_terminal</span>
          </div>
        </div>`;
    }
  }

  function detectOS() {
    const ua = (navigator.userAgent || '').toLowerCase();
    const plat = ((navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || '').toLowerCase();
    if (plat.includes('win') || ua.includes('windows')) return 'windows';
    if (plat.includes('linux') || ua.includes('linux')) return 'linux';
    if (plat.includes('mac') || ua.includes('macintosh') || ua.includes('mac os')) return 'macos-arm64';
    return 'macos-arm64';
  }

  async function fetchLatestRelease() {
    const cachedRaw = safeStorageGet(sessionStorage, RELEASE_CACHE_KEY);
    if (cachedRaw) {
      try {
        const cached = JSON.parse(cachedRaw);
        if (cached && cached.ts && Date.now() - cached.ts < RELEASE_CACHE_TTL) {
          return cached.data;
        }
      } catch (_) {}
    }
    const ctrl = typeof AbortController !== 'undefined' ? new AbortController() : null;
    const timer = ctrl ? setTimeout(() => ctrl.abort(), 5000) : null;
    try {
      const resp = await fetch(`https://api.github.com/repos/${REPO}/releases/latest`, {
        headers: { Accept: 'application/vnd.github+json' },
        signal: ctrl ? ctrl.signal : undefined,
      });
      if (!resp.ok) return null;
      const json = await resp.json();
      const data = {
        tag: json.tag_name || '',
        publishedAt: json.published_at || '',
        htmlUrl: json.html_url || RELEASES_URL,
        assets: Array.isArray(json.assets)
          ? json.assets.map((a) => ({
              name: a.name || '',
              url: a.browser_download_url || '',
              size: a.size || 0,
            }))
          : [],
      };
      safeStorageSet(sessionStorage, RELEASE_CACHE_KEY, JSON.stringify({ ts: Date.now(), data }));
      return data;
    } catch (_) {
      return null;
    } finally {
      if (timer) clearTimeout(timer);
    }
  }

  function toast(msg) {
    let el = document.getElementById('kt-site-toast');
    if (!el) {
      el = document.createElement('div');
      el.id = 'kt-site-toast';
      el.className = 'site-toast';
      document.body.appendChild(el);
    }
    el.textContent = msg;
    el.hidden = false;
    clearTimeout(toast._t);
    toast._t = setTimeout(() => { el.hidden = true; }, 2400);
  }

  function copy(text, msgZh, msgEn) {
    const msg = getLang() === 'en' ? (msgEn || t('toast.copied')) : (msgZh || t('toast.copied'));
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(() => toast(msg)).catch(() => fallbackCopy(text, msg));
    } else {
      fallbackCopy(text, msg);
    }
  }

  function fallbackCopy(text, msg) {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    try { document.execCommand('copy'); } catch (_) {}
    ta.remove();
    toast(msg);
  }

  function init() {
    document.documentElement.dataset.theme = getTheme();
    mountChrome();
    applyI18n();
    listeners.forEach((fn) => fn({ lang: getLang(), theme: getTheme() }));
  }

  window.KT_SITE = {
    REPO,
    RELEASES_URL,
    getLang,
    setLang,
    getTheme,
    setTheme,
    t,
    applyI18n,
    urlWithParams,
    detectOS,
    fetchLatestRelease,
    copy,
    toast,
    onChange,
    init,
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
