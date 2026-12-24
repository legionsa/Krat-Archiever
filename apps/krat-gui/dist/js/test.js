import {
  $,
  state,
  FORMAT_LABEL,
  esc,
  formatBytes,
  formatMs,
  errorMessage,
  isCancelledMessage,
  isPasswordMessage,
  newJobId,
  nav,
} from "./util.js";
import { invoke, getResource, revealPath } from "./bridge.js";
import { emptyStateHtml, errorPanelHtml, resultStats } from "./ui.js";
import { askPassword, isPromptCancel, withPasswordPrompt } from "./modal.js";
import {
  cancelModeJob,
  maybeStopRamPolling,
  progressPanelHtml,
  startRamPolling,
  updateProgressUI,
} from "./progress.js";

async function extractForecast(format) {
  const map = { zip: ["compatible", 6], "7z": ["balanced", 6], kgb: ["legacy-kgb", 3], zpaq: ["extreme", 3], rar: ["balanced", 6] };
  const [presetId, level] = map[format] || ["balanced", 6];
  if (presetId === "extreme" && !state.caps.zpaq) return 144;
  try {
    const res = await getResource(format, level);
    return res.extract_mb;
  } catch {
    return 0;
  }
}

function syncForm() {
  const s = state.test;
  const pathInput = $("#test-path");
  if (pathInput && pathInput.value !== s.path) pathInput.value = s.path;
  const pwInput = $("#test-password");
  if (pwInput && pwInput.value !== s.password) pwInput.value = s.password;
  const running = s.status === "running";
  const start = $("#test-start");
  if (start) {
    start.disabled = running || !s.path.trim();
    start.textContent = running ? "Verifying…" : "Verify archive";
  }
  const cancel = $("#test-cancel");
  if (cancel) cancel.hidden = true;
  if (pathInput) pathInput.disabled = running;
  if (pwInput) pwInput.disabled = running;
  const pick = document.querySelector('[data-action="test-pick"]');
  if (pick) pick.disabled = running;
}

function renderInfo() {
  const host = $("#test-info");
  if (!host) return;
  const s = state.test;
  if (s.info) {
    const files = s.info.entries.filter((e) => !e.is_dir).length;
    const dirs = s.info.entries.filter((e) => e.is_dir).length;
    const unsupported = s.info.entries.filter((e) => e.supported === false).length;
    const tags = [`<span class="tag">${esc(s.info.format_label || FORMAT_LABEL[s.info.format] || s.info.format)}</span>`];
    if (s.info.solid) tags.push('<span class="tag tag-muted">solid</span>');
    if (s.info.encrypted) tags.push('<span class="tag tag-lock">encrypted</span>');
    if (unsupported) tags.push(`<span class="tag tag-warn">${unsupported} unsupported</span>`);
    host.innerHTML = `<div class="entry-flags">${tags.join("")}</div><p class="test-info-line">${files} files · ${dirs} folders · ${esc(formatBytes(s.info.archive_size))} archive · ${esc(formatBytes(s.info.total_size))} uncompressed</p>`;
  } else if (s.infoError) {
    host.textContent = `Headers could not be read: ${s.infoError}`;
  } else {
    host.textContent = "Choose an archive to see its format, size and entry count before the check runs.";
  }
}

function reportHtml(report) {
  const ok = Boolean(report.ok);
  const failures = report.failures || [];
  const count = Number(report.files_checked) || 0;
  const line = ok
    ? `${count} file${count === 1 ? "" : "s"} checked, ${formatBytes(report.bytes_verified)} read and verified in ${formatMs(report.elapsed_ms)}.`
    : `${failures.length} problem${failures.length === 1 ? "" : "s"} found across ${count} checked file${count === 1 ? "" : "s"}.`;
  return `<div class="result-panel">
    <p class="result-kicker">Verification result</p>
    <p class="result-big ${ok ? "result-ok" : "result-failed"}">${ok ? "OK" : "FAILED"}</p>
    <p class="result-line">${esc(line)}</p>
    ${
      failures.length
        ? `<ul class="test-failures">${failures.map((failure) => `<li>${esc(failure)}</li>`).join("")}</ul>`
        : ""
    }
    ${resultStats([
      { value: `${count}`, label: "files checked" },
      { value: formatBytes(report.bytes_verified), label: "bytes verified" },
      { value: formatMs(report.elapsed_ms), label: "elapsed" },
    ])}
    <div class="result-actions">
      <button class="pill pill-primary" type="button" data-action="test-start">Verify again</button>
      <button class="pill" type="button" data-action="test-reveal">Reveal archive</button>
    </div>
  </div>`;
}

