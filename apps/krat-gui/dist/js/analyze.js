import {
  $,
  state,
  PRESETS,
  esc,
  formatBytes,
  formatMs,
  errorMessage,
  isCancelledMessage,
  newJobId,
  uniqueItems,
  nav,
} from "./util.js";
import { invoke } from "./bridge.js";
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

function renderSources() {
  const host = $("#analyze-sources");
  if (!host) return;
  if (!state.analyze.items.length) {
    host.innerHTML = `<p class="empty-sources">No files or folders yet. Add files, add a folder, or drop them here.</p>`;
    return;
  }
  host.innerHTML = state.analyze.items
    .map((item, index) => {
      const kind = item.kind === "folder" ? "Folder" : "File";
      return `<div class="source-row">
        <span class="source-kind">${esc(kind)}</span>
        <span class="source-path">${esc(item.path)}</span>
        <button class="icon-btn" type="button" data-action="analyze-remove" data-index="${index}" aria-label="Remove ${esc(basenameOf(item.path))}">×</button>
      </div>`;
    })
    .join("");
}

function basenameOf(path) {
  const clean = String(path).replace(/[\\/]+$/, "");
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || clean;
}

function analyzePresetRow(est, selected) {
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
    </span>
    <span class="preset-figures">
      <span class="preset-est"><strong>${formatBytes(est.estimated_bytes)}</strong><span>${(Number(est.estimated_ratio) * 100).toFixed(1)}% of input</span></span>
      <span class="preset-ram"><span>Pack <strong>${Math.round(est.compress_ram_mb)} MB</strong></span><span>Unpack <strong>${Math.round(est.extract_ram_mb)} MB</strong></span></span>
    </span>
  </label>`;
}

function reportHtml(report) {
  let selected = state.analyze.selectedPreset || report.recommended || "balanced";
  if (!presetAvailable(selected)) selected = "balanced";
  const selectedInfo = PRESETS[selected] || PRESETS.balanced;
  const rows = (report.estimates || []).map((est) => analyzePresetRow(est, selected)).join("");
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
    <p class="field-hint">${Number(report.files)} files, ${Number(report.dirs)} folders, ${formatBytes(report.total_bytes)} total. Sampled ${formatBytes(report.sampled_bytes)} in ${formatMs(report.elapsed_ms)}.</p>
    ${warningNotes(report.warnings)}
    <div class="tier-block">
      <p class="tier-kicker">Recommendation</p>
      <p class="tier-detail">${esc(report.recommendation)}</p>
    </div>
    <fieldset class="preset-fieldset">
      <legend class="panel-title">Preset forecast</legend>
      <p class="field-hint preset-hint">Estimated output size and peak RAM per direction, at each preset's default level.</p>
      <div class="preset-list">${rows}</div>
    </fieldset>
    <div class="report-actions">
      <button class="pill pill-primary" type="button" data-action="analyze-create">Create ${esc(selectedInfo.label)} archive</button>
      <span class="field-hint">Nothing is compressed until you press Start in the Create view.</span>
    </div>
  </div>`;
}

function renderOutput() {
  const host = $("#analyze-output");
  if (!host) return;
  const s = state.analyze;
  if (s.status === "analyzing") {
    host.innerHTML = progressPanelHtml({
      mode: "analyze",
      kicker: "Analyzing sources",
      progress: s.lastProgress,
      cancelAction: "analyze-cancel",
    });
    if (s.lastProgress) updateProgressUI("analyze", s.lastProgress);
    return;
  }
  if (s.status === "cancelled") {
    host.innerHTML = emptyStateHtml({
      eyebrow: "{ Stopped }",
      title: "Analysis cancelled.",
      text: "No files were touched. Run it again whenever you are ready.",
      actions: [{ action: "analyze-rerun", label: "Analyze again", primary: true }],
    });
    return;
  }
  if (s.status === "error") {
    host.innerHTML = errorPanelHtml({
      label: "Analysis failed",
      title: "Krat could not read those sources.",
      message: s.error || "Unknown error",
      actions: [
        { action: "analyze-rerun", label: "Try again", primary: true },
        { action: "analyze-add-folder", label: "Add a folder" },
      ],
    });
    return;
  }
  if (s.status === "done" && s.report) {
    host.innerHTML = reportHtml(s.report);
    return;
  }
  host.innerHTML = emptyStateHtml({
    eyebrow: "{ Waiting for sources }",
    title: "Point Krat at a folder.",
    text: "Krat samples up to 64 MB of your data to measure order-0 and order-1 entropy, estimate duplicate content, and forecast output size and peak RAM for every preset. Most folders answer in under a second.",
    actions: [
      { action: "analyze-add-folder", label: "Choose a folder", primary: true },
      { action: "analyze-add-files", label: "Add files" },
    ],
  });
}

export function render() {
  renderSources();
  renderOutput();
}

export async function addItems(incoming) {
  state.analyze.items = uniqueItems(state.analyze.items, incoming);
  await run();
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
    if (state.view === "analyze") render();
    return;
  }
  const jobId = newJobId("analyze");
  s.status = "analyzing";
  s.jobId = jobId;
  state.jobModes.set(jobId, "analyze");
  startRamPolling();
  if (state.view === "analyze") render();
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
    if (state.view === "analyze") render();
  }
}

export function selectPreset(id) {
  if (!presetAvailable(id)) return;
  state.analyze.selectedPreset = id;
  if (state.view === "analyze") renderOutput();
}

export const actions = {
  "analyze-add-files": async () => {
    const paths = await invoke("pick_files");
    if (paths && paths.length) {
      await addItems(paths.map((path) => ({ path, kind: "file" })));
    }
  },
  "analyze-add-folder": async () => {
    const path = await invoke("pick_folder");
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
    if (state.view === "analyze") render();
  },
  "analyze-remove": async (el) => {
    const index = Number(el.dataset.index);
    cancelModeJob("analyze");
    if (Number.isInteger(index) && index >= 0) state.analyze.items.splice(index, 1);
    await run();
  },
  "analyze-rerun": async () => {
    await run();
  },
  "analyze-cancel": () => {
    cancelModeJob("analyze");
    state.analyze.status = "cancelled";
    state.analyze.error = null;
    if (state.view === "analyze") render();
  },
  "analyze-create": async () => {
    const s = state.analyze;
    if (!s.items.length) return;
    let selected = s.selectedPreset || (s.report && s.report.recommended) || "balanced";
    if (!presetAvailable(selected)) selected = "balanced";
    const { prefillCreate } = await import("./create.js");
    prefillCreate({ items: s.items.slice(), preset: selected });
    nav.go("create");
  },
};
