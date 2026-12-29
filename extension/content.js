// Floating "Download" button on video pages of supported sites.
// Lives in a closed Shadow DOM so the site's CSS can't break it.
(() => {
  if (window.__dlhInjected) return;
  window.__dlhInjected = true;

  const VIDEO_PAGES = [
    [/(^|\.)youtube\.com$/, /^\/(watch|shorts\/|live\/)/],
    [/(^|\.)tiktok\.com$/, /^\/(@[^/]+\/(video|photo)\/\d+|video\/\d+|v\/\d+)/],
    [/(^|\.)instagram\.com$/, /^\/(([^/]+\/)?(p|reel|reels|tv)\/)/],
    [/(^|\.)facebook\.com$/, /^\/(watch|reel\/|share\/(v|r)\/|[^/]+\/videos\/)/],
    [/(^|\.)(x|twitter)\.com$/, /^\/[^/]+\/status\/\d+/],
    [/(^|\.)vimeo\.com$/, /^\/\d+/],
    [/(^|\.)dailymotion\.com$/, /^\/video\//],
    [/(^|\.)soundcloud\.com$/, /^\/[^/]+\/[^/]+/],
    [/(^|\.)bilibili\.com$/, /^\/video\//],
    [/(^|\.)reddit\.com$/, /^\/r\/[^/]+\/comments\//],
    // China
    [/(^|\.)douyin\.com$/, /^\/(video|note)\/\d+|^\/(jingxuan|discover|user|search|follow|root|hot)?.*$/, () => /[?&](modal_id|vid)=\d+/.test(location.search) || /^\/(video|note)\/\d+/.test(location.pathname)],
    [/(^|\.)kuaishou\.com$/, /^\/(short-video|video)\/[\w-]+/],
    [/(^|\.)xiaohongshu\.com$/, /^\/(explore|discovery\/item)\/[0-9a-f]+/],
    [/(^|\.)weibo\.(com|cn)$/, /^\/(tv\/show\/|\d+\/[A-Za-z0-9]+|detail\/)/],
    [/(^|\.)ixigua\.com$/, /^\/\d+/],
    [/(^|\.)youku\.com$/, /^\/v_show\//],
    [/(^|\.)iqiyi\.com$/, /^\/v_/],
    [/^v\.qq\.com$/, /^\/x\/(cover|page)\//],
    [/(^|\.)mgtv\.com$/, /^\/b\/\d+\/\d+/],
    [/(^|\.)acfun\.cn$/, /^\/v\/ac\d+/],
    [/(^|\.)zhihu\.com$/, /^\/zvideo\/\d+/],
    [/(^|\.)toutiao\.com$/, /^\/(video|article)\/\d+/],
    [/(^|\.)huya\.com$/, /^\/video\/play\/\d+/],
    [/(^|\.)douyu\.com$/, /^\/show\/[\w]+/],
  ];

  const OPTIONS = [
    ["default", "Default quality"],
    ["best", "Best quality"],
    ["1080", "1080p"],
    ["720", "720p"],
    ["audio-mp3", "Audio · MP3"],
    ["ask", "Choose in app…"],
  ];

  function isVideoPage() {
    const host = location.hostname.replace(/^www\.|^m\./, "");
    return VIDEO_PAGES.some(([h, p, extra]) => h.test(host) && (extra ? extra() : p.test(location.pathname)));
  }

  const host = document.createElement("div");
  host.style.cssText = "position:fixed;right:20px;bottom:24px;z-index:2147483647;";
  const root = host.attachShadow({ mode: "closed" });
  root.innerHTML = `
    <style>
      :host { all: initial; }
      * { box-sizing: border-box; font-family: "Segoe UI", system-ui, sans-serif; }
      .wrap { position: relative; display: flex; flex-direction: column; align-items: flex-end; gap: 8px; }
      .wrap.down { flex-direction: column-reverse; }
      .wrap.left { align-items: flex-start; }
      .btn { position: relative; }
      .fab {
        touch-action: none; user-select: none; -webkit-user-select: none;
        display: flex; align-items: center; gap: 8px; cursor: pointer; border: 0;
        background: linear-gradient(135deg,#7c5cff 0%,#e14bd8 55%,#ff7a59 100%); color: #fff;
        font-size: 14px; font-weight: 600; padding: 10px 16px 10px 12px; border-radius: 999px;
        box-shadow: 0 10px 28px -8px rgba(225,75,216,.7), 0 2px 6px rgba(0,0,0,.3);
        transition: transform .12s, filter .12s;
      }
      .fab:hover { filter: brightness(1.08); transform: translateY(-1px); }
      .wrap.dragging .fab { cursor: grabbing; transform: scale(1.04); transition: none; }
      .fab svg { width: 18px; height: 18px; fill: none; stroke: #fff; stroke-width: 2.4; stroke-linecap: round; stroke-linejoin: round; }
      .close { position: absolute; top: -6px; left: -6px; width: 18px; height: 18px; border-radius: 50%; border: 0; cursor: pointer;
        background: #22263a; color: #aab; font-size: 12px; line-height: 18px; padding: 0; display: none; }
      .btn:hover .close { display: block; }
      .wrap.dragging .close { display: none; }
      .menu { background: #171a24; border: 1px solid #2e3448; border-radius: 12px; padding: 6px; min-width: 190px;
        box-shadow: 0 16px 40px rgba(0,0,0,.45); display: none; }
      .menu.open { display: block; }
      .menu button { display: block; width: 100%; text-align: left; border: 0; background: none; color: #eef0f7; font-size: 13px;
        padding: 8px 10px; border-radius: 8px; cursor: pointer; }
      .menu button:hover { background: #262b3d; }
      .toast { background: #171a24; color: #eef0f7; border: 1px solid #2e3448; border-radius: 10px; padding: 8px 12px; font-size: 13px;
        max-width: 280px; box-shadow: 0 10px 30px rgba(0,0,0,.4); display: none; }
      .toast.show { display: block; }
      .toast.err { border-color: #ff5d73; }
    </style>
    <div class="wrap">
      <div class="toast"></div>
      <div class="menu">${OPTIONS.map(([k, l]) => `<button data-q="${k}">${l}</button>`).join("")}</div>
      <div class="btn">
        <button class="close" title="Hide on this page">×</button>
        <button class="fab" title="Download with Downloader Hub (drag to move, double-click to reset)">
          <svg viewBox="0 0 24 24"><path d="M12 4v11m-5-5 5 5 5-5M5 20h14"/></svg>
          <span>Download</span>
        </button>
      </div>
    </div>`;

  const wrap = root.querySelector(".wrap");
  const btn = root.querySelector(".btn");
  const fab = root.querySelector(".fab");
  const menu = root.querySelector(".menu");
  const toastEl = root.querySelector(".toast");
  let toastTimer;
  let hiddenFor = null;

  function toast(msg, err = false) {
    toastEl.textContent = msg;
    toastEl.className = "toast show" + (err ? " err" : "");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (toastEl.className = "toast"), 3200);
  }

  // ---- Drag to move. Position is remembered per site, anchored to the nearest corner
  // so it stays put when the window is resized. Menu/toast open towards the free side.
  const DEFAULT_POS = { h: "right", dx: 20, v: "bottom", dy: 24 };
  const siteKey = location.hostname.replace(/^www\.|^m\./, "");
  let pos = DEFAULT_POS;
  let drag = null;
  let suppressClick = false;

  function btnSize() {
    const r = btn.getBoundingClientRect();
    return { w: r.width || 120, h: r.height || 40 };
  }
  // Keep 6px from each edge so the "×" (at -6,-6) stays visible.
  function clamp(v, max) { return Math.max(6, Math.min(v, Math.max(6, max - 6))); }

  function applyPos() {
    const { w, h } = btnSize();
    const dx = clamp(pos.dx, innerWidth - w);
    const dy = clamp(pos.dy, innerHeight - h);
    host.style.left = host.style.right = host.style.top = host.style.bottom = "auto";
    host.style[pos.h] = dx + "px";
    host.style[pos.v] = dy + "px";
    wrap.classList.toggle("left", pos.h === "left");
    wrap.classList.toggle("down", pos.v === "top");
  }

  function savePos() {
    chrome.storage.local.get({ fabPos: {} }, ({ fabPos }) => {
      if (pos === DEFAULT_POS) delete fabPos[siteKey];
      else fabPos[siteKey] = pos;
      chrome.storage.local.set({ fabPos });
    });
  }

  chrome.storage.local.get({ fabPos: {} }, ({ fabPos }) => {
    if (fabPos[siteKey]) { pos = fabPos[siteKey]; applyPos(); }
  });
  addEventListener("resize", () => { if (host.isConnected) applyPos(); });

  fab.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault(); // stop the page's native drag of a link/image under the pointer
    const r = btn.getBoundingClientRect();
    drag = { id: e.pointerId, sx: e.clientX, sy: e.clientY, ox: e.clientX - r.left, oy: e.clientY - r.top, moved: false };
    fab.setPointerCapture(e.pointerId);
  });
  fab.addEventListener("pointermove", (e) => {
    if (!drag || e.pointerId !== drag.id) return;
    if (!drag.moved) {
      if (Math.hypot(e.clientX - drag.sx, e.clientY - drag.sy) < 5) return;
      drag.moved = true;
      menu.classList.remove("open");
      toastEl.className = "toast";
      wrap.classList.add("dragging");
      wrap.classList.remove("down", "left");
    }
    const { w, h } = btnSize();
    host.style.right = host.style.bottom = "auto";
    host.style.left = clamp(e.clientX - drag.ox, innerWidth - w) + "px";
    host.style.top = clamp(e.clientY - drag.oy, innerHeight - h) + "px";
  });
  function endDrag(e) {
    if (!drag || e.pointerId !== drag.id) return;
    const moved = drag.moved;
    drag = null;
    if (!moved) return;
    suppressClick = true;
    setTimeout(() => (suppressClick = false), 0);
    wrap.classList.remove("dragging");
    const r = btn.getBoundingClientRect();
    const right = r.left + r.width / 2 > innerWidth / 2;
    const bottom = r.top + r.height / 2 > innerHeight / 2;
    pos = {
      h: right ? "right" : "left",
      dx: Math.round(right ? innerWidth - r.right : r.left),
      v: bottom ? "bottom" : "top",
      dy: Math.round(bottom ? innerHeight - r.bottom : r.top),
    };
    applyPos();
    savePos();
  }
  fab.addEventListener("pointerup", endDrag);
  fab.addEventListener("pointercancel", endDrag);
  fab.addEventListener("dblclick", (e) => {
    e.stopPropagation();
    menu.classList.remove("open");
    pos = DEFAULT_POS;
    applyPos();
    savePos();
  });

  fab.addEventListener("click", (e) => {
    e.stopPropagation();
    if (suppressClick) { suppressClick = false; return; }
    menu.classList.toggle("open");
  });
  root.querySelector(".close").addEventListener("click", (e) => {
    e.stopPropagation();
    hiddenFor = location.href;
    update();
  });
  menu.addEventListener("click", async (e) => {
    const b = e.target.closest("button[data-q]");
    if (!b) return;
    menu.classList.remove("open");
    const url = location.href;
    const title = document.title.replace(/\s*[-|]\s*(YouTube|TikTok)\s*$/i, "");
    try {
      const res = await chrome.runtime.sendMessage({ type: "download", url, quality: b.dataset.q, title });
      if (res?.ok) toast(res.via === "deeplink" ? "Starting Downloader Hub…" : b.dataset.q === "ask" ? "Opened in Downloader Hub" : "Download started ✓");
      else toast(res?.error === "not_running" ? "Downloader Hub is not running." : res?.error || "Failed", true);
    } catch {
      toast("Extension was updated — reload this page.", true);
    }
  });
  document.addEventListener("click", () => menu.classList.remove("open"));

  let enabled = true;
  chrome.storage.sync.get({ floating: true }, (v) => { enabled = v.floating; update(); });
  chrome.storage.onChanged.addListener((c) => { if (c.floating) { enabled = c.floating.newValue; update(); } });

  function update() {
    const show = enabled && isVideoPage() && hiddenFor !== location.href;
    if (show && !host.isConnected) { document.documentElement.appendChild(host); applyPos(); }
    if (!show && host.isConnected) host.remove();
  }

  // Sites are single-page apps: watch for URL changes.
  let last = location.href;
  setInterval(() => {
    if (location.href !== last) { last = location.href; menu.classList.remove("open"); update(); }
  }, 700);
  update();
  // Let the app refresh this site's cookies (only for sites that need them).
  chrome.runtime.sendMessage({ type: "sync-cookies" }).catch(() => {});
})();
