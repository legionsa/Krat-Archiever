import {
  $,
  state,
  app,
  PRESETS,
  esc,
  formatBytes,
  formatMs,
  basename,
  dirname,
  errorMessage,
  isCancelledMessage,
  newJobId,
  uniqueItems,
} from "./util.js";
import { invoke, pickFiles, pickFolder } from "./bridge.js";
import { emptyStateHtml, errorPanelHtml, warningNotes } from "./ui.js";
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

export function isBusy() {
  return state.analyze.status === "analyzing";
}

function sourcesHtml() {
  const items = state.analyze.items;
  if (!items.length) {
    return `<p class="empty-sources">Nothing selected. Add files or a folder to measure.</p>`;
  }
  return `<div class="sources-list">${items
    .map((item, index) => {
      const kind = item.kind === "folder" ? "Folder" : "File";
      return `<div class="source-row">
        <span class="source-kind">${esc(kind)}</span>
        <span class="source-path">${esc(item.path)}</span>
        <button class="icon-btn" type="button" data-action="analyze-remove" data-index="${index}" aria-label="Remove ${esc(basename(item.path))}">×</button>
      </div>`;
    })
    .join("")}</div>`;
}

function presetRowHtml(est, selected) {
  const preset = PRESETS[est.preset] || PRESETS.balanced;
  const unavailable = preset.format === "zpaq" && !state.caps.zpaq;
  const isSelected = est.preset === selected && !unavailable;
  return `<label class="preset-option${isSelected ? " selected" : ""}${unavailable ? " disabled" : ""}" data-preset-option="${esc(est.preset)}">
    <input type="radio" name="analyze-preset" value="${esc(est.preset)}" data-preset-radio="analyze"${isSelected ? " checked" : ""}${unavailable ? " disabled" : ""}>
    <span class="radio-mark" aria-hidden="true"></span>
    <span class="preset-main">
      <span class="preset-name">${esc(est.label || preset.label)}${est.recommended ? ' <span class="preset-rec">Recommended</span>' : ""}${unavailable ? ' <span class="preset-unavailable">Unavailable in this build</span>' : ""}</span>
      <span class="preset-tagline">${esc(est.tagline || preset.tagline)}</span>
      <span class="preset-speedline">${esc(est.speed || preset.speed)}</span>
      <span class="preset-figures">
        <span class="preset-est"><strong>${formatBytes(est.estimated_bytes)}</strong><span>${(Number(est.estimated_ratio) * 100).toFixed(1)}% of input</span></span>
        <span class="preset-ram"><span>Pack <strong>${Math.round(est.compress_ram_mb)} MB</strong></span><span>Unpack <strong>${Math.round(est.extract_ram_mb)} MB</strong></span></span>
      </span>
    </span>
  </label>`;
}

