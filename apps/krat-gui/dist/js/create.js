import {
  $,
  state,
  PRESETS,
  PRESET_ORDER,
  FORMAT_LABEL,
  CRYPTO_HINTS,
  esc,
  formatBytes,
  formatMs,
  basename,
  defaultDestination,
  errorMessage,
  isCancelledMessage,
  newJobId,
  uniqueItems,
} from "./util.js";
import { getResource, invoke, revealPath } from "./bridge.js";
import { emptyStateHtml, errorPanelHtml, resultStats, warningNotes } from "./ui.js";
import {
  cancelModeJob,
  maybeStopRamPolling,
  progressPanelHtml,
  startRamPolling,
  updateProgressUI,
} from "./progress.js";

function presetAvailable(id) {
  const preset = PRESETS[id];
  return Boolean(preset) && !(preset.format === "zpaq" && !state.caps.zpaq);
}

function createBlocker() {
  const s = state.create;
  if (!s.items.length) return "Add a file or folder to start.";
  if (!s.destination.trim()) return "Choose where to save the archive.";
  if (!presetAvailable(s.preset)) return "Extreme needs the zpaq Cargo feature.";
  return "";
}

function renderSources() {
  const host = $("#create-sources");
  if (!host) return;
  const busy = state.create.status === "running";
  if (!state.create.items.length) {
    host.innerHTML = `<p class="empty-sources">Nothing added yet. Pick files or a folder, or drop them here.</p>`;
    return;
  }
  host.innerHTML = state.create.items
    .map((item, index) => {
      const kind = item.kind === "folder" ? "Folder" : "File";
      return `<div class="source-row">
        <span class="source-kind">${esc(kind)}</span>
        <span class="source-path">${esc(item.path)}</span>
        <button class="icon-btn" type="button" data-action="create-remove" data-index="${index}" aria-label="Remove ${esc(basename(item.path))}"${busy ? " disabled" : ""}>×</button>
      </div>`;
    })
    .join("");
}

function renderPresets() {
  const host = $("#create-presets");
  if (!host) return;
  const s = state.create;
  const busy = s.status === "running";
  host.innerHTML = PRESET_ORDER.map((id) => {
    const p = PRESETS[id];
    const unavailable = p.format === "zpaq" && !state.caps.zpaq;
    const selected = s.preset === id;
    const disabled = unavailable || busy;
    const badge = unavailable ? "Not in this build" : `${FORMAT_LABEL[p.format]} archive`;
    return `<label class="preset-option${selected ? " selected" : ""}${unavailable ? " disabled" : ""}" data-preset-option="${id}">
      <input type="radio" name="create-preset" value="${id}" data-preset-radio="create"${selected ? " checked" : ""}${disabled ? " disabled" : ""}>
      <span class="radio-mark" aria-hidden="true"></span>
      <span class="preset-main">
        <span class="preset-name">${esc(p.label)}</span>
        <span class="preset-tagline">${esc(p.tagline)}</span>
        <span class="preset-ram-inline" data-preset-ram="${id}"></span>
      </span>
      <span class="preset-badge">${esc(badge)}</span>
    </label>`;
  }).join("");
  fillPresetRamInline();
}

async function fillPresetRamInline() {
  for (const id of PRESET_ORDER) {
    const p = PRESETS[id];
    const el = document.querySelector(`[data-preset-ram="${id}"]`);
    if (!el) continue;
    if (p.format === "zpaq" && !state.caps.zpaq) {
      el.textContent = "Needs the zpaq feature";
      continue;
    }
    try {
      const res = await getResource(p.format, p.defaultLevel);
      el.textContent = `Pack ${Math.round(res.compress_mb)} MB · unpack ${Math.round(res.extract_mb)} MB at default level`;
    } catch {
      el.textContent = "";
    }
  }
}

function sourceInputsDisabled(busy) {
  const ids = ["#create-dest", "#create-password", "#create-level"];
  for (const id of ids) {
    const el = $(id);
    if (el) el.disabled = busy;
  }
  const actionNames = ["create-add-files", "create-add-folder", "create-clear", "create-pick-dest", "create-remove"];
  for (const el of document.querySelectorAll("[data-action]")) {
    if (actionNames.includes(el.dataset.action)) el.disabled = busy;
  }
}

