import {
  $,
  $$,
  state,
  app,
  PRESETS,
  FORMAT_LABEL,
  IS_TAURI,
  esc,
  formatBytes,
  errorMessage,
  showToast,
  inferKind,
  isArchiveName,
  defaultDestination,
  normalizePreferences,
  pathCrumbs,
  basename,
  dirname,
} from "./util.js";
import {
  invoke,
  listen,
  pickArchive,
  takePendingRequest,
  installFinderActions,
  finderActionsStatus,
  loadUiState,
  saveUiState,
  setupNativeDrop,
  revealPath,
} from "./bridge.js";
import { onProgressEvent } from "./progress.js";
import { closeModal, submitModal, trapFocus, trapModalFocus } from "./modal.js";
import { icons } from "./ui.js";
import * as browser from "./browser.js";
import * as analyze from "./analyze.js";
import * as create from "./create.js";
import * as archive from "./archive.js";
import * as prefs from "./prefs.js";
import * as updater from "./updater.js";
import * as installer from "./installer.js";

function drawerBusy() {
  if (state.drawer.type === "create") return create.isBusy();
  if (state.drawer.type === "analyze") return state.analyze.status === "analyzing";
  if (state.drawer.type === "extract" || state.drawer.type === "test") return archive.isBusy();
  if (state.drawer.type === "updates") return state.updates.status === "downloading";
  if (state.drawer.type === "installer") return installer.isBusy();
  return false;
}

function renderDrawerByType() {
  if (state.drawer.type === "create") create.renderDrawer();
  else if (state.drawer.type === "analyze") analyze.renderDrawer();
  else if (state.drawer.type === "preferences") prefs.renderDrawer();
  else if (state.drawer.type === "updates") updater.renderDrawer();
  else if (state.drawer.type === "installer") installer.renderDrawer();
  else if (state.drawer.type === "extract" || state.drawer.type === "test") archive.renderDrawer();
}

let drawerRestoreFocus = null;

app.openDrawer = (type) => {
  const drawer = $("#drawer");
  if (drawer.hidden) {
    drawerRestoreFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  }
  state.drawer.type = type;
  drawer.dataset.drawer = type;
  drawer.hidden = false;
  $("#drawer-scrim").hidden = false;
  renderDrawerByType();
  app.refreshDrawerBusy();
};

app.closeDrawer = ({ silent = false } = {}) => {
  if (!silent && drawerBusy()) return;
  const wasOpen = !$("#drawer").hidden;
  state.drawer.type = null;
  $("#drawer").hidden = true;
  $("#drawer-scrim").hidden = true;
  app.refreshDrawerBusy();
  if (wasOpen && drawerRestoreFocus && document.contains(drawerRestoreFocus) && drawerRestoreFocus.offsetParent !== null) {
    const target = drawerRestoreFocus;
    setTimeout(() => {
      if (document.contains(target) && target.offsetParent !== null) target.focus();
    }, 0);
  }
  drawerRestoreFocus = null;
};

function isTccProtectedFolder(path) {
  if (!path || state.caps.platform !== "macos") return false;
  const home = String(state.caps.homeDir || "").replace(/\/+$/, "").toLowerCase();
  const target = String(path).replace(/\/+$/, "").toLowerCase();
  if (!home || !target.startsWith(`${home}/`)) return false;
  const rel = target.slice(home.length + 1);
  return ["desktop", "documents", "downloads"].some((name) => rel === name || rel.startsWith(`${name}/`));
}

function finderSupported() {
  return state.caps.platform !== "linux";
}

let uiSaveTimer = null;

function uiStateSnapshot() {
  const width = Math.round(window.innerWidth) || state.ui.windowWidth || null;
  const height = Math.round(window.innerHeight) || state.ui.windowHeight || null;
  return {
    windowWidth: width,
    windowHeight: height,
    recentArchives: state.recentArchives.slice(0, 8),
    lastFolder: state.browser.path || state.lastFolder || null,
    browserSort: { key: state.browser.sort.key, dir: state.browser.sort.dir },
    archiveSort: { key: state.archive.sort.key, dir: state.archive.sort.dir },
    preferences: normalizePreferences(state.prefs),
  };
}

async function saveUiNow() {
  try {
    await saveUiState(uiStateSnapshot());
  } catch (err) {
    console.warn("Krat: could not save UI state", err);
  }
}

app.persistUiStateSoon = () => {
  clearTimeout(uiSaveTimer);
  uiSaveTimer = setTimeout(() => {
    uiSaveTimer = null;
    saveUiNow();
  }, 400);
};

app.saveUiState = async (immediate = false) => {
  if (immediate || !uiSaveTimer) {
    clearTimeout(uiSaveTimer);
    uiSaveTimer = null;
    await saveUiNow();
    return;
  }
  app.persistUiStateSoon();
};