function reportHtml(report) {
  let selected = state.analyze.selectedPreset || report.recommended || "balanced";
  if (!presetAvailable(selected)) selected = "balanced";
  const selectedInfo = PRESETS[selected] || PRESETS.balanced;
  const rows = (report.estimates || []).map((est) => presetRowHtml(est, selected)).join("");
  return `<div class="report">
    <div class="tier-block">
      <p class="tier-kicker">Compressibility</p>
      <h2 class="tier-title">${esc(report.compressibility_label)}</h2>
      <p class="tier-detail">${esc(report.compressibility_detail)}</p>
    </div>
    <div class="stat-row" role="list">
      <div class="stat" role="listitem"><p class="stat-value">${Number(report.order0_entropy).toFixed(2)}</p><p class="stat-label">Order-0 entropy, bits/byte</p></div>
      <div class="stat" role="listitem"><p class="stat-value">${Number(report.order1_entropy).toFixed(2)}</p><p class="stat-label">Order-1 entropy, bits/byte</p></div>
      <div class="stat" role="listitem"><p class="stat-value">${(Number(report.dedup_ratio) * 100).toFixed(0)}%</p><p class="stat-label">Duplicate content, rolling-hash estimate</p></div>
      <div class="stat" role="listitem"><p class="stat-value">${formatBytes(report.unique_bytes_estimate)}</p><p class="stat-label">Unique data, estimated</p></div>
    </div>
    <div class="summary-line"><span><strong>${Number(report.files)}</strong> files</span><span><strong>${Number(report.dirs)}</strong> folders</span><span><strong>${formatBytes(report.total_bytes)}</strong> total</span><span>sampled <strong>${formatBytes(report.sampled_bytes)}</strong> in ${formatMs(report.elapsed_ms)}</span></div>
    ${warningNotes(report.warnings)}
    <div class="tier-block">
      <p class="tier-kicker">Recommendation</p>
      <p class="tier-detail">${esc(report.recommendation)}</p>
      <div class="report-actions">
        <button class="pill pill-primary" type="button" data-action="analyze-use-recommended">Use recommended: ${esc((PRESETS[report.recommended] || PRESETS.balanced).label)}</button>
        <span class="field-hint">One click applies the recommended preset and opens the compressor with these sources.</span>
      </div>
    </div>
    <fieldset class="preset-fieldset">
      <legend class="field-label">Preset forecast</legend>
      <p class="field-hint preset-hint">Estimated output size and peak RAM per direction, at each preset's default level.</p>
      <div class="preset-list">${rows}</div>
    </fieldset>
    <div class="form-actions">
      <button class="pill pill-primary" type="button" data-action="analyze-create">Create ${esc(selectedInfo.label)} archive</button>
      <span class="field-hint">Nothing is compressed until you press Start in the compressor.</span>
    </div>
  </div>`;
}

function reportBody() {
  const s = state.analyze;
  if (s.status === "analyzing") {
    return progressPanelHtml({
      mode: "analyze",
      kicker: "Analyzing sources",
      progress: s.lastProgress,
      cancelAction: "analyze-cancel",
    });
  }
  if (s.status === "cancelled") {
    return errorPanelHtml({
      label: "Cancelled",
      title: "Analysis cancelled.",
      message: "No files were touched. Run it again whenever you are ready.",
      actions: [{ action: "analyze-rerun", label: "Analyze again", primary: true }],
    });
  }
  if (s.status === "error") {
    return errorPanelHtml({
      label: "Analysis failed",
      title: "Krat could not read those sources.",
      message: s.error || "Unknown error",
      actions: [
        { action: "analyze-rerun", label: "Try again", primary: true },
        { action: "analyze-add-folder", label: "Add a folder" },
      ],
    });
  }
  if (s.status === "done" && s.report) {
    return reportHtml(s.report);
  }
  return emptyStateHtml({
    eyebrow: "{ Waiting for sources }",
    title: "Point Krat at a folder.",
    text: "Krat samples up to 64 MB to measure entropy, estimate duplicate content and forecast output size and peak RAM for every preset.",
    actions: [{ action: "analyze-add-folder", label: "Add a folder", primary: true }],
  });
}

export function renderDrawer() {
  if (state.drawer.type !== "analyze") return;
  app.updateDrawerHeader({ eyebrow: "{ Measure first }", title: "Analyzer" });
  const host = $("#drawer-body");
  if (!host) return;
  host.innerHTML = `<div class="field-block">
      <div class="panel-head">
        <span class="field-label">Sources</span>
        <div class="panel-actions">
          <button class="pill pill-sm" type="button" data-action="analyze-add-files">Add files</button>
          <button class="pill pill-sm" type="button" data-action="analyze-add-folder">Add folder</button>
          <button class="text-btn" type="button" data-action="analyze-clear">Clear</button>
        </div>
      </div>
      ${sourcesHtml()}
    </div>
    <hr class="hairline">
    <div id="analyze-report">${reportBody()}</div>`;
  const s = state.analyze;
  if (s.status === "analyzing" && s.lastProgress) updateProgressUI("analyze", s.lastProgress);
}

