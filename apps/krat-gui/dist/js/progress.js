import { $, esc, formatBytes, formatEta, state } from "./util.js";
import { invoke } from "./bridge.js";

let ramTimer = null;

export function progressPct(progress) {
  if (!progress) return 0;
  if (/complete|archive written|verified|checksummed/i.test(progress.stage || "")) return 100;
  if (!progress.bytes_total) return 0;
  return Math.max(0, Math.min(100, Math.floor((progress.bytes_done / progress.bytes_total) * 100)));
}

export function progressPanelHtml({ mode, kicker, progress = null, cancelAction = null, hint = null }) {
  const p = progress || {
    stage: "Starting",
    bytes_done: 0,
    bytes_total: 0,
    current_path: null,
    throughput_bps: 0,
    eta_secs: null,
  };
  const pct = progressPct(p);
  const indeterminate = Boolean(hint) && pct < 100;
  const speed = p.throughput_bps > 1 ? `${formatBytes(p.throughput_bps)}/s` : "starting";
  const eta = p.eta_secs != null ? formatEta(p.eta_secs) : "calculating";
  return `<div class="progress-panel" data-progress-panel="${mode}">
    <div class="progress-top">
      <div class="progress-heading">
        <p class="progress-kicker">${esc(kicker)}</p>
        <p class="progress-stage" data-p-stage>${esc(p.stage || "Starting")}</p>
        <p class="progress-file" data-p-file>${esc(p.current_path || "")}</p>
      </div>
      <p class="progress-pct" data-p-pct>${pct}%</p>
    </div>
    <div class="bar${indeterminate ? " indeterminate" : ""}" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${pct}" data-p-bar><span data-p-fill></span></div>
    ${hint ? `<p class="field-hint">${esc(hint)}</p>` : ""}
    <div class="progress-meta">
      <div class="meta-cell"><span class="meta-label">Processed</span><span class="meta-value" data-p-bytes>${formatBytes(p.bytes_done || 0)} / ${formatBytes(p.bytes_total || 0)}</span></div>
      <div class="meta-cell"><span class="meta-label">Throughput</span><span class="meta-value" data-p-speed>${speed}</span></div>
      <div class="meta-cell"><span class="meta-label">Time left</span><span class="meta-value" data-p-eta>${eta}</span></div>
    </div>
    <div class="ram-gauge" data-ram-gauge>
      <div class="ram-gauge-head"><span>Process RAM <span class="field-hint-inline" data-p-ram-note></span></span><strong data-p-ram>measuring</strong></div>
      <div class="bar"><span data-p-ram-fill></span></div>
    </div>
    ${
      cancelAction
        ? `<div class="progress-actions"><button class="pill pill-sm" type="button" data-action="${esc(cancelAction)}">Cancel</button></div>`
        : ""
    }
  </div>`;
}

export function updateRamGauge(mode) {
  const root = document.querySelector(`[data-progress-panel="${mode}"]`);
  if (!root) return;
  const gauge = root.querySelector("[data-ram-gauge]");
  if (!gauge) return;
  const forecast = state[mode] && state[mode].ramForecast;
  const rss = state.ramRss;
  const ramEl = gauge.querySelector("[data-p-ram]");
  const fill = gauge.querySelector("[data-p-ram-fill]");
  const note = gauge.querySelector("[data-p-ram-note]");
  if (!forecast || forecast <= 0) {
    if (note) note.textContent = "live process RSS";
    if (ramEl) ramEl.textContent = rss > 0 ? formatBytes(rss) : "measuring";
    if (fill) fill.style.width = rss > 0 ? "28%" : "0%";
    return;
  }
  const rssMb = rss / (1024 * 1024);
  const pct = Math.min(100, (rssMb / forecast) * 100);
  if (note) note.textContent = `forecast ${Math.round(forecast)} MB`;
  if (ramEl) ramEl.textContent = rss > 0 ? `${Math.round(rssMb)} MB` : "measuring";
  if (fill) {
    fill.style.width = `${Math.max(2, pct)}%`;
    fill.classList.toggle("over", rssMb > forecast * 1.1);
  }
}

export function updateProgressUI(mode, progress) {
  if (!progress) return;
  const root = document.querySelector(`[data-progress-panel="${mode}"]`);
  if (!root) return;
  const pct = progressPct(progress);
  const stageEl = root.querySelector("[data-p-stage]");
  const fileEl = root.querySelector("[data-p-file]");
  const pctEl = root.querySelector("[data-p-pct]");
  const bar = root.querySelector("[data-p-bar]");
  const fill = root.querySelector("[data-p-fill]");
  if (stageEl) stageEl.textContent = progress.stage || "Working";
  if (fileEl) fileEl.textContent = progress.current_path || "";
  if (pctEl) pctEl.textContent = `${pct}%`;
  if (bar) {
    bar.setAttribute("aria-valuenow", String(pct));
    if (pct >= 100) bar.classList.remove("indeterminate");
  }
  if (fill) {
    const indeterminate = bar && bar.classList.contains("indeterminate") && pct < 100;
    fill.style.width = indeterminate ? "36%" : `${pct}%`;
  }
  const bytesEl = root.querySelector("[data-p-bytes]");
  const speedEl = root.querySelector("[data-p-speed]");
  const etaEl = root.querySelector("[data-p-eta]");
  if (bytesEl) {
    bytesEl.textContent = `${formatBytes(progress.bytes_done || 0)} / ${formatBytes(progress.bytes_total || 0)}`;
  }
  if (speedEl) {
    speedEl.textContent = progress.throughput_bps > 1 ? `${formatBytes(progress.throughput_bps)}/s` : "starting";
  }
  if (etaEl) {
    const done = progress.bytes_total > 0 && progress.bytes_done >= progress.bytes_total;
    if (done || pct >= 100) etaEl.textContent = "done";
    else if (progress.eta_secs != null && progress.eta_secs < 86400 * 7) etaEl.textContent = formatEta(progress.eta_secs);
    else etaEl.textContent = "calculating";
  }
  updateRamGauge(mode);
}

export function onProgressEvent(payload) {
  if (!payload || !payload.job_id) return;
  const mode = state.jobModes.get(payload.job_id);
  if (!mode) return;
  if (!state[mode] || state[mode].jobId !== payload.job_id) return;
  state[mode].lastProgress = payload;
  if (state.drawer.type === mode) updateProgressUI(mode, payload);
}

async function pollRamOnce() {
  try {
    const bytes = await invoke("process_memory");
    state.ramRss = Number(bytes) || 0;
    for (const mode of state.jobModes.values()) {
      if (state.drawer.type === mode) updateRamGauge(mode);
    }
  } catch {
    /* memory reading is best effort */
  }
}

export function startRamPolling() {
  if (ramTimer) return;
  pollRamOnce();
  ramTimer = setInterval(pollRamOnce, 700);
}

export function maybeStopRamPolling() {
  if (state.jobModes.size === 0 && ramTimer) {
    clearInterval(ramTimer);
    ramTimer = null;
  }
}

export function cancelModeJob(mode) {
  const entry = state[mode];
  if (!entry || !entry.jobId) return;
  const jobId = entry.jobId;
  state.jobModes.delete(jobId);
  entry.jobId = null;
  Promise.resolve(invoke("cancel_job", { jobId })).catch(() => {});
  maybeStopRamPolling();
}