function renderRecentMenu() {
  const host = $("#recent-menu-items");
  const clear = $("#clear-recent");
  if (host) {
    if (!state.recentArchives.length) {
      host.innerHTML = '<button class="menu-item" type="button" role="menuitem" disabled>No recent archives</button>';
    } else {
      host.innerHTML = state.recentArchives
        .map(
          (path) =>
            `<button class="menu-item recent-item" type="button" role="menuitem" data-action="open-recent" data-path="${esc(path)}" title="${esc(path)}"><span class="recent-name">${esc(basename(path))}</span><span class="recent-dir">${esc(dirname(path))}</span></button>`
        )
        .join("");
    }
  }
  if (clear) {
    clear.disabled = !state.recentArchives.length;
    clear.hidden = !state.recentArchives.length;
  }
}

app.renderRecentMenu = renderRecentMenu;

app.rememberRecent = (path) => {
  if (!path || typeof path !== "string") return;
  state.recentArchives = [path, ...state.recentArchives.filter((item) => item !== path)].slice(0, 8);
  renderRecentMenu();
  app.persistUiStateSoon();
};

function applyLoadedUiState(loaded) {
  if (!loaded || typeof loaded !== "object") return;
  state.prefs = normalizePreferences(loaded.preferences);
  state.recentArchives = Array.isArray(loaded.recentArchives)
    ? Array.from(new Set(loaded.recentArchives.filter((item) => typeof item === "string" && item))).slice(0, 8)
    : [];
  state.lastFolder = typeof loaded.lastFolder === "string" && loaded.lastFolder ? loaded.lastFolder : null;
  const validDir = (dir) => dir === "asc" || dir === "desc";
  if (loaded.browserSort && ["name", "size", "type", "date"].includes(loaded.browserSort.key) && validDir(loaded.browserSort.dir)) {
    state.browser.sort = { key: loaded.browserSort.key, dir: loaded.browserSort.dir };
  }
  if (loaded.archiveSort && ["name", "size", "ratio", "type", "date"].includes(loaded.archiveSort.key) && validDir(loaded.archiveSort.dir)) {
    state.archive.sort = { key: loaded.archiveSort.key, dir: loaded.archiveSort.dir };
  }
  if (Number.isFinite(loaded.windowWidth)) state.ui.windowWidth = Math.round(loaded.windowWidth);
  if (Number.isFinite(loaded.windowHeight)) state.ui.windowHeight = Math.round(loaded.windowHeight);
}

app.updateDrawerHeader = ({ eyebrow, title }) => {
  const eb = $("#drawer-eyebrow");
  const tt = $("#drawer-title");
  if (eb) eb.textContent = eyebrow;
  if (tt) tt.textContent = title;
};

app.refreshDrawerBusy = () => {
  const busy = drawerBusy();
  const closeBtn = $("#drawer-close");
  if (closeBtn) {
    closeBtn.disabled = busy;
    closeBtn.title = busy ? "Stop the current job first" : "Close panel";
  }
};

app.renderList = () => {
  if (archive.archiveActive()) archive.renderList();
  else browser.render();
};

app.updateChrome = () => {
  updateToolbar();
  updateMenuItems();
  updatePathbar();
  updateStatusbar();
  app.refreshDrawerBusy();
};

function archiveLoaded() {
  return Boolean(state.archive.info) && state.archive.status === "loaded";
}

function selectedArchiveCount() {
  const info = state.archive.info;
  if (!info) return 0;
  return info.entries.filter((entry) => !entry.is_dir && !entry.is_symlink && entry.supported !== false && state.archive.selection.has(entry.path)).length;
}

function updateToolbar() {
  const busy = drawerBusy();
  const inArchive = archive.archiveActive();
  const loaded = archiveLoaded();
  const add = $("#tool-add");
  const extract = $("#tool-extract");
  const test = $("#tool-test");
  const analyzeBtn = $("#tool-analyze");
  const open = $("#tool-open");
  const up = $("#tool-up");
  if (add) {
    add.disabled = busy || (inArchive && !loaded);
    add.title = inArchive ? "Add files or folders to this archive" : "Create an archive from selected items";
  }
  if (open) open.disabled = busy;
  if (inArchive) {
    if (extract) extract.disabled = busy || !loaded || selectedArchiveCount() === 0;
    if (test) test.disabled = busy || !loaded;
    if (analyzeBtn) analyzeBtn.disabled = true;
    if (up) up.disabled = busy;
  } else {
    if (extract) extract.disabled = busy || state.browser.loading || browser.selectedArchivePaths().length === 0;
    if (test) test.disabled = true;
    if (analyzeBtn) analyzeBtn.disabled = busy || state.browser.loading;
    if (up) up.disabled = busy || !state.browser.parent || state.browser.loading;
  }
}

