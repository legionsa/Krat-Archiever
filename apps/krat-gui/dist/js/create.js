import {
  $,
  state,
  app,
  PRESETS,
  PRESET_ORDER,
  FORMAT_LABEL,
  FORMAT_PRESET,
  CRYPTO_HINTS,
  esc,
  formatBytes,
  formatMs,
  basename,
  dirname,
  defaultDestination,
  errorMessage,
  isCancelledMessage,
  newJobId,
  uniqueItems,
} from "./util.js";
import { getResource, invoke, pickFiles, pickFolder, pickSave, revealPath } from "./bridge.js";
import { emptyStateHtml, errorPanelHtml, resultStats, warningNotes } from "./ui.js";
import {
  cancelModeJob,
  maybeStopRamPolling,
  progressPanelHtml,
  startRamPolling,
  updateProgressUI,
} from "./progress.js";

let analysisTimer = null;

function presetAvailable(id) {
  const preset = PRESETS[id];
  if (!preset) return false;
  if (preset.format === "zpaq" && !state.caps.zpaq) return false;
  if (preset.format === "rar" && !state.caps.rarCreator) return false;
  return true;
}

function blocker() {
  const s = state.create;
  if (s.mode === "update") {
    if (!s.items.length) return "Add a file or folder to update the archive.";
    if (!presetAvailable(s.preset)) return "This archive format is not available in this build.";
    return "";
  }
  if (!s.items.length) return "Add a file or folder to start.";
  if (!presetAvailable(s.preset)) {
    if (s.preset === "rar") return "RAR creation needs WinRAR/RAR CLI installed (not bundled), or set KRAT_RAR_BIN.";
    return "Extreme needs the zpaq Cargo feature.";
  }
  if (s.preset === "rar" && s.password && s.password.trim()) {
    return "Password-protected RAR creation is not supported; use ZIP, 7z, KGB or ZPAQ.";
  }
  if (!(s.batch && s.items.length > 1) && (!s.destination || !s.destination.trim())) {
    return "Choose where to save the archive.";
  }
  return "";
}

export function isBusy() {
  return state.create.status === "running" || (state.create.status === "batch" && state.createBatch.running);
}

function emptyBatch() {
  return { tasks: [], index: -1, running: false, finished: false, cancelled: false, preset: "balanced", level: 6, password: "", resource: { compress_mb: 0, extract_mb: 0 } };
}

export async function refreshResource() {
  const s = state.create;
  const preset = PRESETS[s.preset] || PRESETS.balanced;
  const requestId = ++s.resourceRequest;
  let res = { compress_mb: 0, extract_mb: 0 };
  try {
    res = await getResource(preset.format, s.level);
  } catch {
    /* keep zeros */
  }
  if (requestId !== s.resourceRequest) return;
  s.resource = res;
  if (state.drawer.type === "create" && s.status === "idle") {
    updateIdleDom();
  }
}

function estimateFor(id) {
  const report = state.create.analysis;
  if (!report || !Array.isArray(report.estimates)) return null;
  return report.estimates.find((est) => est.preset === id) || null;
}

function estimateLabel(id) {
  const s = state.create;
  if (s.mode === "update") return "";
  const est = estimateFor(id);
  if (!est) {
    if (s.analysisLoading && s.items.length && id !== "legacy-kgb" && !(PRESETS[id] && PRESETS[id].format === "zpaq" && !state.caps.zpaq)) {
      return "estimating…";
    }
    return "";
  }
  const total = Number(s.analysis.total_bytes) || 0;
  const pct = total > 0 ? ` · ${Math.round((Number(est.estimated_bytes) / total) * 100)}%` : "";
  return `≈ ${formatBytes(Number(est.estimated_bytes) || 0)}${pct}`;
}

function presetRowHtml(id) {
  const p = PRESETS[id];
  const s = state.create;
  const unavailable = !presetAvailable(id);
  const selected = s.preset === id;
  const badge = unavailable
    ? p.format === "rar"
      ? "Needs rar CLI"
      : "Not in this build"
    : `${FORMAT_LABEL[p.format]} archive`;
  const estimate = estimateLabel(id);
  return `<label class="preset-option${selected ? " selected" : ""}${unavailable ? " disabled" : ""}" data-preset-option="${id}">
    <input type="radio" name="create-preset" value="${id}" data-preset-radio="create"${selected ? " checked" : ""}${unavailable ? " disabled" : ""}>
    <span class="radio-mark" aria-hidden="true"></span>
    <span class="preset-main">
      <span class="preset-name">${esc(p.label)}</span>
      <span class="preset-tagline">${esc(p.tagline)}</span>
    </span>
    <span class="preset-side">
      <span class="preset-estimate" data-preset-estimate="${id}">${esc(estimate)}</span>
      <span class="preset-badge">${esc(badge)}</span>
    </span>
  </label>`;
}

