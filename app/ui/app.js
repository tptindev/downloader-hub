const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

const state = {
  settings: null,
  tools: null,
  probe: null,
  selected: "best",
  jobs: new Map(), // id -> job
  history: JSON.parse(localStorage.getItem("dlh.history") || "[]"),
};

// ------------------------------------------------------------------ format helpers
function fmtBytes(n) {
  if (!n && n !== 0) return "";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${n.toFixed(n < 10 && i > 0 ? 1 : 0)} ${u[i]}`;
}
function fmtTime(sec) {
  if (sec == null || !isFinite(sec)) return "";
  sec = Math.round(sec);
  const h = Math.floor(sec / 3600), m = Math.floor((sec % 3600) / 60), s = sec % 60;
  return h ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}` : `${m}:${String(s).padStart(2, "0")}`;
}
function qualityLabel(q) {
  if (q === "best") return t("quality.bestShort");
  if (q === "audio-mp3") return "MP3";
  if (q === "audio-m4a") return "M4A";
  const n = Number(q);
  if (n >= 2160) return "4K";
  if (n >= 1440) return "2K";
  return `${n}p`;
}
function isUrl(s) { return /^https?:\/\/\S+$/i.test(s.trim()); }
function siteOf(url) {
  try { return new URL(url).hostname.replace(/^www\.|^m\./, ""); } catch { return ""; }
}

let toastTimer;
function toast(msg) {
  const el = $("#toast");
  el.textContent = msg;
  el.classList.remove("hidden");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.add("hidden"), 2600);
}

// ------------------------------------------------------------------ tabs
function showTab(name) {
  $$(".nav-item").forEach((b) => b.classList.toggle("active", b.dataset.tab === name));
  $$(".tab").forEach((s) => s.classList.toggle("hidden", s.id !== `tab-${name}`));
  if (name === "history") renderHistory();
  if (name === "settings") refreshTools();
  if (name === "library") window.library.load();
}
$$(".nav-item").forEach((b) => b.addEventListener("click", () => showTab(b.dataset.tab)));

// ------------------------------------------------------------------ tools setup
const TOOL_NAMES = ["yt-dlp", "ffmpeg", "deno"];
function renderSetupList() {
  $("#setupList").innerHTML = TOOL_NAMES.map((n) => `
    <div class="tool-row" id="tool-${n}">
      <span>${n}</span>
      <div class="bar"><i></i></div>
      <span class="state">${t("setup.waiting")}</span>
    </div>`).join("");
}

function setToolsChip() {
  const dot = $("#toolsChip .dot");
  const ready = state.tools?.ready;
  dot.className = "dot " + (ready ? "ok" : "");
  $("#toolsChipText").textContent = ready ? t("tools.ready") : t("tools.setup");
  $("#getBtn").disabled = !ready;
}

async function refreshTools() {
  state.tools = await invoke("tools_status");
  setToolsChip();
  const tl = state.tools;
  $("#toolsGrid").innerHTML = `
    <div>yt-dlp</div><div>${esc(tl.ytdlp_version || "—")} · ${esc(tl.ytdlp || "not installed")}</div>
    <div>ffmpeg</div><div>${esc(tl.ffmpeg || "not installed")}</div>
    <div>JS runtime</div><div>${esc(tl.js_runtime || "none (YouTube may lose formats)")}</div>
    <div>Folder</div><div>${esc(tl.bin_dir)}</div>`;
  return tl;
}

async function runSetup() {
  $("#setupCard").classList.remove("hidden");
  $("#setupError").classList.add("hidden");
  renderSetupList();
  try {
    state.tools = await invoke("tools_setup");
  } catch (e) {
    $("#setupErrorText").textContent = String(e);
    $("#setupError").classList.remove("hidden");
    return;
  }
  setToolsChip();
  if (state.tools.ready) setTimeout(() => $("#setupCard").classList.add("hidden"), 900);
}
$("#setupRetry").addEventListener("click", runSetup);