function updateMenuItems() {
  const busy = drawerBusy();
  const inArchive = archive.archiveActive();
  const loaded = archiveLoaded();
  let selectedFiles = 0;
  if (state.archive.info) {
    selectedFiles = state.archive.info.entries.filter(
      (entry) => !entry.is_dir && !entry.is_symlink && entry.supported !== false && state.archive.selection.has(entry.path)
    ).length;
  }
  for (const item of $$("[data-need]")) {
    const need = item.dataset.need;
    let disabled = false;
    if (need === "archive") disabled = !loaded || busy;
    else if (need === "archive-selection") disabled = !loaded || busy || selectedArchiveCount() === 0;
    else if (need === "archive-single") disabled = !loaded || busy || selectedFiles !== 1;
    else if (need === "extractable") {
      disabled = busy || !((loaded && selectedArchiveCount() > 0) || (!inArchive && browser.selectedArchivePaths().length > 0));
    } else if (need === "browser") disabled = inArchive || busy || state.browser.loading;
    else if (need === "job") disabled = !busy;
    item.disabled = disabled;
  }
  for (const item of $$("#recent-menu-items [data-action='open-recent']")) item.disabled = busy;
}

function updatePathbar() {
  const input = $("#path-input");
  const crumbs = $("#path-crumbs");
  const editBtn = $("#path-edit");
  const tags = $("#path-tags");
  const icon = $("#path-icon");
  const filter = $("#entry-filter");
  const pickBtn = $("#path-pick-folder");
  const closeBtn = $("#path-close-archive");
  const upBtn = $(".path-up");
  const busy = drawerBusy();
  const inArchive = archive.archiveActive();
  const editing = !inArchive && state.browser.editingPath;
  if (input) {
    input.readOnly = inArchive;
    input.hidden = !inArchive && !editing;
    if (inArchive) {
      if (document.activeElement !== input && input.value !== state.archive.path) input.value = state.archive.path;
    } else if (editing && document.activeElement !== input && input.value !== state.browser.path) {
      input.value = state.browser.path;
    }
  }
  if (icon) {
    icon.classList.toggle("is-archive", inArchive);
    icon.innerHTML = inArchive ? icons.archive : icons.folder;
  }
  if (crumbs) {
    crumbs.hidden = inArchive || editing;
    if (!inArchive && !editing) {
      const list = pathCrumbs(state.browser.path);
      const sep = state.browser.path.includes("\\") && !state.browser.path.includes("/") ? "\\" : "/";
      crumbs.innerHTML = list
        .map((crumb, index) => {
          const current = index === list.length - 1;
          const rootSlash = index === 1 && list[0].label === "/";
          const separator = index > 0 && !rootSlash ? `<span class="crumb-sep" aria-hidden="true">${sep}</span>` : "";
          return `${separator}<button class="crumb${current ? " current" : ""}" type="button" data-action="path-crumb" data-path="${esc(crumb.path)}" title="${esc(crumb.path)}">${esc(crumb.label)}</button>`;
        })
        .join("");
    }
  }
  if (editBtn) editBtn.hidden = inArchive || editing;
  if (tags) {
    if (inArchive) {
      const info = state.archive.info;
      if (info) {
        const parts = [];
        parts.push(`<span class="tag">${esc(info.format_label || FORMAT_LABEL[info.format] || info.format)}</span>`);
        parts.push(`<span class="tag">${esc(formatBytes(info.archive_size))}</span>`);
        if (info.solid) parts.push('<span class="tag tag-muted">solid</span>');
        if (info.encrypted) parts.push(`<span class="tag tag-lock">${state.archive.password ? "password set" : "encrypted"}</span>`);
        tags.innerHTML = parts.join("");
      } else {
        tags.innerHTML = "";
      }
    } else {
      tags.innerHTML = "";
    }
  }
  if (filter) {
    filter.hidden = !inArchive;
    if (inArchive && document.activeElement !== filter && filter.value !== state.archive.filter) {
      filter.value = state.archive.filter;
    }
  }
  if (pickBtn) pickBtn.hidden = inArchive;
  if (closeBtn) {
    closeBtn.hidden = !inArchive;
    closeBtn.disabled = busy;
  }
  if (upBtn) {
    upBtn.disabled = inArchive ? busy : busy || !state.browser.parent || state.browser.loading;
  }
}

function startPathEdit() {
  if (archive.archiveActive()) return;
  state.browser.editingPath = true;
  app.updateChrome();
  const input = $("#path-input");
  if (input) {
    input.focus();
    input.select();
  }
}

function cancelPathEdit() {
  if (!state.browser.editingPath) return;
  state.browser.editingPath = false;
  app.updateChrome();
}