function rarRowHtml() {
  if (state.caps.rarCreator) return presetRowHtml("rar");
  const p = PRESETS.rar;
  return `<label class="preset-option disabled" data-preset-option="rar" title="Install WinRAR/RAR CLI or set KRAT_RAR_BIN to enable RAR creation. RAR extraction is always built in.">
    <input type="radio" name="create-preset" value="rar" data-preset-radio="create" disabled>
    <span class="radio-mark radio-mark-lock" aria-hidden="true">R</span>
    <span class="preset-main">
      <span class="preset-name">${esc(p.label)} <span class="preset-readonly-tag">Needs rar CLI</span></span>
      <span class="preset-tagline">RAR extraction is always built in (independent rarchive decoder); RAR creation requires an installed WinRAR/RAR command-line tool and is not bundled. No passwords.</span>
    </span>
    <span class="preset-side"><span class="preset-badge">External tool</span></span>
  </label>`;
}

async function refreshAnalysis() {
  const s = state.create;
  const requestId = ++s.analysisRequest;
  clearTimeout(analysisTimer);
  if (s.mode === "update" || !s.items.length) {
    s.analysis = null;
    s.analysisLoading = false;
    if (state.drawer.type === "create" && s.status === "idle") updateIdleDom();
    return;
  }
  s.analysisLoading = true;
  if (state.drawer.type === "create" && s.status === "idle") updateIdleDom();
  analysisTimer = setTimeout(async () => {
    try {
      const report = await invoke("analyze_paths_cmd", {
        paths: s.items.map((item) => item.path),
        jobId: newJobId("estimate"),
      });
      if (requestId !== s.analysisRequest) return;
      s.analysis = report;
      s.analysisLoading = false;
    } catch {
      if (requestId !== s.analysisRequest) return;
      s.analysis = null;
      s.analysisLoading = false;
    }
    if (state.drawer.type === "create" && s.status === "idle") updateIdleDom();
  }, 280);
}

function formHtml() {
  const s = state.create;
  const update = s.mode === "update";
  const info = s.updateInfo || state.archive.info || null;
  const formatTag = info ? info.format_label || FORMAT_LABEL[info.format] || info.format : FORMAT_LABEL[(PRESETS[s.preset] || PRESETS.balanced).format];
  const archiveBlock = update
    ? `<div class="field-block">
        <span class="field-label">Archive</span>
        <div class="result-line result-dest">${esc(s.archivePath)}</div>
        <div class="entry-flags"><span class="tag">${esc(formatTag)}</span>${info && info.encrypted ? '<span class="tag tag-lock">encrypted</span>' : ""}<span class="tag tag-muted">existing entries are kept</span></div>
        <p class="field-hint">New entries replace existing entries with the same path. Everything else in the archive is preserved. Krat writes the updated archive atomically, so a failed update leaves the original untouched.</p>
      </div>`
    : "";
  const presetBlock = update
    ? `<div class="field-block">
        <span class="field-label">Preset</span>
        <p class="field-hint update-preset-hint"><strong>${esc((PRESETS[s.preset] || PRESETS.balanced).label)}</strong> · ${esc((PRESETS[s.preset] || PRESETS.balanced).tagline)} — the archive format stays ${esc(FORMAT_LABEL[(PRESETS[s.preset] || PRESETS.balanced).format])}.</p>
      </div>`
    : `<fieldset class="preset-fieldset">
      <legend class="field-label">Preset</legend>
      <div class="preset-list">${PRESET_ORDER.map(presetRowHtml).join("")}${rarRowHtml()}</div>
    </fieldset>`;
  const destBlock = update
    ? ""
    : `<div class="field-block" id="create-dest-block">
      <label class="field-label" for="create-dest">Save archive to</label>
      <div class="input-row">
        <input id="create-dest" class="text-input" type="text" spellcheck="false" autocomplete="off" placeholder="Choose a destination" value="${esc(s.destination)}">
        <button class="pill pill-sm" type="button" data-action="create-pick-dest">Choose location</button>
      </div>
      <p class="field-hint" id="create-dest-hint"></p>
    </div>`;
  const batchRow = !update && s.items.length > 1
    ? `<label class="check-row"><input type="checkbox" id="create-batch"${s.batch ? " checked" : ""}> Create one archive per source</label>
      <p class="field-hint batch-hint"${s.batch ? "" : " hidden"}>Each source is saved next to itself as &lt;name&gt;.${esc((PRESETS[s.preset] || PRESETS.balanced).ext)}. Existing archives with that name are overwritten.</p>`
    : "";
  return `<div class="field-block">
      <div class="panel-head">
        <span class="field-label">${update ? "New or replacement entries" : "Sources"}</span>
        <div class="panel-actions">
          <button class="pill pill-sm" type="button" data-action="create-add-files">Add files</button>
          <button class="pill pill-sm" type="button" data-action="create-add-folder">Add folder</button>
          <button class="text-btn" type="button" data-action="create-clear">Clear</button>
        </div>
      </div>
      <div id="create-sources">${sourcesHtml()}</div>
      ${batchRow}
    </div>
    <hr class="hairline">
    ${archiveBlock}
    ${presetBlock}
    ${destBlock}
    <div class="field-row">
      <div class="field-block">
        <label class="field-label" for="create-level">Level</label>
        <select id="create-level" class="select-input"></select>
        <p class="field-hint" id="create-level-hint"></p>
      </div>
      <div class="field-block">
        <label class="field-label" for="create-password">${update ? "Archive password" : "Password"} <span class="field-hint-inline">optional</span></label>
        <input id="create-password" class="text-input" type="password" autocomplete="new-password" placeholder="${update ? "Required if the archive is encrypted" : "Leave empty for no encryption"}" value="${esc(s.password)}">
      </div>
    </div>
    <p class="field-hint" id="create-crypto-hint"></p>
    <div class="summary-line" data-create-summary></div>
    <div class="form-actions">
      <button class="pill pill-primary" type="button" id="create-start" data-action="create-start">${update ? "Add to archive" : "Start compression"}</button>
      <span class="field-hint" id="create-blocker"></span>
    </div>`;
}

