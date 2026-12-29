// Library tab: browse the download folder and play files in the built-in player.
// Loaded after app.js and shares its globals ($, $$, esc, t, invoke, fmtBytes, fmtTime, toast, showTab).
(() => {
  const { convertFileSrc } = window.__TAURI__.core;
  const video = $("#media");
  const stage = $("#stage");
  const lib = {
    files: [],
    kind: "all",
    current: null, // MediaFile being played
    meta: new Map(), // path -> MediaMeta | Promise
    loaded: false,
    selected: new Set(), // paths ticked for deletion
  };
  const HEVC_OK = !!video.canPlayType('video/mp4; codecs="hvc1.1.6.L93.B0"');
  const POS_KEY = "dlh.positions";
  const positions = JSON.parse(localStorage.getItem(POS_KEY) || "{}");

  const baseName = (f) => f.name.replace(/\.[^.]+$/, "");
  const siteName = (f) => f.folder || "";
  const needsHevc = (m) => m && /^(hevc|h265)$/i.test(m.vcodec || "") && !HEVC_OK;

  // ---------------------------------------------------------------- list
  async function loadLibrary() {
    try {
      lib.files = await invoke("list_library", { query: null, kind: null, limit: 1000 });
    } catch (err) {
      lib.files = [];
      toast(String(err));
    }
    lib.loaded = true;
    const paths = new Set(lib.files.map((f) => f.path));
    for (const p of lib.selected) if (!paths.has(p)) lib.selected.delete(p);
    renderLibrary();
  }

  function visibleFiles() {
    const q = $("#libSearch").value.trim().toLowerCase();
    let list = lib.files.filter((f) =>
      (lib.kind === "all" || f.kind === lib.kind) &&
      (!q || f.name.toLowerCase().includes(q) || siteName(f).toLowerCase().includes(q)));
    switch ($("#libSort").value) {
      case "oldest": list = list.slice().sort((a, b) => a.modified - b.modified); break;
      case "name": list = list.slice().sort((a, b) => a.name.localeCompare(b.name)); break;
      case "size": list = list.slice().sort((a, b) => b.size - a.size); break;
      default: list = list.slice().sort((a, b) => b.modified - a.modified);
    }
    return list;
  }

  const ICON_NOTE = `<svg viewBox="0 0 24 24"><path d="M9 18V5l11-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="17" cy="16" r="3"/></svg>`;
  const ICON_PLAY = `<svg viewBox="0 0 24 24"><path d="M7 5v14l12-7z"/></svg>`;
  const ICON_TRASH = `<svg viewBox="0 0 24 24"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/></svg>`;
  const ICON_FOLDER = `<svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>`;

  function renderLibrary() {
    const list = visibleFiles();
    const fmt = new Intl.DateTimeFormat(LANG === "vi" ? "vi-VN" : undefined, { dateStyle: "short", timeStyle: "short" });
    $("#libEmpty").classList.toggle("hidden", list.length > 0);
    $("#libEmptyText").textContent = t(lib.files.length ? "library.noMatch" : "library.empty");
    $("#libList").innerHTML = list.map((f) => {
      const i = lib.files.indexOf(f);
      const playing = lib.current && lib.current.path === f.path;
      const sel = lib.selected.has(f.path);
      return `
      <div class="lib-row${playing ? " playing" : ""}${sel ? " sel" : ""}" data-i="${i}" tabindex="0">
        <label class="chk"><input type="checkbox" data-sel${sel ? " checked" : ""} aria-label="${esc(t("library.select"))}" /><span></span></label>
        <div class="file">
          <div class="thumb${f.kind === "audio" ? " audio" : ""}">${f.kind === "audio" ? ICON_NOTE : ""}<span class="dur hidden"></span></div>
          <div style="min-width:0">
            <div class="name" title="${esc(f.name)}">${esc(f.kind === "audio" ? f.name : baseName(f))}</div>
            <div class="site">${esc([siteName(f), f.ext.toUpperCase()].filter(Boolean).join(" · "))}</div>
          </div>
        </div>
        <span class="num" data-dur>–</span>
        <span class="num">${esc(fmtBytes(f.size))}</span>
        <span class="num">${esc(fmt.format(f.modified * 1000))}</span>
        <div class="acts">
          <button class="ghost sm" data-lact="play" data-i="${i}">${ICON_PLAY}${esc(t("library.play"))}</button>
          <button class="ghost sm" data-lact="folder" data-i="${i}">${ICON_FOLDER}${esc(t("library.showFolder"))}</button>
          <button class="ghost sm danger icon" data-lact="delete" data-i="${i}" title="${esc(t("library.deleteForever"))}" aria-label="${esc(t("library.deleteForever"))}">${ICON_TRASH}</button>
        </div>
      </div>`;
    }).join("");
    $$("#libList .lib-row").forEach((row) => observer.observe(row));
    updateSelBar();
  }

  // ---------------------------------------------------------------- select & delete
  function updateSelBar() {
    const n = lib.selected.size;
    $("#libSelBar").classList.toggle("hidden", n === 0);
    $("#libTools").classList.toggle("hidden", n > 0);
    $("#libList").classList.toggle("selecting", n > 0);
    $("#libSelCount").textContent = t("library.selected", { n });
    const shown = visibleFiles();
    const all = shown.length > 0 && shown.every((f) => lib.selected.has(f.path));
    $("#libSelAll").checked = all;
    $("#libSelAll").indeterminate = n > 0 && !all;
  }

  function setSelected(f, on) {
    if (on) lib.selected.add(f.path);
    else lib.selected.delete(f.path);
    const row = $(`#libList .lib-row[data-i="${lib.files.indexOf(f)}"]`);
    if (row) {
      row.classList.toggle("sel", on);
      $("input[data-sel]", row).checked = on;
    }
    updateSelBar();
  }

  function selectAll(on) {
    if (on) visibleFiles().forEach((f) => lib.selected.add(f.path));
    else lib.selected.clear();
    renderLibrary();
  }

  // Resolves true when the user confirms deleting `files` for good.
  function confirmDelete(files) {
    const modal = $("#delModal");
    if (!modal.classList.contains("hidden")) return Promise.resolve(false);
    const opener = document.activeElement;
    $("#delTitle").textContent = files.length === 1 ? t("library.delTitleOne") : t("library.delTitle", { n: files.length });
    const names = files.slice(0, 8).map((f) => `<li title="${esc(f.path)}">${esc(f.name)}</li>`);
    if (files.length > 8) names.push(`<li>${esc(t("library.delMore", { n: files.length - 8 }))}</li>`);
    $("#delList").innerHTML = names.join("");
    modal.classList.remove("hidden");
    $('[data-mact="cancel"]', modal).focus();
    return new Promise((resolve) => {
      const done = (ok) => {
        modal.classList.add("hidden");
        modal.removeEventListener("click", onClick);
        document.removeEventListener("keydown", onKey, true);
        if (opener && opener.isConnected) opener.focus();
        resolve(ok);
      };
      const onClick = (e) => {
        const b = e.target.closest("[data-mact]");
        if (b) done(b.dataset.mact === "ok");
        else if (e.target === modal) done(false);
      };
      const onKey = (e) => {
        if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); done(false); return; }
        // Keep the keyboard inside the dialog.
        const btns = $$("[data-mact]", modal);
        if (e.key === "Tab") {
          e.preventDefault();
          const i = btns.indexOf(document.activeElement);
          btns[(i + (e.shiftKey ? btns.length - 1 : 1) + btns.length) % btns.length].focus();
        } else if (!modal.contains(e.target)) {
          e.preventDefault();
          e.stopPropagation();
        }
      };
      modal.addEventListener("click", onClick);
      document.addEventListener("keydown", onKey, true);
    });
  }

  // Unloads the player so Windows lets go of the file.
  function stopPlayer() {
    video.pause();
    video.removeAttribute("src");
    video.removeAttribute("poster");
    video.load();
    lib.current = null;
    stage.classList.remove("has-media", "playing");
    $("#now").classList.add("hidden");
    $("#stageErr").classList.add("hidden");
  }

  async function deleteFiles(files) {
    if (!files.length || !(await confirmDelete(files))) return;
    if (lib.current && files.some((f) => f.path === lib.current.path)) stopPlayer();
    let results;
    try {
      results = await invoke("delete_media", { paths: files.map((f) => f.path) });
    } catch (err) {
      return toast(t("library.delFailed", { n: files.length, err: String(err) }));
    }
    const ok = results.filter((r) => r.ok).map((r) => r.path);
    const failed = results.filter((r) => !r.ok);
    for (const p of ok) {
      lib.selected.delete(p);
      lib.meta.delete(p);
      delete positions[p];
    }
    localStorage.setItem(POS_KEY, JSON.stringify(positions));
    if (ok.length && typeof forgetFiles === "function") forgetFiles(ok);
    if (failed.length) toast(t("library.delFailed", { n: failed.length, err: failed[0].error || "" }));
    else toast(ok.length === 1 ? t("library.deletedOne") : t("library.deleted", { n: ok.length }));
    await loadLibrary();
  }

  $("#libSelBar").addEventListener("click", (e) => {
    const b = e.target.closest("[data-sact]");
    if (!b) return;
    if (b.dataset.sact === "all") selectAll(true);
    if (b.dataset.sact === "cancel") selectAll(false);
    if (b.dataset.sact === "delete") deleteFiles(lib.files.filter((f) => lib.selected.has(f.path)));
  });
  $("#libSelAll").addEventListener("change", (e) => selectAll(e.target.checked && !e.target.indeterminate));
  $("#libList").addEventListener("change", (e) => {
    if (!e.target.matches("input[data-sel]")) return;
    const f = lib.files[Number(e.target.closest(".lib-row").dataset.i)];
    if (f) setSelected(f, e.target.checked);
  });

  // Thumbnails and durations load as rows scroll into view.
  const observer = new IntersectionObserver((entries) => {
    for (const e of entries) {
      if (!e.isIntersecting) continue;
      observer.unobserve(e.target);
      const f = lib.files[Number(e.target.dataset.i)];
      if (f) metaFor(f).then((m) => fillRow(e.target, f, m));
    }
  }, { root: null, rootMargin: "200px" });

  function metaFor(f) {
    const hit = lib.meta.get(f.path);
    if (hit) return Promise.resolve(hit);
    const p = invoke("media_meta", { path: f.path })
      .catch(() => ({}))
      .then((m) => (lib.meta.set(f.path, m), m));
    lib.meta.set(f.path, p);
    return p;
  }

  function fillRow(row, f, m) {
    if (!m) return;
    const thumb = $(".thumb", row);
    if (m.thumb) {
      thumb.style.backgroundImage = `url("${convertFileSrc(m.thumb)}")`;
      thumb.classList.add("has-cover");
    }
    if (m.duration) {
      const d = fmtTime(m.duration);
      $("[data-dur]", row).textContent = d;
      const badge = $(".dur", thumb);
      badge.textContent = d;
      badge.classList.remove("hidden");
    }
    if (needsHevc(m)) {
      const site = $(".site", row);
      site.textContent = "⚠ " + t("library.needsHevc");
      site.classList.add("warn");
    }
  }

  $("#libSearch").addEventListener("input", renderLibrary);
  $("#libSort").addEventListener("change", renderLibrary);
  $("#libKind").addEventListener("click", (e) => {
    const b = e.target.closest("button[data-kind]");
    if (!b) return;
    lib.kind = b.dataset.kind;
    $$("#libKind button").forEach((x) => x.classList.toggle("active", x === b));
    renderLibrary();
  });
  $("#libList").addEventListener("click", (e) => {
    if (e.target.closest(".chk")) return; // handled by the change event
    const b = e.target.closest("button[data-lact]");
    const row = e.target.closest(".lib-row");
    if (!row) return;
    const f = lib.files[Number(row.dataset.i)];
    if (!f) return;
    if (b && b.dataset.lact === "folder") return void invoke("reveal_path", { path: f.path }).catch((err) => toast(String(err)));
    if (b && b.dataset.lact === "delete") return void deleteFiles([f]);
    // While files are ticked, clicking a row ticks it instead of playing it.
    if (!b && lib.selected.size) return void setSelected(f, !lib.selected.has(f.path));
    play(f);
  });
  $("#libList").addEventListener("keydown", (e) => {
    const row = e.target.closest(".lib-row");
    if (!row || e.key !== "Enter" || e.target !== row) return;
    const f = lib.files[Number(row.dataset.i)];
    if (lib.selected.size) setSelected(f, !lib.selected.has(f.path));
    else play(f);
  });

  // ---------------------------------------------------------------- player
  function savePosition() {
    const f = lib.current;
    if (!f || !isFinite(video.duration)) return;
    const near = video.currentTime < 5 || video.duration - video.currentTime < 10;
    if (near) delete positions[f.path];
    else positions[f.path] = Math.floor(video.currentTime);
    const keys = Object.keys(positions);
    if (keys.length > 200) delete positions[keys[0]];
    localStorage.setItem(POS_KEY, JSON.stringify(positions));
  }

  async function play(f, { autoplay = true } = {}) {
    if (!f) return;
    savePosition();
    lib.current = f;
    stage.classList.add("has-media");
    $("#stageErr").classList.add("hidden");
    $("#now").classList.remove("hidden");
    $("#nowTitle").textContent = f.kind === "audio" ? f.name : baseName(f);
    $("#nowTitle").title = f.path;
    $("#nowSite").textContent = [siteName(f), f.ext.toUpperCase(), fmtBytes(f.size)].filter(Boolean).join(" · ");
    $$("#libList .lib-row").forEach((r) => r.classList.toggle("playing", lib.files[Number(r.dataset.i)] === f));
    video.removeAttribute("poster");
    video.src = convertFileSrc(f.path);
    video.load();
    const resume = positions[f.path];
    if (resume) video.addEventListener("loadedmetadata", () => { video.currentTime = resume; }, { once: true });
    if (autoplay) video.play().catch(() => {});
    const m = await metaFor(f);
    if (lib.current !== f) return;
    if (m.thumb && f.kind === "audio") video.poster = convertFileSrc(m.thumb);
    if (needsHevc(m)) showError(t("library.errHevc"));
  }

  function showError(msg) {
    video.pause();
    $("#stageErrText").textContent = msg;
    $("#stageErr").classList.remove("hidden");
  }

  video.addEventListener("error", () => {
    if (!lib.current) return;
    const m = lib.meta.get(lib.current.path);
    showError(m && needsHevc(m) ? t("library.errHevc") : t("library.errPlay"));
  });
  // A video track the WebView cannot decode plays as audio only, with no picture.
  video.addEventListener("loadedmetadata", () => {
    if (!lib.current || lib.current.kind !== "video" || video.videoWidth) return;
    const m = lib.meta.get(lib.current.path);
    const hevc = m && !(m instanceof Promise) && /^(hevc|h265)$/i.test(m.vcodec || "");
    showError(t(hevc ? "library.errHevc" : "library.errPlay"));
  });

  const setFill = (el, frac) => el.style.setProperty("--p", `${Math.max(0, Math.min(1, frac)) * 100}%`);
  let seeking = false;
  function updateTime() {
    const d = isFinite(video.duration) ? video.duration : 0;
    $("#time").textContent = `${fmtTime(video.currentTime) || "0:00"} / ${fmtTime(d) || "0:00"}`;
    if (!seeking) {
      $("#seek").value = d ? Math.round((video.currentTime / d) * 1000) : 0;
      setFill($("#seek"), d ? video.currentTime / d : 0);
    }
  }
  video.addEventListener("timeupdate", updateTime);
  video.addEventListener("durationchange", updateTime);
  video.addEventListener("play", () => stage.classList.add("playing"));
  video.addEventListener("pause", () => { stage.classList.remove("playing"); savePosition(); });
  video.addEventListener("ended", () => {
    stage.classList.remove("playing");
    savePosition();
    // Play the next file in the list as it is shown.
    const list = visibleFiles();
    const i = list.findIndex((f) => lib.current && f.path === lib.current.path);
    if (i >= 0 && i + 1 < list.length) play(list[i + 1]);
  });

  $("#seek").addEventListener("input", (e) => {
    seeking = true;
    setFill(e.target, e.target.value / 1000);
    if (isFinite(video.duration)) $("#time").textContent = `${fmtTime((e.target.value / 1000) * video.duration)} / ${fmtTime(video.duration)}`;
  });
  $("#seek").addEventListener("change", (e) => {
    if (isFinite(video.duration)) video.currentTime = (e.target.value / 1000) * video.duration;
    seeking = false;
  });

  const setVolume = (v) => { video.volume = Math.max(0, Math.min(1, v)); };
  video.volume = Number(localStorage.getItem("dlh.volume") ?? 1);
  video.addEventListener("volumechange", () => {
    $("#vol").value = Math.round((video.muted ? 0 : video.volume) * 100);
    setFill($("#vol"), video.muted ? 0 : video.volume);
    stage.classList.toggle("muted", video.muted || video.volume === 0);
    localStorage.setItem("dlh.volume", String(video.volume));
  });
  video.dispatchEvent(new Event("volumechange"));
  $("#vol").addEventListener("input", (e) => { video.muted = false; setVolume(e.target.value / 100); });
  $("#speed").addEventListener("change", (e) => { video.playbackRate = Number(e.target.value); });
  video.addEventListener("loadeddata", () => { video.playbackRate = Number($("#speed").value); });

  const toggle = () => { if (!lib.current) return; video.paused ? video.play().catch(() => {}) : video.pause(); };
  const skip = (s) => { if (lib.current && isFinite(video.duration)) video.currentTime = Math.max(0, Math.min(video.duration, video.currentTime + s)); };
  const fullscreen = () => (document.fullscreenElement ? document.exitFullscreen() : stage.requestFullscreen()).catch(() => {});
  const pip = () => {
    if (document.pictureInPictureElement) return document.exitPictureInPicture().catch(() => {});
    if (lib.current && lib.current.kind === "video") video.requestPictureInPicture().catch((err) => toast(String(err)));
  };

  function action(name) {
    switch (name) {
      case "toggle": toggle(); break;
      case "back": skip(-10); break;
      case "fwd": skip(10); break;
      case "mute": video.muted = !video.muted; if (!video.muted && video.volume === 0) video.volume = 0.5; break;
      case "pip": pip(); break;
      case "full": fullscreen(); break;
      case "folder": if (lib.current) invoke("reveal_path", { path: lib.current.path }).catch((err) => toast(String(err))); break;
      case "external": if (lib.current) { video.pause(); invoke("open_path", { path: lib.current.path }).catch((err) => toast(String(err))); } break;
    }
  }
  $("#libPlayer").addEventListener("click", (e) => {
    const b = e.target.closest("[data-pact]");
    if (b) action(b.dataset.pact);
  });
  video.addEventListener("click", toggle);
  video.addEventListener("dblclick", fullscreen);

  // Hide the controls while the mouse rests over a playing video.
  let idleTimer = 0;
  stage.addEventListener("mousemove", () => {
    stage.classList.remove("idle");
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => stage.classList.add("idle"), 2500);
  });
  stage.addEventListener("mouseleave", () => stage.classList.remove("idle"));

  // Keyboard shortcuts while the Library tab is open and no text box has focus.
  document.addEventListener("keydown", (e) => {
    if ($("#tab-library").classList.contains("hidden") || !lib.current) return;
    if (!$("#delModal").classList.contains("hidden")) return;
    const el = document.activeElement;
    if (el && (el.tagName === "INPUT" && el.type !== "range" || el.tagName === "TEXTAREA" || el.tagName === "SELECT")) return;
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    const k = e.key.toLowerCase();
    const map = {
      " ": () => toggle(), k: () => toggle(),
      arrowleft: () => skip(-5), arrowright: () => skip(5), j: () => skip(-10), l: () => skip(10),
      arrowup: () => { video.muted = false; setVolume(video.volume + 0.05); },
      arrowdown: () => setVolume(video.volume - 0.05),
      m: () => action("mute"), f: () => fullscreen(), p: () => pip(),
    };
    if (!map[k]) return;
    if (el && el.type === "range" && k.startsWith("arrow")) return; // let sliders use arrows
    e.preventDefault();
    map[k]();
  });
  window.addEventListener("beforeunload", savePosition);

  // ---------------------------------------------------------------- API for app.js
  window.library = {
    load: loadLibrary,
    refreshIfOpen() { if (!$("#tab-library").classList.contains("hidden")) loadLibrary(); },
    // Open the Library tab and play a file by path (Play buttons on jobs and history).
    async playPath(path) {
      const norm = (p) => String(p || "").replace(/\//g, "\\").toLowerCase();
      const files = await invoke("list_library", { query: null, kind: null, limit: 1000 }).catch(() => []);
      const f = files.find((x) => norm(x.path) === norm(path));
      if (!f) return toast(t("library.notFound"));
      showTab("library");
      await loadLibrary();
      play(lib.files.find((x) => x.path === f.path) || f);
    },
  };
})();