listen("tools-progress", ({ payload: p }) => {
  $("#setupCard").classList.remove("hidden");
  const row = $(`#tool-${p.tool}`);
  if (!row) return;
  const bar = $(".bar", row), fill = $(".bar i", row), st = $(".state", row);
  bar.classList.remove("indeterminate");
  st.className = "state";
  switch (p.stage) {
    case "start": st.textContent = t("setup.downloading"); break;
    case "download":
      if (p.total) { fill.style.width = `${(p.downloaded / p.total) * 100}%`; st.textContent = `${fmtBytes(p.downloaded)} / ${fmtBytes(p.total)}`; }
      else { bar.classList.add("indeterminate"); st.textContent = fmtBytes(p.downloaded); }
      break;
    case "extract": bar.classList.add("indeterminate"); st.textContent = t("setup.extracting"); break;
    case "done": fill.style.width = "100%"; st.textContent = t("setup.done"); st.classList.add("ok"); break;
    case "error":
      st.textContent = p.tool === "deno" ? t("setup.optional") : t("setup.failed");
      st.classList.add(p.tool === "deno" ? "state" : "err");
      break;
  }
});

// ------------------------------------------------------------------ probe
async function doProbe(url) {
  url = url.trim();
  $("#probeError").classList.add("hidden");
  if (!isUrl(url)) {
    $("#probeError").textContent = t("download.invalid");
    $("#probeError").classList.remove("hidden");
    return;
  }
  const btn = $("#getBtn");
  btn.disabled = true;
  $(".spinner", btn).classList.remove("hidden");
  $("#probeCard").classList.add("hidden");
  try {
    const info = await invoke("probe", { url });
    state.probe = info;
    renderProbe();
  } catch (e) {
    const msg = String(e);
    const code = await invoke("error_code", { text: msg }).catch(() => "unknown");
    $("#probeError").textContent = errorText(code, msg);
    $("#probeError").title = msg;
    $("#probeError").classList.remove("hidden");
  } finally {
    btn.disabled = !state.tools?.ready;
    $(".spinner", btn).classList.add("hidden");
  }
}

function qButton(key, label, sub, extra = "") {
  return `<button class="q ${state.selected === key ? "sel" : ""}" data-q="${key}" aria-label="${esc(label)} ${esc(sub || "")}"><b>${esc(label)}${extra}</b><small>${esc(sub || "")}</small></button>`;
}

function renderProbe() {
  const p = state.probe;
  $("#thumb").src = p.thumbnail || "icon.png";
  $("#duration").textContent = p.duration ? fmtTime(p.duration) : "";
  $("#siteTag").textContent = p.site || siteOf(p.url);
  $("#mediaTitle").textContent = p.title;
  const metaBits = [p.uploader, p.kind === "playlist" ? t("download.playlist", { n: p.entries }) : null].filter(Boolean);
  $("#mediaMeta").textContent = metaBits.join(" · ");

  // Resolutions: standard steps the video actually has, plus its own top one.
  const steps = [2160, 1440, 1080, 720, 480, 360, 240];
  const res = p.resolutions || [];
  const max = res[0] || 0;
  let list = steps.filter((s) => res.some((r) => r >= s && r < s * 1.5) || s === max);
  if (max && !list.includes(max) && !steps.some((s) => Math.abs(s - max) < 40)) list.unshift(max);
  list = [...new Set(list)].sort((a, b) => b - a).slice(0, 6);

  const def = state.settings?.default_quality || "best";
  const allowed = ["best", "audio-mp3", "audio-m4a", ...list.map(String)];
  state.selected = allowed.includes(def) ? def : "best";
  if (!p.has_video && !state.selected.startsWith("audio")) state.selected = "audio-mp3";

  const sizeFor = (r) => {
    const sz = p.sizes || {};
    const keys = Object.keys(sz).map(Number).filter((k) => k <= r * 1.1).sort((a, b) => b - a);
    return keys.length ? "~" + fmtBytes(sz[keys[0]]) : "";
  };
  const videoHtml = p.has_video || p.kind === "playlist"
    ? qButton("best", t("quality.bestShort"), max ? qualityLabel(max) : "", `<span class="tag">HQ</span>`) +
      list.map((r) => qButton(String(r), qualityLabel(r), r >= 1440 ? `${r}p ${sizeFor(r)}` : sizeFor(r))).join("")
    : "";
  $("#videoQ").innerHTML = videoHtml;
  $("#videoGroup").classList.toggle("hidden", !videoHtml);
  const asz = p.audio_size ? "~" + fmtBytes(p.audio_size) : "";
  $("#audioQ").innerHTML =
    qButton("audio-mp3", "MP3", t("quality.mp3Hint")) + qButton("audio-m4a", "M4A", asz || t("quality.m4aHint"));
  updateHint();
  $("#probeCard").classList.remove("hidden");
}