function sourcesHtml() {
  const s = state.create;
  if (!s.items.length) {
    return `<p class="empty-sources">Nothing added yet. Add files or a folder.</p>`;
  }
  return `<div class="sources-list">${s.items
    .map((item, index) => {
      const kind = item.kind === "folder" ? "Folder" : "File";
      return `<div class="source-row">
        <span class="source-kind">${esc(kind)}</span>
        <span class="source-path">${esc(item.path)}</span>
        <button class="icon-btn" type="button" data-action="create-remove" data-index="${index}" aria-label="Remove ${esc(basename(item.path))}">×</button>
      </div>`;
    })
    .join("")}</div>`;
}

function updateIdleDom() {
  const s = state.create;
  const p = PRESETS[s.preset] || PRESETS.balanced;
  const res = s.resource || { compress_mb: 0, extract_mb: 0 };
  const dest = $("#create-dest");
  if (dest && dest.value !== s.destination) dest.value = s.destination;
  const pw = $("#create-password");
  if (pw && pw.value !== s.password) pw.value = s.password;
  const levelSel = $("#create-level");
  if (levelSel) {
    const maxLevel = p.format === "zpaq" || p.format === "rar" ? 5 : 9;
    const clampedLevel = Math.min(Number(s.level) || p.defaultLevel, maxLevel);
    if (Number(s.level) !== clampedLevel) s.level = clampedLevel;
    if (levelSel.dataset.preset !== p.id || levelSel.options.length !== maxLevel + 1) {
      const rarLabels = ["Store (m0)", "Fastest (m1)", "Fast (m2)", "Normal (m3)", "Good (m4)", "Best (m5)"];
      const standardLabels = [
        "Store (0)", "Fastest (1)", "Very fast (2)", "Fast (3)", "Normal (4)",
        "Normal+ (5)", "Good (6)", "Better (7)", "Best (8)", "Maximum (9)",
      ];
      const zpaqLabels = ["ZPAQ 0", "ZPAQ 1", "ZPAQ 2", "ZPAQ 3", "ZPAQ 4", "ZPAQ 5"];
      const labels = p.format === "rar" ? rarLabels : p.format === "zpaq" ? zpaqLabels : standardLabels;
      levelSel.innerHTML = Array.from(
        { length: maxLevel + 1 },
        (_, i) => `<option value="${i}">${esc(labels[i] || `Level ${i}`)}${i === p.defaultLevel ? " (default)" : ""}</option>`
      ).join("");
      levelSel.dataset.preset = p.id;
    }
    if (Number(levelSel.value) !== s.level) levelSel.value = String(s.level);
  }
  for (const label of document.querySelectorAll("[data-preset-option]")) {
    const id = label.dataset.presetOption;
    const input = label.querySelector("input");
    const selected = id === s.preset;
    label.classList.toggle("selected", selected);
    if (input) input.checked = selected;
    const estimateEl = label.querySelector(`[data-preset-estimate="${id}"]`);
    if (estimateEl) estimateEl.textContent = estimateLabel(id);
  }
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
  const batchCheck = $("#create-batch");
  if (batchCheck) batchCheck.checked = s.batch;
  const update = s.mode === "update";
  const destBlock = $("#create-dest-block");
  if (destBlock) destBlock.hidden = update || (s.batch && s.items.length > 1);
  const batchHint = document.querySelector("[data-batch-hint]");
  if (batchHint) {
    batchHint.hidden = !(s.batch && s.items.length > 1);
    batchHint.textContent = `Each source is saved next to itself as <name>.${p.ext}. Existing archives with that name are overwritten.`;
  }
  const summary = document.querySelector("[data-create-summary]");
  if (summary) {
    if (update) {
      summary.innerHTML = `<span><strong>${s.items.length}</strong> new or replacement source${s.items.length === 1 ? "" : "s"}</span><span><strong>${Math.round(res.compress_mb)} MB</strong> peak pack RAM</span><span><strong>${p.label}</strong> · ${FORMAT_LABEL[p.format]}</span>`;
    } else if (s.batch && s.items.length > 1) {
      summary.innerHTML = `<span><strong>${s.items.length}</strong> separate ${FORMAT_LABEL[p.format]} archives</span><span><strong>${Math.round(res.compress_mb)} MB</strong> peak pack RAM</span><span><strong>${Math.round(res.extract_mb)} MB</strong> peak unpack RAM</span>`;
    } else {
      const selectedEst = estimateFor(s.preset);
      const estimateSpan = selectedEst && !s.batch
        ? `<span><strong>≈ ${formatBytes(Number(selectedEst.estimated_bytes) || 0)}</strong> estimated output (${((Number(selectedEst.estimated_ratio) || 0) * 100).toFixed(1)}%)</span>`
        : "";
      summary.innerHTML = `${estimateSpan}<span><strong>${Math.round(res.compress_mb)} MB</strong> peak pack RAM</span><span><strong>${Math.round(res.extract_mb)} MB</strong> peak unpack RAM</span><span><strong>${s.items.length}</strong> source${s.items.length === 1 ? "" : "s"}</span>`;
    }
  }
  const start = $("#create-start");
  const block = blocker();
  if (start) {
    start.disabled = Boolean(block);
    if (update) start.textContent = s.items.length ? `Add ${s.items.length} item${s.items.length === 1 ? "" : "s"} to archive` : "Add to archive";
    else start.textContent = s.batch && s.items.length > 1 ? `Create ${s.items.length} ${FORMAT_LABEL[p.format]} archives` : `Start ${FORMAT_LABEL[p.format]} compression`;
  }
  const blockerEl = $("#create-blocker");
  if (blockerEl) blockerEl.textContent = block || "";
}