export async function run() {
  cancelModeJob("analyze");
  const s = state.analyze;
  s.report = null;
  s.error = null;
  s.selectedPreset = null;
  s.lastProgress = null;
  s.ramForecast = null;
  if (!s.items.length) {
    s.status = "idle";
    if (state.drawer.type === "analyze") renderDrawer();
    app.refreshDrawerBusy();
    return;
  }
  const jobId = newJobId("analyze");
  s.status = "analyzing";
  s.jobId = jobId;
  state.jobModes.set(jobId, "analyze");
  startRamPolling();
  if (state.drawer.type === "analyze") renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  try {
    const report = await invoke("analyze_paths_cmd", {
      paths: s.items.map((item) => item.path),
      jobId,
    });
    if (s.jobId !== jobId) return;
    s.report = report;
    s.status = "done";
    s.selectedPreset = report.recommended || "balanced";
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
    if (state.drawer.type === "analyze") renderDrawer();
    app.refreshDrawerBusy();
    app.updateChrome();
  }
}

export function openAnalyzer(items) {
  const s = state.analyze;
  cancelModeJob("analyze");
  s.items = items.slice();
  s.report = null;
  s.status = "idle";
  s.error = null;
  s.selectedPreset = null;
  s.lastProgress = null;
  s.ramForecast = null;
  app.openDrawer("analyze");
  run();
}

export function selectPreset(id) {
  if (!presetAvailable(id)) {
    if (state.drawer.type === "analyze") renderDrawer();
    return;
  }
  state.analyze.selectedPreset = id;
  if (state.drawer.type === "analyze") renderDrawer();
}

async function addItems(incoming) {
  state.analyze.items = uniqueItems(state.analyze.items, incoming);
  await run();
}

export function cancelAnalyze() {
  cancelModeJob("analyze");
  state.analyze.status = "cancelled";
  state.analyze.error = null;
  if (state.drawer.type === "analyze") renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
}

export const actions = {
  "analyze-add-files": async () => {
    const startDir = state.analyze.items.length ? dirname(state.analyze.items[0].path) : state.browser.path || null;
    const paths = await pickFiles(startDir);
    if (paths && paths.length) await addItems(paths.map((path) => ({ path, kind: "file" })));
  },
  "analyze-add-folder": async () => {
    const startDir = state.analyze.items.length ? dirname(state.analyze.items[0].path) : state.browser.path || null;
    const path = await pickFolder(startDir);
    if (path) await addItems([{ path, kind: "folder" }]);
  },
  "analyze-clear": () => {
    cancelModeJob("analyze");
    const s = state.analyze;
    s.items = [];
    s.report = null;
    s.status = "idle";
    s.error = null;
    s.selectedPreset = null;
    s.lastProgress = null;
    if (state.drawer.type === "analyze") renderDrawer();
    app.refreshDrawerBusy();
  },
  "analyze-remove": async (el) => {
    cancelModeJob("analyze");
    const index = Number(el.dataset.index);
    if (Number.isInteger(index) && index >= 0) state.analyze.items.splice(index, 1);
    await run();
  },
  "analyze-rerun": () => run(),
  "analyze-cancel": () => cancelAnalyze(),
  "analyze-use-recommended": async () => {
    const s = state.analyze;
    if (!s.items.length) return;
    let recommended = (s.report && s.report.recommended) || "balanced";
    if (!presetAvailable(recommended)) recommended = "balanced";
    cancelModeJob("analyze");
    const create = await import("./create.js");
    create.prefillCreate({ items: s.items.slice(), preset: recommended });
    app.updateChrome();
  },
  "analyze-create": async () => {
    const s = state.analyze;
    if (!s.items.length) return;
    let selected = s.selectedPreset || (s.report && s.report.recommended) || "balanced";
    if (!presetAvailable(selected)) selected = "balanced";
    cancelModeJob("analyze");
    const create = await import("./create.js");
    create.prefillCreate({ items: s.items.slice(), preset: selected });
    app.updateChrome();
  },
};