function updateHint() {
  const p = state.probe;
  let h = state.selected.startsWith("audio") ? t("quality.hintAudio") : t("quality.hintVideo");
  if (p && /tiktok/i.test(p.site)) h += " " + t("quality.hintTikTok");
  if (p?.shop_video) h = t("quality.tiktokShop");
  $("#qualityHint").textContent = h;
  $$("#probeCard .q").forEach((b) => b.classList.toggle("sel", b.dataset.q === state.selected));
}

$("#probeCard").addEventListener("click", (e) => {
  const b = e.target.closest(".q");
  if (!b) return;
  state.selected = b.dataset.q;
  updateHint();
});
$("#probeCard").addEventListener("dblclick", (e) => { if (e.target.closest(".q")) $("#dlBtn").click(); });

$("#urlForm").addEventListener("submit", (e) => { e.preventDefault(); doProbe($("#url").value); });
$("#pasteBtn").addEventListener("click", async () => {
  const text = (await invoke("read_clipboard")).trim();
  if (!text) return;
  $("#url").value = text;
  if (isUrl(text) && state.tools?.ready) doProbe(text);
});
$("#url").addEventListener("paste", () => setTimeout(() => {
  const v = $("#url").value.trim();
  if (isUrl(v) && state.tools?.ready) doProbe(v);
}, 0));

$("#dlBtn").addEventListener("click", () => {
  const p = state.probe;
  if (!p) return;
  startDownload({ url: p.url, title: p.title, quality: state.selected, playlist: p.kind === "playlist", thumbnail: p.thumbnail, site: p.site });
  $("#probeCard").classList.add("hidden");
  $("#url").value = "";
  state.probe = null;
});