function syncForm() {
  const s = state.create;
  const p = PRESETS[s.preset] || PRESETS.balanced;
  const dest = $("#create-dest");
  if (dest && dest.value !== s.destination) dest.value = s.destination;
  const pw = $("#create-password");
  if (pw && pw.value !== s.password) pw.value = s.password;
  const levelSel = $("#create-level");
  if (levelSel) {
    const maxLevel = p.format === "zpaq" ? 5 : 9;
    if (levelSel.dataset.preset !== p.id || levelSel.options.length !== maxLevel + 1) {
      levelSel.innerHTML = Array.from(
        { length: maxLevel + 1 },
        (_, i) => `<option value="${i}">${i}${i === p.defaultLevel ? " (default)" : ""}</option>`
      ).join("");
      levelSel.dataset.preset = p.id;
    }
    if (Number(levelSel.value) !== s.level) levelSel.value = String(s.level);
  }
  sourceInputsDisabled(s.status === "running");
}

function updateHints() {
  const s = state.create;
  const p = PRESETS[s.preset] || PRESETS.balanced;
  const res = s.resource || { compress_mb: 0, extract_mb: 0 };
  let levelHint = "";
  if (p.format === "zip") levelHint = s.level === 0 ? "Stored (no compression)" : `Deflate level ${s.level}`;
  else if (p.format === "7z") levelHint = `LZMA2 level ${s.level}`;
  else if (p.format === "kgb") levelHint = `Memory preset -m${s.level}`;
  else levelHint = `Method level ${s.level}, 16 MiB blocks`;
  if (res && res.compress_mb > 0) {
    if (p.format === "kgb") levelHint += ` · ${Math.round(res.compress_mb)} MB each way`;
    else levelHint += ` · about ${Math.round(res.compress_mb)} MB pack RAM`;
  }
  const levelHintEl = $("#create-level-hint");
  if (levelHintEl) levelHintEl.textContent = levelHint;
  const cryptoEl = $("#create-crypto-hint");
  if (cryptoEl) cryptoEl.textContent = CRYPTO_HINTS[p.format] || "";
  const destHint = $("#create-dest-hint");
  if (destHint) {
    destHint.textContent = s.destUserEdited
      ? ""
      : s.destination
        ? "Suggested from your first source. Edit it or choose a location to change it."
        : "";
  }
}

function updateButton() {
  const s = state.create;
  const p = PRESETS[s.preset] || PRESETS.balanced;
  const start = $("#create-start");
  if (!start) return;
  const running = s.status === "running";
  const blocker = createBlocker();
  start.disabled = running || Boolean(blocker);
  start.textContent = running ? "Compressing…" : `Start ${FORMAT_LABEL[p.format]} compression`;
  const blockerEl = $("#create-blocker");
  if (blockerEl) blockerEl.textContent = running ? "" : blocker || "";
  const formCancel = $("#create-cancel");
  if (formCancel) formCancel.hidden = true;
}

function createSummaryHtml() {
  const s = state.create;
  const p = PRESETS[s.preset] || PRESETS.balanced;
  const res = s.resource || { compress_mb: 0, extract_mb: 0 };
  if (!s.items.length) {
    return emptyStateHtml({
      eyebrow: "{ Nothing queued }",
      title: "Add something to squeeze.",
      text: "Choose files or a folder on the left. Krat shows the real peak RAM for the selected level here before you start.",
      actions: [
        { action: "create-add-folder", label: "Add a folder", primary: true },
        { action: "create-add-files", label: "Add files" },
      ],
    });
  }
  const dest = s.destination || "No destination yet";
  return `<div class="result-panel">
    <p class="result-kicker">Ready to compress</p>
    <h2 class="idle-title">${esc(p.label)} <span class="idle-format">${esc(FORMAT_LABEL[p.format])}</span></h2>
    <p class="result-line">${esc(p.tagline)}</p>
    <div class="result-stats">
      <div class="result-stat"><strong>${Math.round(res.compress_mb)} MB</strong><span>peak pack RAM, forecast</span></div>
      <div class="result-stat"><strong>${Math.round(res.extract_mb)} MB</strong><span>peak unpack RAM, forecast</span></div>
      <div class="result-stat"><strong>${s.items.length}</strong><span>source${s.items.length === 1 ? "" : "s"}</span></div>
    </div>
    <p class="result-line result-dest" data-create-summary-dest>${esc(dest)}</p>
    <p class="field-hint">Cancel stops the job and removes any partial archive. Keep the unpack RAM above free if you plan to extract this archive later.</p>
  </div>`;
}

