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

function deepLink(url, quality) {
  return `downloaderhub://add?url=${encodeURIComponent(url)}&q=${encodeURIComponent(quality)}`;
}

async function sendToApp({ url, quality = "default", title, tabId }) {
  try {
    const r = await fetch(`${BRIDGE}/download`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ url, quality, title }),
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
  const res = await sendToApp({ url, quality, tabId: tab?.id });
  if (res.ok && res.via === "bridge") notify(quality === "ask" ? "Opened in Downloader Hub" : "Download started");
  else if (!res.ok) notify(res.error === "not_running" ? "Downloader Hub is not running. Start the app and try again." : res.error);
});

chrome.runtime.onMessage.addListener((msg, sender, reply) => {
  if (msg?.type === "ping") {
    ping().then(reply);
    return true;
  }
  if (msg?.type === "download") {
    sendToApp({ url: msg.url, quality: msg.quality, title: msg.title, tabId: msg.tabId ?? sender.tab?.id }).then(reply);
    return true;
  }
});