function updateStatusbar() {
  const left = $("#status-left");
  const right = $("#status-right");
  if (!left || !right) return;
  const version = state.caps.version || "0.2.0";
  if (archive.archiveActive()) {
    const a = state.archive;
    if (a.status === "loading") {
      left.innerHTML = "Opening archive…";
      right.textContent = `Krat ${version}`;
      return;
    }
    if (a.status === "error" || !a.info) {
      left.innerHTML = "<strong>Archive not loaded</strong>";
      right.textContent = `Krat ${version}`;
      return;
    }
    const info = a.info;
    const dirs = info.entries.filter((entry) => entry.is_dir).length;
    const files = info.entries.filter((entry) => !entry.is_dir).length;
    const total = info.entries.filter((entry) => !entry.is_dir).length;
    const selected = selectedArchiveCount();
    const selectedText = selected ? ` · <strong>${selected}</strong> of ${total} selected` : "";
    left.innerHTML = `Total <strong>${dirs}</strong> folder${dirs === 1 ? "" : "s"} and <strong>${files}</strong> file${files === 1 ? "" : "s"}, <strong>${esc(formatBytes(info.total_size))}</strong> uncompressed${selectedText}`;
    const parts = [esc(info.format_label || FORMAT_LABEL[info.format] || info.format), `${esc(formatBytes(info.archive_size))} archive`];
    if (info.solid) parts.push("solid");
    if (info.encrypted) parts.push("encrypted");
    const unsupported = info.entries.filter((entry) => entry.supported === false).length;
    if (unsupported) parts.push(`${unsupported} unsupported`);
    if (a.failed.size) parts.push(`${a.failed.size} failed checks`);
    right.textContent = parts.join(" · ");
    return;
  }
  const b = state.browser;
  if (b.loading) {
    left.innerHTML = "Loading folder…";
    right.textContent = `Krat ${version} · local folder`;
    return;
  }
  if (b.error) {
    left.innerHTML = "<strong>Folder unavailable</strong>";
    right.textContent = `Krat ${version}`;
    return;
  }
  const dirs = b.entries.filter((entry) => entry.isDir).length;
  const files = b.entries.filter((entry) => !entry.isDir).length;
  const total = b.entries.reduce((sum, entry) => sum + (entry.isDir ? 0 : entry.size), 0);
  const selected = b.selected.size;
  const selectedText = selected ? ` · <strong>Selected</strong> ${selected} item${selected === 1 ? "" : "s"}` : "";
  left.innerHTML = `Total <strong>${dirs}</strong> folder${dirs === 1 ? "" : "s"} and <strong>${files}</strong> file${files === 1 ? "" : "s"}, <strong>${esc(formatBytes(total))}</strong>${selectedText}`;
  right.textContent = `Krat ${version} · local folder`;
}

function closeMenus() {
  state.openMenu = null;
  for (const popup of $$("[data-menu-popup]")) popup.hidden = true;
  for (const trigger of $$(".menu-trigger")) trigger.setAttribute("aria-expanded", "false");
}

function toggleMenu(name) {
  if (state.openMenu === name) {
    closeMenus();
    return;
  }
  closeMenus();
  state.openMenu = name;
  const popup = document.querySelector(`[data-menu-popup="${name}"]`);
  const trigger = document.querySelector(`[data-menu="${name}"]`);
  if (popup) popup.hidden = false;
  if (trigger) trigger.setAttribute("aria-expanded", "true");
}

app.closeMenus = closeMenus;

function showDropOverlay() {
  const el = $("#drop-overlay");
  if (el) el.hidden = false;
}

function hideDropOverlay() {
  const el = $("#drop-overlay");
  if (el) el.hidden = true;
}

async function handleDropPaths(paths) {
  hideDropOverlay();
  const list = (paths || []).filter(Boolean);
  if (!list.length) return;
  if (list.length === 1 && isArchiveName(list[0])) {
    await archive.openArchiveFromPath(list[0], { autoExtract: false });
    return;
  }
  const items = list.map((path) => ({ path, kind: inferKind(path) }));
  if (state.archive.path && state.archive.status === "loaded") {
    create.prefillUpdate({ items });
    return;
  }
  const prefPreset = state.prefs.defaultPreset;
  const preset = PRESETS[prefPreset] && !(prefPreset === "extreme" && !state.caps.zpaq) ? prefPreset : "balanced";
  create.prefillCreate({ items, preset });
}

async function handleNativeDrag(payload) {
  if (!payload) return;
  if (payload.phase === "over") showDropOverlay();
  else if (payload.phase === "drop") {
    hideDropOverlay();
    await handleDropPaths(payload.paths || []);
  } else if (payload.phase === "leave") hideDropOverlay();
}