function createDoneHtml(report) {
  const ratio = Number(report.ratio) || 0;
  const bigger = ratio > 1.02;
  const line = bigger
    ? `Output size, share of the ${formatBytes(report.bytes_in)} input. The output is larger because this data did not compress.`
    : `Output size, share of the ${formatBytes(report.bytes_in)} input.`;
  return `<div class="result-panel">
    <p class="result-kicker">${esc(FORMAT_LABEL[report.format] || report.format)} archive written</p>
    <p class="result-big">${(ratio * 100).toFixed(1)}%</p>
    <p class="result-line">${esc(line)}</p>
    <p class="result-line result-dest">${esc(report.destination)}</p>
    ${resultStats([
      { value: `${formatBytes(report.bytes_in)} → ${formatBytes(report.bytes_out)}`, label: "input → output" },
      { value: `${report.files} files · ${report.dirs} folders`, label: "archived" },
      { value: formatMs(report.elapsed_ms), label: "elapsed" },
    ])}
    ${warningNotes(report.warnings)}
    <div class="result-actions">
      <button class="pill pill-primary" type="button" data-action="create-reveal">Reveal archive</button>
      <button class="pill" type="button" data-action="create-reset">Start another</button>
    </div>
  </div>`;
}

function renderJob() {
  const host = $("#create-job");
  if (!host) return;
  const s = state.create;
  if (s.status === "idle") {
    host.innerHTML = createSummaryHtml();
    return;
  }
  if (s.status === "running") {
    const p = PRESETS[s.preset] || PRESETS.balanced;
    const hint =
      p.format === "zpaq"
        ? "libzpaq's JIDAC engine runs in one pass. Progress and the RAM gauge update while it works."
        : null;
    host.innerHTML = progressPanelHtml({
      mode: "create",
      kicker: `Compressing · ${p.label}`,
      progress: s.lastProgress,
      cancelAction: "create-cancel",
      hint,
    });
    if (s.lastProgress) updateProgressUI("create", s.lastProgress);
    return;
  }
  if (s.status === "done" && s.report) {
    host.innerHTML = createDoneHtml(s.report);
    return;
  }
  if (s.status === "cancelled") {
    host.innerHTML = errorPanelHtml({
      label: "Cancelled",
      title: "Compression cancelled.",
      message: "Krat stopped the job and removed any partial archive. Your settings are still here.",
      actions: [{ action: "create-start", label: "Start again", primary: true }],
    });
    return;
  }
  if (s.status === "error") {
    host.innerHTML = errorPanelHtml({
      label: "Compression failed",
      title: "The archive was not written.",
      message: s.error || "Unknown error",
      actions: [
        { action: "create-start", label: "Try again", primary: true },
        { action: "create-reset", label: "Back to setup" },
      ],
    });
    return;
  }
}

export function render() {
  renderSources();
  renderPresets();
  syncForm();
  updateHints();
  updateButton();
  renderJob();
  refreshResource();
}

async function refreshResource() {
  const s = state.create;
  const p = PRESETS[s.preset] || PRESETS.balanced;
  const requestId = ++s.resourceRequest;
  let res = { compress_mb: 0, extract_mb: 0 };
  try {
    res = await getResource(p.format, s.level);
  } catch {
    /* keep zeros */
  }
  if (requestId !== s.resourceRequest) return;
  s.resource = res;
  if (state.view !== "create") return;
  updateHints();
  updateButton();
  renderJob();
}

export function prefillCreate({ items, preset }) {
  const s = state.create;
  cancelModeJob("create");
  s.items = items.slice();
  if (preset && presetAvailable(preset)) s.preset = preset;
  else if (!presetAvailable(s.preset)) s.preset = "balanced";
  s.level = PRESETS[s.preset].defaultLevel;
  s.destUserEdited = false;
  s.destination = defaultDestination(s.items, PRESETS[s.preset].ext);
  s.password = "";
  s.status = "idle";
  s.report = null;
  s.error = null;
  s.jobId = null;
  s.lastProgress = null;
  s.ramForecast = null;
  refreshResource();
}

export function selectPreset(id) {
  const s = state.create;
  const p = PRESETS[id];
  if (!p) return;
  if (p.format === "zpaq" && !state.caps.zpaq) return;
  if (s.status === "running") {
    renderPresets();
    return;
  }
  s.preset = id;
  s.level = p.defaultLevel;
  if (!s.destUserEdited) s.destination = defaultDestination(s.items, p.ext);
  if (["done", "error", "cancelled"].includes(s.status)) {
    s.status = "idle";
    s.report = null;
    s.error = null;
  }
  render();
  refreshResource();
}

export function selectLevel(level) {
  const s = state.create;
  const max = (PRESETS[s.preset] || PRESETS.balanced).format === "zpaq" ? 5 : 9;
  s.level = Math.max(0, Math.min(max, Number(level) || 0));
  if (["done", "error", "cancelled"].includes(s.status)) {
    s.status = "idle";
    s.report = null;
    s.error = null;
  }
  updateHints();
  updateButton();
  renderJob();
  refreshResource();
}