function renderResult() {
  const host = $("#test-result");
  if (!host) return;
  const s = state.test;
  if (s.status === "running") {
    const zpaq = (s.info && s.info.format === "zpaq") || /\.zpaq$/i.test(s.path);
    host.innerHTML = progressPanelHtml({
      mode: "test",
      kicker: "Verifying archive",
      progress: s.lastProgress,
      cancelAction: "test-cancel",
      hint: zpaq
        ? "libzpaq verifies the JIDAC stream in one pass with its own -test mode. The bar updates when the pass finishes."
        : null,
    });
    if (s.lastProgress) updateProgressUI("test", s.lastProgress);
    return;
  }
  if (s.status === "done" && s.report) {
    host.innerHTML = reportHtml(s.report);
    return;
  }
  if (s.status === "cancelled") {
    host.innerHTML = errorPanelHtml({
      label: "Cancelled",
      title: "Verification cancelled.",
      message: "Nothing was written to disk. Run it again whenever you like.",
      actions: [{ action: "test-start", label: "Verify again", primary: true }],
    });
    return;
  }
  if (s.status === "error") {
    host.innerHTML = errorPanelHtml({
      label: "Verification did not run",
      title: "Krat could not verify that archive.",
      message: s.error || "Unknown error",
      actions: [{ action: "test-start", label: "Try again", primary: true }],
    });
    return;
  }
  host.innerHTML = emptyStateHtml({
    eyebrow: "{ Nothing checked yet }",
    title: "Pick an archive to verify.",
    text: "Krat reads every entry and compares it with the checksums stored in the archive. Failures are listed by file. For ZPAQ archives, libzpaq's own -test mode performs the whole-archive check.",
    actions: [{ action: "test-pick", label: "Choose an archive", primary: true }],
  });
}

export function render() {
  syncForm();
  renderInfo();
  renderResult();
}

export async function probeInfo() {
  const s = state.test;
  const path = s.path.trim();
  s.info = null;
  s.infoError = null;
  if (!path) {
    if (state.view === "test") {
      renderInfo();
      syncForm();
    }
    return;
  }
  try {
    const info = await withPasswordPrompt(
      (password) => invoke("list_archive_cmd", { path, password: password || null }),
      {
        get: () => s.password,
        set: (pw) => {
          s.password = pw;
        },
        title: "Password required",
        message: "This archive locks its file list. Enter the password to verify it.",
      }
    );
    if (s.path.trim() !== path) return;
    s.info = info;
  } catch (err) {
    if (s.path.trim() !== path) return;
    if (isPromptCancel(err)) s.password = "";
    else s.infoError = errorMessage(err);
  }
  if (state.view === "test") {
    renderInfo();
    syncForm();
  }
}

export async function runTest() {
  const s = state.test;
  const path = s.path.trim();
  if (!path || s.status === "running") return;
  cancelModeJob("test");
  const jobId = newJobId("test");
  s.status = "running";
  s.error = null;
  s.report = null;
  s.jobId = jobId;
  s.lastProgress = null;
  s.ramForecast = s.info ? await extractForecast(s.info.format) : null;
  state.jobModes.set(jobId, "test");
  startRamPolling();
  if (state.view === "test") render();
  try {
    const report = await invoke("test_archive_cmd", { path, password: s.password || null, jobId });
    if (s.jobId !== jobId) return;
    s.report = report;
    s.status = "done";
    if (!s.info) {
      probeInfo();
    }
  } catch (err) {
    if (s.jobId !== jobId) return;
    const msg = errorMessage(err);
    if (isPasswordMessage(msg)) {
      s.jobId = null;
      state.jobModes.delete(jobId);
      maybeStopRamPolling();
      const pw = await askPassword({
        title: "Password required",
        message: "This archive's contents are encrypted. Enter the password to verify every byte.",
        error: /required/i.test(msg) ? null : msg,
        confirm: "Unlock and verify",
      });
      if (pw === null) {
        s.password = "";
        s.status = "idle";
        if (state.view === "test") render();
        return;
      }
      s.password = pw;
      s.status = "idle";
      if (state.view === "test") render();
      await runTest();
      return;
    }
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
      if (state.view === "test") render();
    }
  }
}

export function openTestFor(path, password = "", autoStart = false) {
  const s = state.test;
  cancelModeJob("test");
  s.path = path;
  s.password = password || "";
  s.info = null;
  s.infoError = null;
  s.status = "idle";
  s.error = null;
  s.report = null;
  s.lastProgress = null;
  s.ramForecast = null;
  nav.go("test");
  if (autoStart) runTest();
  else probeInfo();
}

export function setTestPath(value) {
  state.test.path = value;
  syncForm();
}

export function setTestPassword(value) {
  state.test.password = value;
}

export function onTestPathChange() {
  const s = state.test;
  s.path = s.path.trim();
  s.info = null;
  s.infoError = null;
  s.report = null;
  s.status = "idle";
  s.error = null;
  s.lastProgress = null;
  if (state.view === "test") render();
  probeInfo();
}

export const actions = {
  "test-pick": async () => {
    const path = await invoke("pick_archive");
    if (!path) return;
    const s = state.test;
    cancelModeJob("test");
    s.path = path;
    s.password = "";
    s.info = null;
    s.infoError = null;
    s.status = "idle";
    s.error = null;
    s.report = null;
    s.lastProgress = null;
    s.ramForecast = null;
    if (state.view === "test") render();
    probeInfo();
  },
  "test-start": () => runTest(),
  "test-cancel": () => {
    const s = state.test;
    if (s.status !== "running") return;
    cancelModeJob("test");
    s.status = "cancelled";
    s.error = null;
    if (state.view === "test") render();
  },
  "test-reveal": () => {
    if (state.test.path) revealPath(state.test.path);
  },
};