function resultHtml(report) {
  const ratio = Number(report.ratio) || 0;
  const bigger = ratio > 1.02;
  const updateMode = state.create.mode === "update";
  const line = updateMode
    ? `New and replacement entries written into ${report.destination}. Existing entries not listed in this update were kept.`
    : bigger
      ? `Output size, share of the ${formatBytes(report.bytes_in)} input. The output is larger because this data did not compress.`
      : `Output size, share of the ${formatBytes(report.bytes_in)} input.`;
  return `<div class="result-panel">
    <p class="result-kicker">${esc(FORMAT_LABEL[report.format] || report.format)} archive ${updateMode ? "updated" : "written"}</p>
    <p class="result-big">${(ratio * 100).toFixed(1)}%</p>
    <p class="result-line">${esc(line)}</p>
    <p class="result-line result-dest">${esc(report.destination)}</p>
    ${resultStats([
      { value: `${formatBytes(report.bytes_in)} → ${formatBytes(report.bytes_out)}`, label: "input → output" },
      { value: `${report.files} files · ${report.dirs} folders`, label: updateMode ? "added or replaced" : "archived" },
      { value: formatMs(report.elapsed_ms), label: "elapsed" },
    ])}
    ${warningNotes(report.warnings)}
    <div class="result-actions">
      <button class="pill pill-primary" type="button" data-action="create-reveal">Reveal archive</button>
      ${updateMode ? '<button class="pill" type="button" data-action="create-reset">Add more</button>' : ""}
      <button class="pill" type="button" data-action="create-done">Done</button>
    </div>
  </div>`;
}

