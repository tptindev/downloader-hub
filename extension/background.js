// Downloader Hub extension — service worker.
// Sends links to the desktop app's local bridge. If the app isn't running,
// falls back to the downloaderhub:// link, which starts the app.

const BRIDGE = "http://127.0.0.1:47219";

const MENU = [
  { id: "default", title: "Default quality" },
  { id: "best", title: "Best quality" },
  { id: "1080", title: "1080p" },
  { id: "720", title: "720p" },
  { id: "audio-mp3", title: "Audio (MP3)" },
  { id: "ask", title: "Choose in app…" },
];

async function ping() {
  try {
    const r = await fetch(`${BRIDGE}/ping`, { signal: AbortSignal.timeout(1500) });
    const j = await r.json();
    return { running: true, enabled: j.enabled !== false, version: j.version };
  } catch {
    return { running: false };
  }
}

// Sites whose video needs the browser's cookies (fresh visitor cookies or a
// login for HD). Only these sites' cookies are ever read, and they only go to
// the app on 127.0.0.1. Each group shares one login.
const COOKIE_SITES = [
  ["douyin.com", "iesdouyin.com"],
  ["bilibili.com"],
  ["kuaishou.com"],
  ["xiaohongshu.com"],
  ["weibo.com", "weibo.cn"],
  ["ixigua.com"],
  ["youku.com"],
  ["iqiyi.com"],
  ["v.qq.com"],
  ["mgtv.com"],
  ["acfun.cn"],
  ["zhihu.com"],
  ["toutiao.com"],
  ["huya.com"],
  ["douyu.com"],
];
const ALIASES = { "b23.tv": "bilibili.com", "xhslink.com": "xiaohongshu.com" };

function cookieGroup(url) {
  let host;
  try { host = new URL(url).hostname.toLowerCase(); } catch { return null; }
  for (const [alias, site] of Object.entries(ALIASES)) {
    if (host === alias || host.endsWith("." + alias)) host = site;
  }
  return COOKIE_SITES.find((g) => g.some((d) => host === d || host.endsWith("." + d))) || null;
}

async function cookiesFor(url) {
  const group = cookieGroup(url);
  if (!group) return [];
  const lists = await Promise.all(group.map((domain) => chrome.cookies.getAll({ domain }).catch(() => [])));
  return lists.flat().map((c) => ({
    domain: c.domain, name: c.name, value: c.value, path: c.path, secure: c.secure,
    httpOnly: c.httpOnly, hostOnly: c.hostOnly, expirationDate: c.expirationDate,
  }));
}

// Keeps the app's copy fresh when the user opens one of those sites, so links
// pasted into the app (or given to Claude/Codex) work too. Once per site per 10 min.
const lastSync = new Map();
async function syncCookies(url) {
  const group = cookieGroup(url);
  if (!group) return;
  const key = group[0];
  if (Date.now() - (lastSync.get(key) || 0) < 10 * 60 * 1000) return;
  const cookies = await cookiesFor(url);
  if (!cookies.length) return;
  try {
    const r = await fetch(`${BRIDGE}/cookies`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ cookies }),
      signal: AbortSignal.timeout(2000),
    });
    if (r.ok) lastSync.set(key, Date.now());
  } catch { /* app not running: try again next visit */ }
}

function deepLink(url, quality) {
  return `downloaderhub://add?url=${encodeURIComponent(url)}&q=${encodeURIComponent(quality)}`;
}

function isTikTok(url) {
  try { return /(^|\.)tiktok\.com$/.test(new URL(url).hostname); } catch { return false; }
}

// TikTok shop videos: MP4 links the tab's player loaded (see content.js), plus
// tiktok.com visitor cookies (the links answer 403 without tt_chain_token).
// Sent only with a download from a TikTok tab; the app keeps them for an hour.
const TIKTOK_MEDIA_COOKIES = ["tt_chain_token", "ttwid", "msToken"];

async function tiktokMedia(url, tabId, media) {
  if (!isTikTok(url)) return undefined;
  if (!media?.length && tabId != null) {
    media = await chrome.tabs.sendMessage(tabId, { type: "played-media", url }).catch(() => undefined);
  }
  if (!media?.length) return undefined;
  // Only the visitor cookies the played links check, never the login ones.
  const cookies = (await chrome.cookies.getAll({ domain: "tiktok.com" }).catch(() => []))
    .filter((c) => TIKTOK_MEDIA_COOKIES.includes(c.name));
  return {
    urls: media.slice(0, 12),
    cookies: cookies.map((c) => ({
      domain: c.domain, name: c.name, value: c.value, path: c.path, secure: c.secure,
      httpOnly: c.httpOnly, hostOnly: c.hostOnly, expirationDate: c.expirationDate,
    })),
  };
}

async function sendToApp({ url, quality = "default", title, tabId, pageUrl, media }) {
  // Cookies of the video's site (or of the page it was found on).
  let cookies = await cookiesFor(url);
  if (!cookies.length && pageUrl) cookies = await cookiesFor(pageUrl);
  const played = await tiktokMedia(url, tabId, media);
  try {
    const r = await fetch(`${BRIDGE}/download`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ url, quality, title, cookies, media: played }),
      signal: AbortSignal.timeout(4000),
    });
    const j = await r.json().catch(() => ({}));
    if (r.ok && j.ok) return { ok: true, via: "bridge" };
    return { ok: false, error: j.error || `HTTP ${r.status}` };
  } catch {
    // App not running: hand the link to the OS, which starts the app.
    // Navigating a tab to an external protocol shows Chrome's "Open app?"
    // prompt and keeps the page where it is.
    if (tabId != null) {
      await chrome.tabs.update(tabId, { url: deepLink(url, quality) });
      return { ok: true, via: "deeplink" };
    }
    return { ok: false, error: "not_running" };
  }
}

function notify(message) {
  chrome.notifications.create({
    type: "basic",
    iconUrl: "icons/128x128.png",
    title: "Downloader Hub",
    message,
  });
}

chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({
      id: "dlh",
      title: "Download with Downloader Hub",
      contexts: ["page", "link", "video", "audio"],
    });
    for (const m of MENU) {
      chrome.contextMenus.create({ id: `dlh:${m.id}`, parentId: "dlh", title: m.title, contexts: ["page", "link", "video", "audio"] });
    }
  });
});

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  if (!String(info.menuItemId).startsWith("dlh:")) return;
  const quality = String(info.menuItemId).slice(4);
  const media = info.srcUrl && /^https?:/.test(info.srcUrl) ? info.srcUrl : null;
  const url = info.linkUrl || media || info.pageUrl;
  if (!url || !/^https?:/.test(url)) return;
  const res = await sendToApp({ url, quality, tabId: tab?.id, pageUrl: info.pageUrl });
  if (res.ok && res.via === "bridge") notify(quality === "ask" ? "Opened in Downloader Hub" : "Download started");
  else if (!res.ok) notify(res.error === "not_running" ? "Downloader Hub is not running. Start the app and try again." : res.error);
});

chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  if (msg?.type === "ping") {
    ping().then(reply);
    return true;
  }
  if (msg?.type === "sync-cookies" && sender.tab?.url) {
    syncCookies(sender.tab.url);
    return false;
  }
  if (msg?.type === "download") {
    sendToApp({ url: msg.url, quality: msg.quality, title: msg.title, tabId: msg.tabId ?? sender.tab?.id, media: msg.media }).then(reply);
    return true;
  }
});