function setupDomDropFallback() {
  if (IS_TAURI) return;
  let depth = 0;
  const hasFiles = (event) => {
    const types = event.dataTransfer && event.dataTransfer.types;
    return types && Array.from(types).includes("Files");
  };
  window.addEventListener("dragenter", (event) => {
    if (!hasFiles(event)) return;
    event.preventDefault();
    depth += 1;
    showDropOverlay();
  });
  window.addEventListener("dragover", (event) => {
    if (!hasFiles(event)) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = "copy";
  });
  window.addEventListener("dragleave", (event) => {
    if (!hasFiles(event)) return;
    depth = Math.max(0, depth - 1);
    if (depth === 0) hideDropOverlay();
  });
  window.addEventListener("drop", (event) => {
    if (!hasFiles(event)) return;
    event.preventDefault();
    depth = 0;
    const files = event.dataTransfer && event.dataTransfer.files ? Array.from(event.dataTransfer.files) : [];
    handleDropPaths(files.map((file) => `/Users/you/Desktop/${file.name}`));
  });
}

let aboutRestoreFocus = null;

function openAbout() {
  const modal = $("#about-modal");
  aboutRestoreFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  modal.hidden = false;
  state.aboutOpen = true;
  const version = $("#about-version");
  if (version) version.textContent = state.caps.version || "0.2.0";
  const installBtn = $("#about-install-finder");
  if (installBtn) {
    installBtn.hidden = state.caps.platform === "windows" || state.caps.platform === "linux";
  }
  const closeBtn = modal.querySelector('[data-action="about-close"]');
  if (closeBtn) setTimeout(() => closeBtn.focus(), 0);
}

function closeAbout() {
  const modal = $("#about-modal");
  if (!modal || modal.hidden) return;
  modal.hidden = true;
  state.aboutOpen = false;
  if (aboutRestoreFocus && document.contains(aboutRestoreFocus)) aboutRestoreFocus.focus();
  aboutRestoreFocus = null;
}

async function openCreateFromSelection() {
  if (archive.archiveActive()) {
    create.prefillUpdate({ items: [] });
    return;
  }
  const items = browser.selectedItems();
  const prefPreset = state.prefs.defaultPreset;
  const preset = PRESETS[prefPreset] && !(prefPreset === "extreme" && !state.caps.zpaq) ? prefPreset : "balanced";
  create.prefillCreate({ items, preset });
}

function openAnalyzeFromSelection() {
  if (archive.archiveActive()) return;
  let items = browser.selectedItems();
  if (!items.length && state.browser.path) items = [{ path: state.browser.path, kind: "folder" }];
  analyze.openAnalyzer(items);
}

async function openArchiveDialog() {
  const path = await pickArchive();
  if (path) await archive.openArchiveFromPath(path, { autoExtract: false });
}

async function upAction() {
  if (drawerBusy()) return;
  if (archive.archiveActive()) {
    archive.closeArchive();
    return;
  }
  if (state.browser.parent) await browser.browseTo(state.browser.parent);
}

function stopCurrentJob() {
  if (state.create.status === "running") create.cancelCreate();
  else if (state.extract.status === "running") archive.cancelExtract();
  else if (state.test.status === "running") archive.cancelTest();
  else if (state.analyze.status === "analyzing") analyze.cancelAnalyze();
}

async function installFinder() {
  try {
    const res = await installFinderActions();
    const message = res && res.message ? res.message : res && res.installed ? "Finder Quick Actions installed." : "Finder Quick Actions are not available on this platform.";
    showToast(message);
  } catch (err) {
    showToast(errorMessage(err));
  }
}

async function handleOpenRequest(request) {
  if (!request || !request.action) return;
  if (request.action === "compress") {
    const items = (request.paths || []).map((path) => ({ path, kind: inferKind(path) }));
    const preset = PRESETS[request.preset] && !(request.preset === "extreme" && !state.caps.zpaq) ? request.preset : "compatible";
    const destination = defaultDestination(items, PRESETS[preset].ext);
    create.prefillCreate({ items, preset, destination, autoStart: true });
    return;
  }
  if (request.action === "extract") {
    const paths = request.paths || [];
    if (!paths.length) return;
    archive.startExtractBatch(paths);
  }
  if (request.action === "installer") {
    await installer.handleOpenRequest(request);
  }
}