export function renderDrawer() {
  if (state.drawer.type !== "create") return;
  const s = state.create;
  const updateMode = s.mode === "update";
  app.updateDrawerHeader({
    eyebrow: updateMode ? "{ Update }" : "{ Add }",
    title: updateMode ? "Add to archive" : "Compress files",
  });
  const host = $("#drawer-body");
  if (!host) return;
  if (s.status === "idle") {
    host.innerHTML = formHtml();
    updateIdleDom();
    return;
  }
  if (s.status === "running") {
    const p = PRESETS[s.preset] || PRESETS.balanced;
    const hint =
      p.format === "zpaq"
        ? "libzpaq's JIDAC engine runs in one pass. Progress and the RAM gauge update while it works."
        : updateMode
          ? "Krat rebuilds or rewrites the existing archive atomically and keeps the original until the update succeeds."
          : null;
    host.innerHTML = progressPanelHtml({
      mode: "create",
      kicker: `${updateMode ? "Updating archive" : "Compressing"} · ${p.label}`,
      progress: s.lastProgress,
      cancelAction: "create-cancel",
      hint,
    });
    if (s.lastProgress) updateProgressUI("create", s.lastProgress);
    return;
  }
  if (s.status === "batch") {
    renderBatchCreateDrawer();
    return;
  }
  if (s.status === "done" && s.report) {
    host.innerHTML = resultHtml(s.report);
    return;
  }
  if (s.status === "cancelled") {
    host.innerHTML = errorPanelHtml({
      label: "Cancelled",
      title: "Compression cancelled.",
      message: "Krat stopped the job and removed any partial archive. Your settings are still here.",
      actions: [
        { action: "create-start", label: "Start again", primary: true },
        { action: "create-reset", label: "Back to setup" },
      ],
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
  }
}

export function prefillCreate({ items = [], preset = null, destination = null, autoStart = false }) {
  const s = state.create;
  cancelModeJob("create");
  s.mode = "create";
  s.archivePath = "";
  s.updateInfo = null;
  s.items = items.slice();
  if (preset && presetAvailable(preset)) s.preset = preset;
  else if (!presetAvailable(s.preset)) s.preset = "balanced";
  s.level = PRESETS[s.preset].defaultLevel;
  s.destUserEdited = Boolean(destination);
  s.destination = destination || defaultDestination(s.items, PRESETS[s.preset].ext);
  s.password = "";
  s.status = "idle";
  s.report = null;
  s.error = null;
  s.jobId = null;
  s.lastProgress = null;
  s.ramForecast = null;
  s.batch = false;
  state.createBatch = emptyBatch();
  s.analysis = null;
  s.analysisLoading = false;
  s.analysisRequest += 1;
  app.openDrawer("create");
  refreshResource();
  refreshAnalysis();
  if (autoStart) startCreate();
}

export function prefillUpdate({ items = [] } = {}) {
  const a = state.archive;
  const info = a.info;
  if (!info) {
    showToast("Open an archive first.");
    return;
  }
  const label = String(info.format_label || "").toLowerCase();
  if (info.format === "rar") {
    showToast("RAR archives are read-only in Krat. Extract them or create a new archive instead.");
    return;
  }
  if (info.format === "kgb" && label.includes("legacy")) {
    showToast("Legacy KGB archives are read-only. Extract them or create a new archive instead.");
    return;
  }
  const preset = FORMAT_PRESET[info.format] || "balanced";
  if (!presetAvailable(preset)) {
    showToast("This archive format is not available in this build.");
    return;
  }
  const s = state.create;
  cancelModeJob("create");
  s.mode = "update";
  s.archivePath = a.path;
  s.updateInfo = info;
  s.items = uniqueItems([], items);
  s.preset = preset;
  s.level = PRESETS[preset].defaultLevel;
  s.destination = a.path;
  s.destUserEdited = true;
  s.password = a.password || "";
  s.status = "idle";
  s.report = null;
  s.error = null;
  s.jobId = null;
  s.lastProgress = null;
  s.ramForecast = null;
  s.batch = false;
  s.analysis = null;
  s.analysisLoading = false;
  s.analysisRequest += 1;
  state.createBatch = emptyBatch();
  app.openDrawer("create");
  refreshResource();
}

export function selectBatch(checked) {
  const s = state.create;
  if (s.status !== "idle") return;
  s.batch = Boolean(checked);
  if (state.drawer.type === "create") {
    renderDrawer();
    refreshResource();
  }
}

export function selectPreset(id) {
  const s = state.create;
  const p = PRESETS[id];
  if (!p || s.status !== "idle" || s.mode === "update") return;
  if (p.format === "zpaq" && !state.caps.zpaq) {
    if (state.drawer.type === "create") renderDrawer();
    return;
  }
  s.preset = id;
  s.level = p.defaultLevel;
  if (!s.destUserEdited) s.destination = defaultDestination(s.items, p.ext);
  if (state.drawer.type === "create") {
    updateIdleDom();
    refreshResource();
  }
}

export function selectLevel(level) {
  const s = state.create;
  const max = (PRESETS[s.preset] || PRESETS.balanced).format === "zpaq" ? 5 : 9;
  s.level = Math.max(0, Math.min(max, Number(level) || 0));
  if (state.drawer.type === "create") {
    updateIdleDom();
    refreshResource();
  }
}

export function setDestination(value) {
  state.create.destination = value;
  state.create.destUserEdited = true;
  const destHint = $("#create-dest-hint");
  if (destHint) destHint.textContent = "";
  const start = $("#create-start");
  const block = blocker();
  if (start) start.disabled = Boolean(block);
  const blockerEl = $("#create-blocker");
  if (blockerEl) blockerEl.textContent = block || "";
}

export function setPassword(value) {
  state.create.password = value;
}

async function addItems(incoming) {
  const s = state.create;
  if (isBusy()) return;
  s.items = uniqueItems(s.items, incoming);
  if (s.items.length <= 1) s.batch = false;
  if (!s.destUserEdited) s.destination = defaultDestination(s.items, PRESETS[s.preset].ext);
  if (["done", "error", "cancelled"].includes(s.status)) {
    s.status = "idle";
    s.report = null;
    s.error = null;
  }
  if (state.drawer.type === "create") renderDrawer();
  refreshAnalysis();
}

export async function startCreate() {
  const s = state.create;
  if (isBusy()) return;
  if (s.mode === "update") {
    await startUpdate();
    return;
  }
  const block = blocker();
  if (block) {
    if (state.drawer.type !== "create") app.openDrawer("create");
    else renderDrawer();
    return;
  }
  if (s.batch && s.items.length > 1) {
    await startBatchCreate();
    return;
  }
  cancelModeJob("create");
  const jobId = newJobId("create");
  s.status = "running";
  s.error = null;
  s.report = null;
  s.jobId = jobId;
  s.lastProgress = null;
  s.ramForecast = s.resource && s.resource.compress_mb ? s.resource.compress_mb : null;
  state.jobModes.set(jobId, "create");
  startRamPolling();
  if (state.drawer.type !== "create") app.openDrawer("create");
  else renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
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
    if (report.destination && report.destination !== s.destination) s.destination = report.destination;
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
    if (state.drawer.type === "create") renderDrawer();
    app.refreshDrawerBusy();
    app.updateChrome();
  }
}

async function startUpdate() {
  const s = state.create;
  if (isBusy()) return;
  const block = blocker();
  if (block) {
    if (state.drawer.type !== "create") app.openDrawer("create");
    else renderDrawer();
    return;
  }
  cancelModeJob("create");
  const jobId = newJobId("create");
  s.status = "running";
  s.error = null;
  s.report = null;
  s.jobId = jobId;
  s.lastProgress = null;
  s.ramForecast = s.resource && s.resource.compress_mb ? s.resource.compress_mb : null;
  state.jobModes.set(jobId, "create");
  startRamPolling();
  if (state.drawer.type !== "create") app.openDrawer("create");
  else renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  try {
    const request = {
      archive: s.archivePath,
      sources: s.items.map((item) => item.path),
      preset: s.preset,
      level: s.level,
      password: s.password || null,
      allowSymlinks: false,
    };
    const report = await invoke("update_archive_cmd", { request, jobId });
    if (s.jobId !== jobId) return;
    s.report = report;
    s.status = "done";
    if (report.destination) s.archivePath = report.destination;
    if (state.archive.path && state.archive.path === s.archivePath) {
      const archive = await import("./archive.js");
      await archive.refreshArchive();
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
    if (state.drawer.type === "create") renderDrawer();
    app.refreshDrawerBusy();
    app.updateChrome();
  }
}

export function cancelCreate() {
  const s = state.create;
  if (s.status === "batch" && state.createBatch.running) {
    cancelBatchCreate();
    return;
  }
  if (s.status !== "running") return;
  cancelModeJob("create");
  s.status = "cancelled";
  s.error = null;
  if (state.drawer.type === "create") renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
}

export function resetCreate() {
  const s = state.create;
  if (isBusy()) return;
  s.status = "idle";
  s.report = null;
  s.error = null;
  s.lastProgress = null;
  state.createBatch = emptyBatch();
  if (state.drawer.type === "create") {
    renderDrawer();
    refreshResource();
  }
  app.refreshDrawerBusy();
  app.updateChrome();
}

function queueListHtml(tasks) {
  if (!tasks.length) return "";
  const marks = { pending: "·", running: ">", done: "✓", failed: "!", cancelled: "×" };
  return `<div class="queue-list">${tasks
    .map((task, index) => {
      const mark = marks[task.status] || "·";
      let detail = "";
      if (task.status === "done" && task.report) {
        detail = `${formatBytes(task.report.bytes_in)} → ${formatBytes(task.report.bytes_out)} (${(task.report.ratio * 100).toFixed(1)}%) · ${task.dest}`;
      } else if (task.status === "running") {
        detail = task.dest;
      }
      const reveal =
        task.status === "done" && task.dest
          ? `<button class="text-btn" type="button" data-action="create-batch-reveal" data-index="${index}">Reveal</button>`
          : "";
      return `<div class="queue-item ${esc(task.status)}">
        <span class="queue-mark" aria-hidden="true">${mark}</span>
        <div class="queue-body">
          <span class="queue-label">${esc(task.label)}</span>
          ${detail ? `<span class="queue-detail">${esc(detail)}</span>` : ""}
          ${task.error ? `<span class="queue-error">${esc(task.error)}</span>` : ""}
        </div>
        ${reveal}
      </div>`;
    })
    .join("")}</div>`;
}

function renderBatchCreateDrawer() {
  if (state.drawer.type !== "create") return;
  const host = $("#drawer-body");
  if (!host) return;
  const s = state.create;
  const batch = state.createBatch;
  const tasks = batch.tasks;
  const preset = PRESETS[batch.preset] || PRESETS.balanced;
  if (batch.running) {
    app.updateDrawerHeader({ eyebrow: "{ Add }", title: "Creating archives" });
    const task = tasks[batch.index] || tasks[0];
    const zpaq = preset.format === "zpaq";
    host.innerHTML =
      progressPanelHtml({
        mode: "create",
        kicker: `Creating ${batch.index + 1} of ${tasks.length} · ${task ? task.label : ""}`,
        progress: s.lastProgress,
        cancelAction: "create-cancel",
        hint: zpaq ? "libzpaq's JIDAC engine runs in one pass per archive. Cancel stops the batch and removes the partial archive." : "Cancel stops the batch and removes the partial archive in progress.",
      }) + queueListHtml(tasks);
    if (s.lastProgress) updateProgressUI("create", s.lastProgress);
    return;
  }
  app.updateDrawerHeader({ eyebrow: "{ Add }", title: "Batch compression" });
  const done = tasks.filter((task) => task.status === "done");
  const failed = tasks.filter((task) => task.status === "failed");
  const totalIn = done.reduce((sum, task) => sum + ((task.report && task.report.bytes_in) || 0), 0);
  const totalOut = done.reduce((sum, task) => sum + ((task.report && task.report.bytes_out) || 0), 0);
  const ratio = totalIn > 0 ? totalOut / totalIn : 0;
  const lastDone = [...tasks].reverse().find((task) => task.status === "done" && task.dest);
  host.innerHTML = `<div class="result-panel">
    <p class="result-kicker">${failed.length ? "Batch compression finished with problems" : "Batch compression complete"}</p>
    <p class="result-big">${(ratio * 100).toFixed(1)}%</p>
    <p class="result-line">${done.length} of ${tasks.length} archives written. Output size, share of the ${formatBytes(totalIn)} input.${failed.length ? " Failed archives are listed below." : ""}</p>
    ${resultStats([
      { value: `${done.length} of ${tasks.length}`, label: "archives written" },
      { value: `${formatBytes(totalIn)} → ${formatBytes(totalOut)}`, label: "input → output" },
      { value: `${failed.length}`, label: "failed" },
    ])}
    ${queueListHtml(tasks)}
    <div class="result-actions">
      ${lastDone ? '<button class="pill pill-primary" type="button" data-action="create-batch-reveal-last">Reveal last archive</button>' : ""}
      <button class="pill" type="button" data-action="create-batch-done">Done</button>
    </div>
  </div>`;
}

async function startBatchCreate() {
  const s = state.create;
  if (isBusy()) return;
  const p = PRESETS[s.preset] || PRESETS.balanced;
  if (!presetAvailable(s.preset)) return;
  cancelModeJob("create");
  const tasks = s.items.map((item) => ({
    label: basename(item.path),
    source: item.path,
    dest: defaultDestination([item], p.ext),
    status: "pending",
    report: null,
    error: null,
  }));
  state.createBatch = {
    tasks,
    index: -1,
    running: true,
    finished: false,
    cancelled: false,
    preset: s.preset,
    level: s.level,
    password: s.password,
    resource: s.resource,
  };
  s.status = "batch";
  s.error = null;
  s.report = null;
  s.lastProgress = null;
  s.ramForecast = s.resource && s.resource.compress_mb ? s.resource.compress_mb : null;
  if (state.drawer.type !== "create") app.openDrawer("create");
  else renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  await runCreateBatchNext();
}

function finishCreateBatch() {
  const s = state.create;
  state.createBatch.running = false;
  state.createBatch.finished = true;
  s.status = "batch";
  s.jobId = null;
  s.lastProgress = null;
  if (state.drawer.type === "create") renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
}

async function runCreateBatchNext() {
  const s = state.create;
  const batch = state.createBatch;
  if (batch.cancelled) {
    finishCreateBatch();
    return;
  }
  const nextIndex = batch.index + 1;
  if (nextIndex >= batch.tasks.length) {
    finishCreateBatch();
    return;
  }
  batch.index = nextIndex;
  const task = batch.tasks[nextIndex];
  task.status = "running";
  task.error = null;
  const jobId = newJobId("create");
  s.jobId = jobId;
  s.lastProgress = null;
  state.jobModes.set(jobId, "create");
  startRamPolling();
  if (state.drawer.type !== "create") app.openDrawer("create");
  else renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  try {
    const request = {
      sources: [task.source],
      destination: task.dest,
      preset: batch.preset,
      level: batch.level,
      password: batch.password || null,
    };
    const report = await invoke("create_archive_cmd", { request, jobId });
    if (batch.cancelled) {
      task.status = "cancelled";
    } else {
      task.status = "done";
      task.report = report;
      if (report.destination) task.dest = report.destination;
    }
  } catch (err) {
    const msg = errorMessage(err);
    if (batch.cancelled || isCancelledMessage(msg)) {
      task.status = "cancelled";
    } else {
      task.status = "failed";
      task.error = msg;
    }
  } finally {
    state.jobModes.delete(jobId);
    maybeStopRamPolling();
    if (s.jobId === jobId) s.jobId = null;
  }
  if (batch.cancelled) {
    finishCreateBatch();
    return;
  }
  await runCreateBatchNext();
}

function cancelBatchCreate() {
  const s = state.create;
  const batch = state.createBatch;
  if (!batch.running) return;
  batch.cancelled = true;
  batch.running = false;
  batch.finished = true;
  if (s.jobId) cancelModeJob("create");
  for (const task of batch.tasks) {
    if (task.status === "running" || task.status === "pending") task.status = "cancelled";
  }
  s.jobId = null;
  s.lastProgress = null;
  s.status = "batch";
  if (state.drawer.type === "create") renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
}

export const actions = {
  "create-add-files": async () => {
    const startDir = state.create.items.length ? dirname(state.create.items[0].path) : state.browser.path || null;
    const paths = await pickFiles(startDir);
    if (paths && paths.length) await addItems(paths.map((path) => ({ path, kind: "file" })));
  },
  "create-add-folder": async () => {
    const startDir = state.create.items.length ? dirname(state.create.items[0].path) : state.browser.path || null;
    const path = await pickFolder(startDir);
    if (path) await addItems([{ path, kind: "folder" }]);
  },
  "create-clear": () => {
    const s = state.create;
    if (isBusy()) return;
    s.items = [];
    s.batch = false;
    if (!s.destUserEdited) s.destination = "";
    if (["done", "error", "cancelled"].includes(s.status)) {
      s.status = "idle";
      s.report = null;
      s.error = null;
    }
    if (state.drawer.type === "create") renderDrawer();
    refreshAnalysis();
  },
  "create-remove": (el) => {
    const s = state.create;
    if (isBusy()) return;
    const index = Number(el.dataset.index);
    if (Number.isInteger(index) && index >= 0) s.items.splice(index, 1);
    if (s.items.length <= 1) s.batch = false;
    if (!s.destUserEdited) s.destination = defaultDestination(s.items, PRESETS[s.preset].ext);
    if (state.drawer.type === "create") renderDrawer();
    refreshAnalysis();
  },
  "create-pick-dest": async () => {
    const s = state.create;
    if (isBusy()) return;
    const p = PRESETS[s.preset] || PRESETS.balanced;
    const suggestion = s.destination || defaultDestination(s.items, p.ext);
    const defaultName = suggestion ? basename(suggestion) : `archive.${p.ext}`;
    const startDir = suggestion ? dirname(suggestion) : state.browser.path || null;
    const path = await pickSave(defaultName, p.ext, startDir);
    if (path) {
      s.destination = path;
      s.destUserEdited = true;
      if (state.drawer.type === "create") {
        renderDrawer();
        refreshResource();
      }
    }
  },
  "create-start": () => startCreate(),
  "create-cancel": () => cancelCreate(),
  "create-reveal": () => {
    const dest = state.create.report && state.create.report.destination;
    if (dest) revealPath(dest);
  },
  "create-done": async () => {
    if (state.create.status === "running") return;
    app.closeDrawer();
    if (!state.archive.path) {
      const browser = await import("./browser.js");
      await browser.refreshBrowser();
    }
  },
  "create-reset": () => resetCreate(),
  "create-batch-reveal": (el) => {
    const index = Number(el.dataset.index);
    const task = state.createBatch.tasks[index];
    if (task && task.dest) revealPath(task.dest);
  },
  "create-batch-reveal-last": () => {
    const task = [...state.createBatch.tasks].reverse().find((item) => item.status === "done" && item.dest);
    if (task) revealPath(task.dest);
  },
  "create-batch-done": async () => {
    if (state.createBatch.running) return;
    const s = state.create;
    state.createBatch = emptyBatch();
    s.status = "idle";
    s.report = null;
    s.error = null;
    s.lastProgress = null;
    s.batch = false;
    app.closeDrawer();
    if (!state.archive.path) {
      const browser = await import("./browser.js");
      await browser.refreshBrowser();
    }
    app.updateChrome();
  },
  "archive-add": () => prefillUpdate({ items: [] }),
  "new-archive": () => prefillCreate({ items: [], preset: (PRESETS[state.prefs.defaultPreset] && presetAvailable(state.prefs.defaultPreset) ? state.prefs.defaultPreset : "balanced") }),
};
