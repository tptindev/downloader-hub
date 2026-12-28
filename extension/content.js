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

  // TikTok shop videos (with a cart) carry no video link in the page data, so
  // yt-dlp only finds the audio. Remember the MP4 links this tab's player has
  // loaded, with the video id the page showed then; only links seen on the
  // video being downloaded are sent, and the app also checks their length.
  const isTikTok = /(^|\.)tiktok\.com$/.test(location.hostname);
  const playedMedia = []; // { url, id }, newest first
  const videoId = (href) => { try { return new URL(href, location.href).pathname.match(/\/video\/(\d+)/)?.[1] || null; } catch { return null; } };
  function rememberMedia(name) {
    const id = videoId(location.href);
    if (!id) return;
    try {
      const u = new URL(name);
      if (u.protocol !== "https:" || !/(^|\.)(tiktok|tiktokcdn|tiktokcdn-us|tiktokv)\.com$/.test(u.hostname)) return;
      if (u.searchParams.get("mime_type") !== "video_mp4") return;
    } catch { return; }
    const i = playedMedia.findIndex((m) => m.url === name);
    if (i >= 0) playedMedia.splice(i, 1);
    playedMedia.unshift({ url: name, id });
    playedMedia.length = Math.min(playedMedia.length, 30);
  }
  function mediaFor(href) {
    const id = videoId(href);
    return id ? playedMedia.filter((m) => m.id === id).map((m) => m.url).slice(0, 12) : [];
  }
  if (isTikTok) {
    try {
      new PerformanceObserver((list) => list.getEntries().forEach((e) => rememberMedia(e.name)))
        .observe({ type: "resource", buffered: true });
    } catch { /* no resource timing: shop videos stay audio-only */ }
    // The popup and the context menu ask for them through the service worker.
    chrome.runtime.onMessage.addListener((msg, _sender, reply) => {
      if (msg?.type === "played-media") reply(mediaFor(msg.url || ""));
    });
  }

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
      .fab {
        display: flex; align-items: center; gap: 8px; cursor: pointer; border: 0;
        background: linear-gradient(135deg,#7c5cff 0%,#e14bd8 55%,#ff7a59 100%); color: #fff;
        font-size: 14px; font-weight: 600; padding: 10px 16px 10px 12px; border-radius: 999px;
        box-shadow: 0 10px 28px -8px rgba(225,75,216,.7), 0 2px 6px rgba(0,0,0,.3);
        transition: transform .12s, filter .12s;
      }
      .fab:hover { filter: brightness(1.08); transform: translateY(-1px); }
      .fab svg { width: 18px; height: 18px; fill: none; stroke: #fff; stroke-width: 2.4; stroke-linecap: round; stroke-linejoin: round; }
      .close { position: absolute; top: -6px; left: -6px; width: 18px; height: 18px; border-radius: 50%; border: 0; cursor: pointer;
        background: #22263a; color: #aab; font-size: 12px; line-height: 18px; padding: 0; display: none; }
      .wrap:hover .close { display: block; }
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
      <button class="close" title="Hide on this page">×</button>
      <button class="fab" title="Download with Downloader Hub">
        <svg viewBox="0 0 24 24"><path d="M12 4v11m-5-5 5 5 5-5M5 20h14"/></svg>
        <span>Download</span>
      </button>
    </div>`;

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

  fab.addEventListener("click", (e) => {
    e.stopPropagation();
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
      const media = isTikTok ? mediaFor(url) : undefined;
      const res = await chrome.runtime.sendMessage({ type: "download", url, quality: b.dataset.q, title, media });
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
    if (show && !host.isConnected) document.documentElement.appendChild(host);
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
