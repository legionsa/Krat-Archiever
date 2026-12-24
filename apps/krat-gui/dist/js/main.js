import {
  $,
  $$,
  state,
  PRESETS,
  IS_TAURI,
  esc,
  errorMessage,
  showToast,
  inferKind,
  isArchiveName,
  nav,
} from "./util.js";
import { invoke, listen, setupNativeDrop } from "./bridge.js";
import { onProgressEvent, cancelModeJob } from "./progress.js";
import { closeModal, submitModal, trapModalFocus } from "./modal.js";
import * as analyze from "./analyze.js";
import * as create from "./create.js";
import * as open from "./open.js";
import * as test from "./test.js";

function setView(view) {
  if (!["home", "analyze", "create", "open", "test"].includes(view)) view = "home";
  state.view = view;
  for (const panel of $$("[data-view-panel]")) {
    panel.hidden = panel.dataset.viewPanel !== view;
  }
  for (const link of $$(".nav-link")) {
    const active = link.dataset.view === view;
    link.classList.toggle("active", active);
    if (active) link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }
  try {
    history.replaceState(null, "", view === "home" ? "#home" : `#${view}`);
  } catch {
    /* file previews may reject history updates */
  }
  if (view === "analyze") analyze.render();
  else if (view === "create") create.render();
  else if (view === "open") open.render();
  else if (view === "test") test.render();
  window.scrollTo({ top: 0, behavior: "auto" });
}

function showDropOverlay() {
  const el = $("#drop-overlay");
  if (el) el.hidden = false;
}

function hideDropOverlay() {
  const el = $("#drop-overlay");
  if (el) el.hidden = true;
}

let nativeOver = false;

async function handleNativeDrag(payload) {
  if (!payload) return;
  if (payload.phase === "over") {
    nativeOver = true;
    showDropOverlay();
  } else if (payload.phase === "drop") {
    nativeOver = false;
    hideDropOverlay();
    await handleDropPaths(payload.paths || []);
  } else if (payload.phase === "leave") {
    nativeOver = false;
    hideDropOverlay();
  }
}

async function handleDropPaths(paths) {
  hideDropOverlay();
  const list = (paths || []).filter(Boolean);
  if (!list.length) return;
  if (state.view === "open") {
    if (list.length !== 1) {
      showToast("Drop one archive at a time to open it.");
      return;
    }
    await open.openArchiveFromPath(list[0]);
    return;
  }
  if (state.view === "test") {
    if (list.length !== 1) {
      showToast("Drop one archive at a time to verify it.");
      return;
    }
    cancelModeJob("test");
    const s = state.test;
    s.path = list[0];
    s.password = "";
    s.info = null;
    s.infoError = null;
    s.status = "idle";
    s.error = null;
    s.report = null;
    s.lastProgress = null;
    s.ramForecast = null;
    test.render();
    await test.probeInfo();
    return;
  }
  const items = list.map((path) => ({ path, kind: inferKind(path) }));
  if (state.view === "create") {
    await create.addItemsFromDrop(items);
    return;
  }
  if (state.view === "analyze") {
    await analyze.addItems(items);
    return;
  }
  if (list.length === 1 && isArchiveName(list[0])) {
    await open.openArchiveFromPath(list[0]);
    return;
  }
  state.analyze.items = [];
  setView("analyze");
  await analyze.addItems(items);
}

async function heroAnalyze() {
  const paths = await invoke("pick_files");
  if (paths && paths.length) {
    state.analyze.items = paths.map((path) => ({ path, kind: "file" }));
    setView("analyze");
    await analyze.run();
  }
}

async function heroOpen() {
  const path = await invoke("pick_archive");
  if (path) await open.openArchiveFromPath(path);
  else setView("open");
}

const ACTIONS = {
  "go-home": () => setView("home"),
  "go-view": (el) => setView(el.dataset.view),
  "hero-analyze": heroAnalyze,
  "hero-open": heroOpen,
  "modal-cancel": () => closeModal(null),
  ...analyze.actions,
  ...create.actions,
  ...open.actions,
  ...test.actions,
};

function bindEvents() {
  document.addEventListener("click", async (event) => {
    if (event.target === $("#modal-root")) {
      closeModal(null);
      return;
    }
    const actionEl = event.target.closest ? event.target.closest("[data-action]") : null;
    if (actionEl) {
      const action = actionEl.dataset.action;
      const handler = ACTIONS[action];
      if (handler) {
        event.preventDefault();
        if (actionEl.disabled) return;
        try {
          await handler(actionEl, event);
        } catch (err) {
          console.error("Krat action failed", err);
          showToast(errorMessage(err));
        }
      }
      return;
    }
    const row = event.target.closest ? event.target.closest("[data-entry-row]") : null;
    if (row && !event.target.closest("input, button, a, label, select, textarea")) {
      open.toggleEntryFromRow(row.dataset.entryRow);
    }
  });

  document.addEventListener("change", (event) => {
    const t = event.target;
    if (!(t instanceof HTMLElement)) return;
    if (t.matches("[data-entry-check]")) {
      open.toggleEntryFromCheckbox(t.dataset.entryCheck, t.checked);
      return;
    }
    if (t.matches("[data-preset-radio]")) {
      const scope = t.dataset.presetRadio;
      if (scope === "analyze") analyze.selectPreset(t.value);
      else if (scope === "create") create.selectPreset(t.value);
      return;
    }
    if (t.id === "create-level") {
      create.selectLevel(Number(t.value));
      return;
    }
    if (t.id === "test-path") {
      test.onTestPathChange();
    }
  });

  document.addEventListener("input", (event) => {
    const t = event.target;
    if (!(t instanceof HTMLElement)) return;
    if (t.id === "create-dest") create.setDestination(t.value);
    else if (t.id === "create-password") state.create.password = t.value;
    else if (t.id === "open-filter") open.setFilter(t.value);
    else if (t.id === "open-dest") open.setDestination(t.value);
    else if (t.id === "test-path") test.setTestPath(t.value);
    else if (t.id === "test-password") test.setTestPassword(t.value);
  });

  const modalForm = $("#modal-form");
  if (modalForm) {
    modalForm.addEventListener("submit", (event) => {
      event.preventDefault();
      submitModal();
    });
  }

  document.addEventListener("keydown", (event) => {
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
    if (event.key === "Escape" && !$("#drop-overlay").hidden) {
      hideDropOverlay();
    }
  });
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
    const paths = files.map((file) => `/Users/you/drop/${file.name}`);
    handleDropPaths(paths);
  });
}

async function init() {
  nav.go = (view) => setView(view);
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
  const versionEl = $("#nav-version");
  if (versionEl) {
    versionEl.textContent = `v${state.caps.version || "0.1.0"} · Rust${state.caps.zpaq ? " + libzpaq" : ""}`;
  }
  if (!state.caps.zpaq && state.create.preset === "extreme") {
    state.create.preset = "balanced";
    state.create.level = PRESETS.balanced.defaultLevel;
  }
  await listen("krat://progress", (event) => {
    const payload = event && event.payload ? event.payload : event;
    onProgressEvent(payload);
  });
  await setupNativeDrop(handleNativeDrag);
  setupDomDropFallback();
  const hashView = location.hash.replace("#", "");
  const initial = ["analyze", "create", "open", "test"].includes(hashView) ? hashView : "home";
  setView(initial);
}

init().catch((err) => {
  console.error("Krat failed to start", err);
});