export function setDestination(value) {
  state.create.destination = value;
  state.create.destUserEdited = true;
  const destEl = document.querySelector("[data-create-summary-dest]");
  if (destEl) destEl.textContent = value || "No destination yet";
  updateButton();
}

async function addItems(incoming) {
  const s = state.create;
  if (s.status === "running") return;
  s.items = uniqueItems(s.items, incoming);
  if (!s.destUserEdited) s.destination = defaultDestination(s.items, PRESETS[s.preset].ext);
  if (["done", "error", "cancelled"].includes(s.status)) {
    s.status = "idle";
    s.report = null;
    s.error = null;
  }
  render();
}

export async function startCreate() {
  if (state.create.status === "running") return;
  const blocker = createBlocker();
  if (blocker) return;
  cancelModeJob("create");
  const s = state.create;
  const jobId = newJobId("create");
  s.status = "running";
  s.error = null;
  s.report = null;
  s.jobId = jobId;
  s.lastProgress = null;
  s.ramForecast = s.resource && s.resource.compress_mb ? s.resource.compress_mb : null;
  state.jobModes.set(jobId, "create");
  startRamPolling();
  if (state.view === "create") render();
  try {
    const request = {
      sources: s.items.map((item) => item.path),
      destination: s.destination.trim(),
      preset: s.preset,
      level: s.level,
      password: s.password || null,
    };
    const report = await invoke("create_archive_cmd", { request, jobId });
    if (s.jobId !== jobId) return;
    s.report = report;
    s.status = "done";
    if (report.destination && report.destination !== s.destination) {
      s.destination = report.destination;
    }
  } catch (err) {
    if (s.jobId !== jobId) return;
    const msg = errorMessage(err);
    if (isCancelledMessage(msg)) {
      s.status = "cancelled";
      s.error = null;
    } else {
      s.status = "error";
      s.error = msg;
    }
  } finally {
    if (s.jobId === jobId) {
      s.jobId = null;
      state.jobModes.delete(jobId);
      maybeStopRamPolling();
    }
    if (state.view === "create") render();
  }
}

export async function addItemsFromDrop(items) {
  await addItems(items);
}

export function cancelCreate() {
  const s = state.create;
  if (s.status !== "running") return;
  cancelModeJob("create");
  s.status = "cancelled";
  s.error = null;
  if (state.view === "create") render();
}

export const actions = {
  "create-add-files": async () => {
    const paths = await invoke("pick_files");
    if (paths && paths.length) await addItems(paths.map((path) => ({ path, kind: "file" })));
  },
  "create-add-folder": async () => {
    const path = await invoke("pick_folder");
    if (path) await addItems([{ path, kind: "folder" }]);
  },
  "create-clear": () => {
    const s = state.create;
    if (s.status === "running") return;
    s.items = [];
    if (!s.destUserEdited) s.destination = "";
    if (["done", "error", "cancelled"].includes(s.status)) {
      s.status = "idle";
      s.report = null;
      s.error = null;
    }
    render();
  },
  "create-remove": (el) => {
    const s = state.create;
    if (s.status === "running") return;
    const index = Number(el.dataset.index);
    if (Number.isInteger(index) && index >= 0) s.items.splice(index, 1);
    if (!s.destUserEdited) s.destination = defaultDestination(s.items, PRESETS[s.preset].ext);
    if (["done", "error", "cancelled"].includes(s.status)) {
      s.status = "idle";
      s.report = null;
      s.error = null;
    }
    render();
  },
  "create-pick-dest": async () => {
    const s = state.create;
    if (s.status === "running") return;
    const p = PRESETS[s.preset] || PRESETS.balanced;
    const suggestion = s.destination || defaultDestination(s.items, p.ext);
    const defaultName = suggestion ? basename(suggestion) : `archive.${p.ext}`;
    const path = await invoke("pick_save", { defaultName, extension: p.ext });
    if (path) {
      s.destination = path;
      s.destUserEdited = true;
      if (["done", "error", "cancelled"].includes(s.status)) {
        s.status = "idle";
        s.report = null;
        s.error = null;
      }
      render();
    }
  },
  "create-start": () => startCreate(),
  "create-cancel": () => cancelCreate(),
  "create-reveal": () => {
    const dest = state.create.report && state.create.report.destination;
    if (dest) revealPath(dest);
  },
  "create-reset": () => {
    const s = state.create;
    if (s.status === "running") return;
    s.status = "idle";
    s.report = null;
    s.error = null;
    render();
    refreshResource();
  },
};