// ------------------------------------------------------------------ jobs
function startDownload({ url, title, quality, playlist = false, thumbnail, site }) {
  const id = `j${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
  state.jobs.set(id, { id, url, title: title || url, quality, playlist, thumbnail, site: site || siteOf(url), status: "queued", waiting: true, attempt: 1, started: Date.now() });
  renderJobs();
  invoke("start_download", { id, url, quality, playlist, title: title || null }).then((got) => {
    // Same link already downloading: the app keeps the one job.
    if (got && got !== id) {
      state.jobs.delete(id);
      renderJobs();
      toast(t("job.already"));
    }
  });
  return id;
}

// Jobs started outside this window (extension, MCP, before the UI loaded).
function adoptJob(job) {
  if (!job || state.jobs.has(job.id)) return;
  const status = job.status === "progress" || job.status === "processing" || job.status === "queued" ? job.status : job.status;
  state.jobs.set(job.id, {
    id: job.id, url: job.url, title: job.title || job.url, quality: job.quality, playlist: job.playlist,
    site: siteOf(job.url), status, percent: job.percent, speed: job.speed, eta: job.eta,
    downloaded: job.downloaded, total: job.total, stream: job.stream, index: job.index, count: job.count,
    file: job.file, files: (job.files || []).length, message: job.error, source: job.source, started: job.created * 1000,
    waiting: job.waiting, attempt: job.attempt, retryAt: job.retry_at, code: job.error_code,
  });
}

// Queue state from the backend: waiting for a slot / for a retry.
function syncQueue(j, job) {
  if (!job) return;
  j.status = job.status;
  j.waiting = job.waiting;
  j.attempt = job.attempt;
  j.retryAt = job.retry_at;
  if (job.error) j.message = job.error;
}

function jobStatusText(j) {
  switch (j.status) {
    case "queued": {
      if (j.updating) return t("job.updating");
      if (!j.waiting) return t("job.queued");
      if (j.attempt > 1) {
        const left = j.retryAt ? Math.max(0, Math.round(j.retryAt - Date.now() / 1000)) : 0;
        const n = `${j.attempt - 1}/${MAX_RETRIES}`;
        return left ? t("job.retryIn", { n, s: left }) : t("job.retrying", { n });
      }
      return t("job.waiting");
    }
    case "progress": {
      const bits = [];
      let label = t("job.downloading");
      if (j.stream === "video" || j.stream === "audio") label += ` (${t("job." + j.stream)})`;
      bits.push(j.percent != null ? `${label} ${j.percent.toFixed(1)}%` : label);
      if (j.total) bits.push(`${fmtBytes(j.downloaded)} / ${fmtBytes(j.total)}`);
      if (j.speed) bits.push(`${fmtBytes(j.speed)}/s`);
      if (j.eta != null) bits.push(`${fmtTime(j.eta)} ${t("job.left")}`);
      if (j.count > 1) bits.unshift(t("job.item", { i: j.index, n: j.count }));
      return bits.join(" · ");
    }
    case "processing": return (j.count > 1 ? t("job.item", { i: j.index, n: j.count }) + " · " : "") + t("job.processing");
    case "done": return j.files > 1 ? t("job.doneMany", { n: j.files }) : `${t("job.done")} · ${j.file || ""}`;
    case "cancelled": return t("job.cancelled");
    case "error":
      // Shop video saved as audio only (exact text from downloader.rs).
      if (/^TikTok shop video:/.test(j.message || "")) return t("job.tiktokShop");
      return `${t("job.failed")}: ${errorText(j.code, j.message)}`;
  }
  return "";
}

// Plain-words explanation of an error code (errors.rs); the raw message when
// there is none.
function errorText(code, message) {
  const key = `err.${code}`;
  return code && code !== "unknown" && t(key) !== key ? t(key) : message || "";
}

const MAX_RETRIES = 3;
// Retry countdowns tick once a second while any job waits for one.
setInterval(() => {
  for (const j of state.jobs.values()) if (j.status === "queued" && j.waiting && j.attempt > 1) return scheduleRender();
}, 1000);

function renderJobs() {
  const list = [...state.jobs.values()].reverse();
  $("#jobsEmpty").classList.toggle("hidden", list.length > 0);
  const active = list.filter((j) => ["queued", "progress", "processing"].includes(j.status)).length;
  const badge = $("#activeBadge");
  badge.textContent = active;
  badge.classList.toggle("hidden", !active);

  $("#jobs").innerHTML = list.map((j) => {
    const running = ["queued", "progress", "processing"].includes(j.status);
    const indet = j.status === "queued" || j.status === "processing" || (j.status === "progress" && j.percent == null);
    const width = j.status === "done" ? 100 : j.percent || 0;
    let acts = "";
    if (running) acts = `<button class="ghost sm" data-act="cancel" data-id="${j.id}">${t("job.cancel")}</button>`;
    else if (j.status === "done") acts = `
      <button class="ghost sm" data-act="play" data-id="${j.id}">${t("library.play")}</button>
      <button class="ghost sm" data-act="open" data-id="${j.id}">${t("job.open")}</button>
      <button class="ghost sm" data-act="folder" data-id="${j.id}">${t("job.folder")}</button>`;
    else acts = `
      ${j.status === "error" && j.message && errorText(j.code, j.message) !== j.message ? `<button class="ghost sm" data-act="details" data-id="${j.id}">${t("job.details")}</button>` : ""}
      <button class="ghost sm" data-act="retry" data-id="${j.id}">${t("job.retry")}</button>
      <button class="ghost sm" data-act="remove" data-id="${j.id}">${t("job.remove")}</button>`;
    return `
      <div class="job ${j.status}">
        <div style="min-width:0">
          <div class="title" title="${esc(j.title)}">${esc(j.title)}</div>
          <div class="sub"><b>${esc(qualityLabel(j.quality))}</b> · ${esc(j.site)} · <span class="${j.status === "done" ? "st-ok" : ""}">${esc(jobStatusText(j))}</span></div>
        </div>
        <div class="acts">${acts}</div>
        ${j.showDetail ? `<pre class="mono err-detail">${esc(j.message)}</pre>` : ""}
        ${running || j.status === "done" ? `<div class="bar ${indet ? "indeterminate" : ""}"><i style="width:${width}%"></i></div>` : ""}
      </div>`;
  }).join("");
}

$("#jobs").addEventListener("click", (e) => {
  const b = e.target.closest("button[data-act]");
  if (!b) return;
  const j = state.jobs.get(b.dataset.id);
  if (!j) return;
  switch (b.dataset.act) {
    case "cancel": invoke("cancel_download", { id: j.id }); break;
    case "play": window.library.playPath(j.file); break;
    case "details": j.showDetail = !j.showDetail; renderJobs(); break;
    case "open": invoke("open_path", { path: j.file }).catch((err) => toast(String(err))); break;
    case "folder": invoke("reveal_path", { path: j.file }).catch((err) => toast(String(err))); break;
    case "retry": state.jobs.delete(j.id); invoke("forget_jobs", { ids: [j.id] }); startDownload(j); break;
    case "remove": state.jobs.delete(j.id); invoke("forget_jobs", { ids: [j.id] }); renderJobs(); break;
  }
});
$("#clearDone").addEventListener("click", () => {
  const ids = [];
  for (const [id, j] of state.jobs) if (!["queued", "progress", "processing"].includes(j.status)) { state.jobs.delete(id); ids.push(id); }
  invoke("forget_jobs", { ids });
  renderJobs();
});

let renderQueued = false;
function scheduleRender() {
  if (renderQueued) return;
  renderQueued = true;
  requestAnimationFrame(() => { renderQueued = false; renderJobs(); });
}

listen("job", ({ payload: ev }) => {
  if (ev.kind === "created") { adoptJob(ev.job); scheduleRender(); return; }
  const j = state.jobs.get(ev.id);
  if (!j) return;
  switch (ev.kind) {
    case "queued": j.waiting = false; break;
    case "begin": syncQueue(j, ev.job); j.updating = false; break;
    case "retry": syncQueue(j, ev.job); j.updating = false; break;
    case "updating": j.status = "queued"; j.updating = true; break;
    case "start":
      if (ev.title && !j.playlist) j.title = ev.title;
      j.index = ev.index; j.count = ev.count;
      j.status = "progress"; j.percent = null;
      break;
    case "progress":
      Object.assign(j, { status: "progress", percent: ev.percent, speed: ev.speed, eta: ev.eta, downloaded: ev.downloaded, total: ev.total, stream: ev.stream });
      break;
    case "processing": j.status = "processing"; break;
    case "file": j.file = ev.file; break;
    case "done":
      j.status = "done"; j.file = ev.file; j.files = ev.count;
      addHistory(j);
      window.library.refreshIfOpen();
      if (state.settings?.notify && (document.hidden || !document.hasFocus())) {
        invoke("notify", { title: t("job.done"), body: j.title });
      }
      break;
    case "cancelled": j.status = "cancelled"; j.waiting = false; break;
    case "error": j.status = "error"; j.message = ev.message; j.code = ev.job?.error_code; j.updating = false; break;
  }
  scheduleRender();
});

// ------------------------------------------------------------------ history
function addHistory(j) {
  state.history.unshift({ title: j.title, file: j.file, url: j.url, quality: j.quality, site: j.site, files: j.files || 1, time: Date.now() });
  state.history = state.history.slice(0, 500);
  localStorage.setItem("dlh.history", JSON.stringify(state.history));
}

function renderHistory() {
  const q = $("#historySearch").value.trim().toLowerCase();
  const items = state.history.filter((h) => !q || h.title.toLowerCase().includes(q) || (h.site || "").toLowerCase().includes(q));
  $("#historyEmpty").classList.toggle("hidden", items.length > 0);
  const fmt = new Intl.DateTimeFormat(LANG === "vi" ? "vi-VN" : undefined, { dateStyle: "medium", timeStyle: "short" });
  $("#historyList").innerHTML = items.map((h) => {
    const idx = state.history.indexOf(h);
    return `
    <div class="h-item">
      <div class="title" title="${esc(h.title)}">${esc(h.title)}</div>
      <div class="acts">
        <button class="ghost sm" data-hact="play" data-i="${idx}">${t("library.play")}</button>
        <button class="ghost sm" data-hact="open" data-i="${idx}">${t("job.open")}</button>
        <button class="ghost sm" data-hact="folder" data-i="${idx}">${t("job.folder")}</button>
        <button class="ghost sm" data-hact="again" data-i="${idx}" title="${esc(h.url)}">↻</button>
      </div>
      <div class="sub">${esc(qualityLabel(h.quality))} · ${esc(h.site)} · ${fmt.format(h.time)}</div>
    </div>`;
  }).join("");
}
$("#historySearch").addEventListener("input", renderHistory);
$("#historyList").addEventListener("click", (e) => {
  const b = e.target.closest("button[data-hact]");
  if (!b) return;
  const h = state.history[Number(b.dataset.i)];
  if (!h) return;
  if (b.dataset.hact === "play") window.library.playPath(h.file);
  if (b.dataset.hact === "open") invoke("open_path", { path: h.file }).catch((err) => toast(String(err)));
  if (b.dataset.hact === "folder") invoke("reveal_path", { path: h.file }).catch((err) => toast(String(err)));
  if (b.dataset.hact === "again") { showTab("download"); $("#url").value = h.url; doProbe(h.url); }
});
$("#clearHistory").addEventListener("click", () => {
  if (!confirm(t("history.confirmClear"))) return;
  state.history = [];
  localStorage.setItem("dlh.history", "[]");
  renderHistory();
});
// Files deleted in the Library: their history entries go too.
function forgetFiles(paths) {
  const norm = (p) => String(p || "").replace(/\//g, "\\").toLowerCase();
  const gone = new Set(paths.map(norm));
  const before = state.history.length;
  state.history = state.history.filter((h) => !gone.has(norm(h.file)));
  if (state.history.length === before) return;
  localStorage.setItem("dlh.history", JSON.stringify(state.history));
  renderHistory();
}
$("#openFolderBtn").addEventListener("click", () => invoke("open_download_dir").catch((err) => toast(String(err))));

// ------------------------------------------------------------------ settings
function renderSettings() {
  const s = state.settings;
  $$("[data-key]").forEach((el) => {
    const v = s[el.dataset.key];
    if (el.type === "checkbox") el.checked = !!v;
    else el.value = v;
  });
  $("#folderPath").textContent = s.download_dir;
  const bridgeOn = s.bridge_enabled;
  $("#bridgeChip .dot").className = "dot " + (bridgeOn ? "ok" : "err");
  $("#bridgeChip span:last-child").textContent = bridgeOn ? t("nav.extensionReady") : t("nav.extensionOff");
}

async function saveSettings(patch) {
  const prevLang = state.settings.language;
  try {
    state.settings = await invoke("save_settings", { newSettings: { ...state.settings, ...patch } });
    toast(t("settings.saved"));
  } catch (e) {
    toast(String(e));
  }
  if (state.settings.language !== prevLang) {
    setLang(state.settings.language);
    applyI18n();
    renderJobs();
    setToolsChip();
    if (state.probe) renderProbe();
  }
  renderSettings();
}

$$("[data-key]").forEach((el) =>
  el.addEventListener("change", () => {
    const v = el.type === "checkbox" ? el.checked : "num" in el.dataset ? Number(el.value) : el.value;
    saveSettings({ [el.dataset.key]: v });
  }),
);
$("#diagBtn").addEventListener("click", async () => {
  const dir = await invoke("pick_folder");
  if (!dir) return;
  try {
    const zip = await invoke("export_diagnostics", { destDir: dir });
    toast(t("settings.diagnosticsDone"));
    invoke("reveal_path", { path: zip }).catch(() => {});
  } catch (e) {
    toast(String(e));
  }
});
$("#changeFolder").addEventListener("click", async () => {
  const dir = await invoke("pick_folder");
  if (dir) saveSettings({ download_dir: dir });
});
$("#updateBtn").addEventListener("click", async () => {
  const b = $("#updateBtn");
  b.disabled = true;
  $(".spinner", b).classList.remove("hidden");
  try { $("#updateResult").textContent = await invoke("tools_update"); }
  catch (e) { $("#updateResult").textContent = String(e); }
  finally { b.disabled = false; $(".spinner", b).classList.add("hidden"); refreshTools(); }
});
$("#reinstallBtn").addEventListener("click", async () => { showTab("download"); await runSetup(); refreshTools(); });

// ------------------------------------------------------------------ saved cookies, MCP setup
async function renderCookies() {
  const list = await invoke("cookies_list");
  $("#clearCookies").classList.toggle("hidden", !list.length);
  $("#cookieList").innerHTML = list.length
    ? list.map((c) => `<span class="chip" title="${c.count}">${esc(c.site)}<button data-site="${esc(c.site)}" aria-label="${esc(t("settings.cookiesClear"))}">×</button></span>`).join("")
    : `<span class="hint">${esc(t("settings.cookiesNone"))}</span>`;
}
$("#cookieList").addEventListener("click", async (e) => {
  const b = e.target.closest("button[data-site]");
  if (!b) return;
  await invoke("cookies_clear", { site: b.dataset.site });
  renderCookies();
});
$("#clearCookies").addEventListener("click", async () => { await invoke("cookies_clear", { site: null }); renderCookies(); });

let mcpSetup = null;
async function renderMcp() {
  mcpSetup = await invoke("mcp_setup");
  $("#mcpClaudeCode").textContent = mcpSetup.claudeCode;
  $("#mcpCodex").textContent = mcpSetup.codex;
  $("#mcpClaudeDesktop").textContent = mcpSetup.claudeDesktop;
}
document.addEventListener("click", async (e) => {
  const b = e.target.closest("button[data-copy]");
  if (!b || !mcpSetup) return;
  try { await navigator.clipboard.writeText(mcpSetup[b.dataset.copy]); toast(t("settings.copied")); }
  catch (err) { toast(String(err)); }
});

// ------------------------------------------------------------------ links from the extension / deep links
async function drainExternal() {
  const reqs = await invoke("take_external");
  for (const r of reqs) {
    if (r.quality === "ask") {
      showTab("download");
      $("#url").value = r.url;
      if (state.tools?.ready) doProbe(r.url);
    } else {
      const quality = r.quality === "default" ? state.settings.default_quality : r.quality;
      startDownload({ url: r.url, title: r.title, quality });
      toast(t("download.added"));
    }
  }
}
listen("external", drainExternal);

// ------------------------------------------------------------------ boot
(async function boot() {
  state.settings = await invoke("get_settings");
  setLang(state.settings.language);
  applyI18n();
  renderSettings();
  for (const job of await invoke("list_jobs")) adoptJob(job);
  renderCookies();
  renderMcp();
  renderJobs();
  const info = await invoke("app_info");
  $("#version").textContent = `v${info.version}`;
  $("#bridgeChip").title = `127.0.0.1:${info.bridgePort}`;

  await refreshTools();
  if (!state.tools.ready) runSetup();
  drainExternal();
  $("#url").focus();
})();

// Keyboard: Ctrl+V anywhere on the Download tab pastes into the link box.
document.addEventListener("keydown", (e) => {
  if (e.ctrlKey && e.key.toLowerCase() === "v" && document.activeElement !== $("#url") && !$("#tab-download").classList.contains("hidden")) {
    $("#url").focus();
  }
});
