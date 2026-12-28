const $ = (s) => document.querySelector(s);
let quality = "default";
let tabId = null;

function setStatus(kind, text) {
  $("#dot").className = "dot " + kind;
  $("#statusText").textContent = text;
}
function msg(text, kind = "") {
  $("#msg").textContent = text;
  $("#msg").className = "msg " + kind;
}

(async () => {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  tabId = tab?.id ?? null;
  if (tab?.url && /^https?:/.test(tab.url)) $("#url").value = tab.url;

  const { floating, quality: q } = await chrome.storage.sync.get({ floating: true, quality: "default" });
  $("#floating").checked = floating;
  quality = q;
  document.querySelectorAll("#quals button").forEach((b) => b.classList.toggle("sel", b.dataset.q === quality));

  const p = await chrome.runtime.sendMessage({ type: "ping" });
  if (!p.running) setStatus("err", "App not running — it will start when you download");
  else if (!p.enabled) setStatus("err", "Turned off in the app's settings");
  else setStatus("ok", `Connected · app v${p.version}`);
})();

$("#quals").addEventListener("click", (e) => {
  const b = e.target.closest("button[data-q]");
  if (!b) return;
  quality = b.dataset.q;
  chrome.storage.sync.set({ quality });
  document.querySelectorAll("#quals button").forEach((x) => x.classList.toggle("sel", x === b));
});

$("#floating").addEventListener("change", (e) => chrome.storage.sync.set({ floating: e.target.checked }));

$("#go").addEventListener("click", async () => {
  const url = $("#url").value.trim();
  if (!/^https?:\/\/\S+$/i.test(url)) return msg("Enter a link starting with http:// or https://", "err");
  $("#go").disabled = true;
  const res = await chrome.runtime.sendMessage({ type: "download", url, quality, tabId });
  $("#go").disabled = false;
  if (res?.ok) {
    msg(res.via === "deeplink" ? "Starting Downloader Hub…" : quality === "ask" ? "Opened in the app" : "Download started ✓", "ok");
    if (res.via === "bridge") setTimeout(() => window.close(), 900);
  } else {
    msg(res?.error === "not_running" ? "Downloader Hub is not running." : res?.error || "Failed", "err");
  }
});