const ACTIONS = {
  ...browser.actions,
  ...analyze.actions,
  ...create.actions,
  ...archive.actions,
  ...prefs.actions,
  ...updater.actions,
  ...installer.actions,
  "installer-open-dialog": installer.actions["installer-open"],
  "open-updates": () => {
    if (state.aboutOpen) closeAbout();
    updater.openUpdates();
  },
  "tool-add": openCreateFromSelection,
  "archive-delete": () => archive.deleteSelectedEntries(),
  "archive-rename": () => archive.renameSelectedEntry(),
  "archive-convert": () => archive.convertCurrentArchive(),
  "open-recent": async (el) => {
    if (drawerBusy()) return;
    const path = el.dataset.path;
    if (!path) return;
    if (archive.archiveActive()) archive.closeArchive({ silent: true });
    await archive.openArchiveFromPath(path, { autoExtract: false });
  },
  "clear-recent": () => {
    state.recentArchives = [];
    renderRecentMenu();
    app.persistUiStateSoon();
    showToast("Recent archives cleared.");
  },
  "tool-analyze": openAnalyzeFromSelection,
  "tool-open": openArchiveDialog,
  "tool-up": upAction,
  "tool-extract": () => {
    if (archive.archiveActive()) {
      archive.openExtractDrawer(false);
    } else {
      const archives = browser.selectedArchivePaths();
      if (archives.length) archive.startExtractBatch(archives);
    }
  },
  "path-edit": () => startPathEdit(),
  "path-crumb": (el) => {
    const path = el.dataset.path;
    if (path) browser.browseTo(path).then(() => app.updateChrome());
  },
  "tool-test": () => {
    if (archive.archiveActive()) archive.openTestDrawer(true);
  },
  "stop-job": stopCurrentJob,
  "install-finder": installFinder,
  "reveal-current": () => {
    const path = archive.archiveActive() ? state.archive.path : state.browser.path;
    if (path) revealPath(path);
  },
  "about-open": openAbout,
  "about-close": closeAbout,
  "drawer-close": () => app.closeDrawer(),
  "modal-cancel": () => closeModal(null),
};

function bindEvents() {
  document.addEventListener("click", async (event) => {
    const target = event.target;
    if (!(target instanceof Element)) return;
    if (target === $("#modal-root")) {
      closeModal(null);
      return;
    }
    if (target === $("#about-modal")) {
      closeAbout();
      return;
    }
    if (target === $("#preview-modal")) {
      archive.closePreview();
      return;
    }
    if (target === $("#drawer-scrim")) {
      app.closeDrawer();
      return;
    }
    if (target === $("#installer-modal")) {
      if (state.installerRun.step !== "installing") installer.actions["installer-run-close"]();
      return;
    }
    const trigger = target.closest(".menu-trigger");
    if (trigger) {
      event.preventDefault();
      toggleMenu(trigger.dataset.menu);
      return;
    }
    const actionEl = target.closest("[data-action]");
    if (actionEl) {
      const action = actionEl.dataset.action;
      const handler = ACTIONS[action];
      if (!handler) return;
      event.preventDefault();
      if (actionEl.disabled) return;
      closeMenus();
      try {
        await handler(actionEl, event);
        app.updateChrome();
      } catch (err) {
        console.error("Krat action failed", err);
        showToast(errorMessage(err));
      }
      return;
    }
    if (state.openMenu) closeMenus();
    const browserRow = target.closest("[data-browser-row]");
    if (browserRow && !target.closest("input, button, a, label")) {
      browser.toggleSelection(browserRow.dataset.browserRow);
      return;
    }
    const archiveRow = target.closest("[data-archive-row]");
    if (archiveRow && !target.closest("input, button, a, label")) {
      archive.toggleSelection(archiveRow.dataset.archiveRow);
    }
  });

  document.addEventListener("dblclick", async (event) => {
    const target = event.target;
    if (!(target instanceof Element)) return;
    if (target.closest("input, button, a, label")) return;
    const browserRow = target.closest("[data-browser-row]");
    if (browserRow) {
      try {
        await browser.openEntry(browserRow.dataset.browserRow);
        app.updateChrome();
      } catch (err) {
        showToast(errorMessage(err));
      }
      return;
    }
    const archiveRow = target.closest("[data-archive-row]");
    if (archiveRow) {
      const entry =
        state.archive.info &&
        state.archive.info.entries.find((item) => item.path === archiveRow.dataset.archiveRow);
      if (entry && !entry.is_dir) archive.openPreview(entry.path);
    }
  });

  document.addEventListener("change", (event) => {
    const t = event.target;
    if (!(t instanceof HTMLElement)) return;
    if (t.matches("[data-browser-check]")) {
      browser.toggleSelection(t.dataset.browserCheck, t.checked);
      return;
    }
    if (t.matches("[data-archive-check]")) {
      archive.toggleSelection(t.dataset.archiveCheck, t.checked);
      return;
    }
    if (t.id === "browser-select-all") {
      browser.toggleSelectAll(t.checked);
      return;
    }
    if (t.id === "archive-select-all") {
      archive.toggleSelectAll(t.checked);
      return;
    }
    if (t.matches("[data-preset-radio]")) {
      const scope = t.dataset.presetRadio;
      if (scope === "create") create.selectPreset(t.value);
      else if (scope === "analyze") analyze.selectPreset(t.value);
      return;
    }
    if (t.id === "create-level") {
      create.selectLevel(Number(t.value));
      return;
    }
    if (t.id === "create-batch") {
      create.selectBatch(t.checked);
      return;
    }
    if (t.id === "extract-conflict") {
      archive.setConflict(t.value);
      return;
    }
    if (t.id === "extract-verify-first") {
      archive.setVerifyFirst(t.checked);
      return;
    }
    if (t.matches("[data-installer-field]")) {
      installer.onFieldChange(t);
      return;
    }
  });

  document.addEventListener("input", (event) => {
    const t = event.target;
    if (!(t instanceof HTMLElement)) return;
    if (t.id === "entry-filter") archive.setFilter(t.value);
    else if (t.id === "create-dest") create.setDestination(t.value);
    else if (t.id === "create-password") create.setPassword(t.value);
    else if (t.id === "extract-dest") archive.setExtractDest(t.value);
    else if (t.id === "extract-rename") archive.setRenameTo(t.value);
    else     if (t.id === "extract-password") archive.setExtractPassword(t.value);
    else if (t.id === "test-password") archive.setTestPassword(t.value);
    else if (t.matches("[data-installer-field]")) {
      installer.onFieldInput(t.dataset.installerField, t);
    }
  });

  document.addEventListener("focusout", (event) => {
    const t = event.target;
    if (t instanceof HTMLElement && t.id === "path-input" && state.browser.editingPath && !archive.archiveActive()) {
      state.browser.editingPath = false;
      app.updateChrome();
    }
  });

  document.addEventListener("keydown", async (event) => {
    const target = event.target;
    const modalOpen = !$("#modal-root").hidden;
    if (modalOpen) {
      if (event.key === "Escape") {
        event.preventDefault();
        closeModal(null);
        return;
      }
      trapModalFocus(event);
      return;
    }
    const installerModalOpen = !$("#installer-modal").hidden;
    if (installerModalOpen) {
      if (event.key === "Escape") {
        event.preventDefault();
        if (state.installerRun.step !== "installing") installer.actions["installer-run-close"]();
        return;
      }
      if (event.key === "Tab") {
        trapFocus(event, $("#installer-modal .modal"));
        return;
      }
    }
    if (state.preview.open) {
      if (event.key === "Escape") {
        event.preventDefault();
        archive.closePreview();
      } else if (event.key === "Tab") {
        trapFocus(event, $("#preview-modal .modal"));
      }
      return;
    }
    if (state.aboutOpen) {
      if (event.key === "Escape") {
        event.preventDefault();
        closeAbout();
        return;
      }
      if (event.key === "Tab") {
        trapFocus(event, $("#about-modal .modal"));
        return;
      }
    }
    if (event.key === "Escape") {
      if (state.openMenu) {
        closeMenus();
        return;
      }
      if (!$("#drop-overlay").hidden) {
        hideDropOverlay();
        return;
      }
      if (state.browser.editingPath) {
        cancelPathEdit();
        return;
      }
      if (state.drawer.type) {
        app.closeDrawer();
        return;
      }
    }

    const isInput =
      target instanceof HTMLElement &&
      (target.tagName === "INPUT" ||
        target.tagName === "TEXTAREA" ||
        target.tagName === "SELECT" ||
        target.isContentEditable);
    const mod = (event.metaKey || event.ctrlKey) && !event.altKey;

    if (mod) {
      const key = event.key.toLowerCase();
      if (key === ",") {
        event.preventDefault();
        if (!drawerBusy()) prefs.actions["open-preferences"]();
        return;
      }
      if (event.shiftKey && key === "o") {
        event.preventDefault();
        if (!drawerBusy() && archive.archiveActive() && state.archive.status === "loaded") {
          const handler = ACTIONS["open-selected-entry"];
          if (handler) await handler();
        }
        return;
      }
      if (key === "o") {
        event.preventDefault();
        if (!drawerBusy()) openArchiveDialog();
        return;
      }
      if (key === "l" || key === "f") {
        event.preventDefault();
        if (archive.archiveActive()) {
          const filter = $("#entry-filter");
          if (filter) {
            filter.focus();
            filter.select();
          }
        } else {
          startPathEdit();
        }
        return;
      }
      if (key === "a" && !isInput && !state.drawer.type) {
        event.preventDefault();
        if (archive.archiveActive()) archive.toggleSelectAll(true);
        else browser.toggleSelectAll(true);
        return;
      }
    }

    if (state.drawer.type && event.key === "Tab") {
      trapFocus(event, $("#drawer"));
      return;
    }

    if (target instanceof HTMLElement && target.id === "path-input" && !archive.archiveActive()) {
      if (event.key === "Enter") {
        event.preventDefault();
        const value = target.value.trim();
        state.browser.editingPath = false;
        if (value) browser.browseTo(value);
        else app.updateChrome();
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        cancelPathEdit();
        return;
      }
    }

    if ((event.key === "Delete" || event.key === "Backspace") && !isInput && !state.drawer.type) {
      event.preventDefault();
      if (archive.archiveActive()) archive.toggleSelectAll(false);
      else browser.toggleSelectAll(false);
      return;
    }

    const row =
      target instanceof Element
        ? target.closest("#list-content tbody tr[data-browser-row], #list-content tbody tr[data-archive-row]")
        : null;
    if (row) {
      if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
        event.preventDefault();
        const rows = Array.from(
          document.querySelectorAll("#list-content tbody tr[data-browser-row], #list-content tbody tr[data-archive-row]")
        );
        const index = rows.indexOf(row);
        if (index < 0 || !rows.length) return;
        let next = index;
        if (event.key === "ArrowDown") next = Math.min(rows.length - 1, index + 1);
        else if (event.key === "ArrowUp") next = Math.max(0, index - 1);
        else if (event.key === "Home") next = 0;
        else if (event.key === "End") next = rows.length - 1;
        if (rows[next] !== row) {
          row.setAttribute("tabindex", "-1");
          rows[next].setAttribute("tabindex", "0");
          rows[next].focus();
          rows[next].scrollIntoView({ block: "nearest" });
        }
        return;
      }
      if (event.key === " ") {
        event.preventDefault();
        if (row.dataset.archiveRow) archive.toggleSelection(row.dataset.archiveRow);
        else browser.toggleSelection(row.dataset.browserRow);
        return;
      }
      if (event.key === "Enter") {
        event.preventDefault();
        if (row.dataset.archiveRow) archive.openPreview(row.dataset.archiveRow);
        else browser.openEntry(row.dataset.browserRow).then(() => app.updateChrome());
        return;
      }
    }
  });

  const modalForm = $("#modal-form");
  if (modalForm) {
    modalForm.addEventListener("submit", (event) => {
      event.preventDefault();
      submitModal();
    });
  }
}

async function init() {
  bindEvents();
  if (!IS_TAURI) {
    const badge = $("#demo-badge");
    if (badge) badge.hidden = false;
  }
  try {
    state.caps = await invoke("get_capabilities");
  } catch (err) {
    console.warn("Krat: could not read capabilities", err);
  }
  const version = state.caps.version || "0.2.0";
  const versionEl = $("#nav-version");
  if (versionEl) versionEl.textContent = `v${version} · Rust${state.caps.zpaq ? " + libzpaq" : ""}`;
  const aboutVersion = $("#about-version");
  if (aboutVersion) aboutVersion.textContent = version;
  if (state.caps.platform === "windows" || state.caps.platform === "linux") {
    const hint = $("#toolbar-hint");
    if (hint) hint.textContent = "Analyze, compress and verify archives in one window";
    for (const el of document.querySelectorAll('[data-action="install-finder"]')) el.hidden = true;
  }
  await listen("krat://progress", (event) => {
    const payload = event && event.payload ? event.payload : event;
    onProgressEvent(payload);
  });
  await listen("krat://request", async () => {
    const request = await takePendingRequest();
    if (request) await handleOpenRequest(request);
  });
  let restoreFolder = null;
  try {
    const loaded = await loadUiState();
    if (loaded) {
      applyLoadedUiState(loaded);
      restoreFolder = state.lastFolder;
      // Do not auto-open macOS TCC-protected folders on launch; opening them
      // manually is fine and only asks once for a stable, signed app.
      if (isTccProtectedFolder(restoreFolder)) {
        restoreFolder = null;
      }
    }
  } catch (err) {
    console.warn("Krat: could not load saved UI state", err);
  }
  renderRecentMenu();
  await setupNativeDrop(handleNativeDrag);
  setupDomDropFallback();
  let resizeTimer = null;
  window.addEventListener("resize", () => {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => {
      state.ui.windowWidth = Math.round(window.innerWidth);
      state.ui.windowHeight = Math.round(window.innerHeight);
      app.persistUiStateSoon();
    }, 500);
  });
  window.addEventListener("beforeunload", () => {
    if (IS_TAURI) {
      try {
        saveUiState(uiStateSnapshot()).catch(() => {});
      } catch {
        /* ignore unload errors */
      }
    }
  });
  await browser.browseTo(restoreFolder || null);
  if (restoreFolder && state.browser.error) {
    await browser.browseTo(null);
  }
  if (finderSupported()) {
    try {
      state.finderStatus = await finderActionsStatus();
      if (state.prefs.finderActions && !state.finderStatus.installed) {
        await installFinderActions();
        state.finderStatus = await finderActionsStatus();
      }
    } catch (err) {
      console.warn("Krat: could not sync shell integration", err);
    }
  } else {
    state.finderStatus = {
      supported: false,
      installed: false,
      detail: "Finder Quick Actions and Explorer context menu registration are available on macOS and Windows only.",
    };
  }
  const request = await takePendingRequest();
  if (request) await handleOpenRequest(request);
  app.updateChrome();
  if (state.prefs.autoCheckUpdates) updater.autoCheckUpdates();
}

init().catch((err) => {
  console.error("Krat failed to start", err);
});
