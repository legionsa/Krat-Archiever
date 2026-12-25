import {
  $,
  state,
  app,
  esc,
  formatBytes,
  errorMessage,
  isCancelledMessage,
  newJobId,
  showToast,
} from "./util.js";
import {
  checkForUpdates,
  downloadUpdate,
  invoke,
  openDownloadedUpdate,
  revealPath,
} from "./bridge.js";
import {
  maybeStopRamPolling,
  progressPanelHtml,
  startRamPolling,
} from "./progress.js";

function formatCheckedAt(iso) {
  if (!iso) return "";
  return String(iso);
}

function sourceLine(result) {
  if (!result || !result.manifestUrl) return "";
  return `<p class="field-hint updater-source">Manifest: <span class="updater-mono">${esc(result.manifestUrl)}</span></p>`;
}

function bodyHtml() {
  const u = state.updates;
  if (u.status === "checking") {
    return `<div class="result-panel">
      <p class="result-kicker">Checking for updates</p>
      <p class="result-big">Checking…</p>
      <p class="result-line">Fetching <span class="updater-mono">update.json</span> from the Krat Archiver GitHub repository.</p>
    </div>`;
  }
  if (u.status === "error") {
    return `<div class="result-panel">
      <p class="result-kicker">Update check failed</p>
      <p class="result-line">${esc(u.error || "Could not check for updates.")}</p>
      <div class="result-actions">
        <button class="pill pill-primary" type="button" data-action="updates-check">Try again</button>
        <button class="pill" type="button" data-action="updates-close">Close</button>
      </div>
    </div>`;
  }
  if (u.status === "downloading") {
    const asset = u.result && u.result.asset;
    const filename = asset ? asset.name : "update";
    return progressPanelHtml({
      mode: "updates",
      kicker: `Downloading update · ${filename}`,
      progress: u.lastProgress,
      cancelAction: "updates-cancel",
      hint: "Krat verifies the package SHA-256 from the GitHub manifest before keeping it.",
    });
  }
  if (u.status === "downloaded") {
    const d = u.download || {};
    const latest = u.result ? u.result.latestVersion : "";
    return `<div class="result-panel">
      <p class="result-kicker">Update downloaded and verified</p>
      <p class="result-big">v${esc(latest)}</p>
      <p class="result-line">The package passed its SHA-256 check and is ready to open.</p>
      <p class="result-line result-dest updater-mono">${esc(d.path || "")}</p>
      <p class="field-hint">SHA-256: <span class="updater-mono">${esc(d.sha256 || "")}</span></p>
      <div class="result-actions">
        <button class="pill pill-primary" type="button" data-action="updates-open">Open installer</button>
        <button class="pill" type="button" data-action="updates-reveal">Reveal in folder</button>
        <button class="pill" type="button" data-action="updates-close">Close</button>
      </div>
    </div>`;
  }
  if (u.status === "available" && u.result) {
    const r = u.result;
    const a = r.asset;
    const size = a && a.size ? ` · ${formatBytes(a.size)}` : "";
    return `<div class="result-panel updater-panel">
      <p class="result-kicker">Update available</p>
      <p class="result-big">v${esc(r.latestVersion)}</p>
      <p class="result-line">You are running v${esc(r.currentVersion)}. The latest release is v${esc(r.latestVersion)}${r.publishedAt ? ` (published ${esc(formatCheckedAt(r.publishedAt))})` : ""}.</p>
      ${r.notes ? `<div class="updater-notes">${esc(r.notes)}</div>` : ""}
      ${a ? `<div class="updater-asset"><span class="field-label">Package for this computer</span><p class="result-line updater-mono">${esc(a.name)}${esc(size)}</p></div>` : ""}
      ${sourceLine(r)}
      <p class="field-hint">The download is saved to Krat’s own application-data update folder (not your Downloads folder, so macOS never asks for folder access) and verified against the SHA-256 in the manifest before you open it. Krat does not install the update silently.</p>
      <div class="result-actions">
        <button class="pill pill-primary" type="button" data-action="updates-download"${a ? "" : " disabled"}>Download update</button>
        <button class="pill" type="button" data-action="updates-check">Check again</button>
        <button class="pill" type="button" data-action="updates-close">Close</button>
      </div>
    </div>`;
  }
  if (u.status === "uptodate" && u.result) {
    return `<div class="result-panel">
      <p class="result-kicker">You're up to date</p>
      <p class="result-big">v${esc(u.result.currentVersion)}</p>
      <p class="result-line">Krat v${esc(u.result.currentVersion)} is the latest release in the repository manifest.</p>
      ${sourceLine(u.result)}
      <div class="result-actions">
        <button class="pill pill-primary" type="button" data-action="updates-check">Check again</button>
        <button class="pill" type="button" data-action="updates-close">Close</button>
      </div>
    </div>`;
  }
  return `<div class="result-panel">
    <p class="result-kicker">Software update</p>
    <p class="result-line">Check the GitHub repository manifest for a newer Krat release.</p>
    <div class="result-actions">
      <button class="pill pill-primary" type="button" data-action="updates-check">Check for updates</button>
      <button class="pill" type="button" data-action="updates-close">Close</button>
    </div>
  </div>`;
}

export function renderDrawer() {
  if (state.drawer.type !== "updates") return;
  app.updateDrawerHeader({ eyebrow: "{ Update }", title: "Software Update" });
  const host = $("#drawer-body");
  if (!host) return;
  host.innerHTML = bodyHtml();
}

async function checkUpdates() {
  const u = state.updates;
  if (u.status === "downloading") return;
  u.status = "checking";
  u.error = null;
  u.download = null;
  if (state.drawer.type === "updates") renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  try {
    const result = await checkForUpdates();
    u.result = result;
    u.status = result.updateAvailable ? "available" : "uptodate";
  } catch (err) {
    u.status = "error";
    u.error = errorMessage(err);
  }
  if (state.drawer.type === "updates") renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
}

async function startDownload() {
  const u = state.updates;
  if (!u.result || !u.result.asset || u.status === "downloading") return;
  const asset = u.result.asset;
  const jobId = newJobId("updates");
  u.status = "downloading";
  u.error = null;
  u.download = null;
  u.jobId = jobId;
  u.lastProgress = null;
  u.ramForecast = null;
  state.jobModes.set(jobId, "updates");
  startRamPolling();
  if (state.drawer.type === "updates") renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  try {
    const download = await downloadUpdate({
      jobId,
      url: asset.url,
      sha256: asset.sha256,
      filename: asset.name,
      expectedSize: asset.size ?? null,
    });
    if (u.jobId !== jobId) return;
    u.download = download;
    u.status = "downloaded";
  } catch (err) {
    if (u.jobId !== jobId) return;
    const msg = errorMessage(err);
    if (isCancelledMessage(msg) || /cancel/i.test(msg)) {
      u.status = "available";
      showToast("Update download cancelled.");
    } else {
      u.status = "error";
      u.error = msg;
    }
  } finally {
    if (u.jobId === jobId) {
      u.jobId = null;
      u.lastProgress = null;
      state.jobModes.delete(jobId);
      maybeStopRamPolling();
      if (state.drawer.type === "updates") renderDrawer();
      app.refreshDrawerBusy();
      app.updateChrome();
    }
  }
}

export function openUpdates() {
  if (state.updates.status === "downloading") {
    app.openDrawer("updates");
    return;
  }
  app.openDrawer("updates");
  checkUpdates();
}

export async function autoCheckUpdates() {
  const u = state.updates;
  if (u.autoChecked || !state.prefs.autoCheckUpdates) return;
  if (state.drawer.type === "updates" || u.status === "downloading" || u.status === "available") return;
  u.autoChecked = true;
  try {
    const result = await checkForUpdates();
    if (result && result.updateAvailable) {
      u.result = result;
      u.status = "available";
      if (state.drawer.type !== "updates") {
        showToast(`Update available: v${result.latestVersion} — Help → Check for Updates…`);
      }
    }
  } catch (err) {
    console.warn("Krat: automatic update check failed", err);
  }
}

export const actions = {
  "updates-check": () => checkUpdates(),
  "updates-download": () => startDownload(),
  "updates-cancel": async () => {
    const jobId = state.updates.jobId;
    if (!jobId) return;
    try {
      await invoke("cancel_job", { jobId });
    } catch {
      /* ignore */
    }
  },
  "updates-open": async () => {
    const download = state.updates.download;
    if (!download) return;
    try {
      await openDownloadedUpdate(download.path);
      showToast("Opened the update installer.");
    } catch (err) {
      showToast(errorMessage(err));
    }
  },
  "updates-reveal": async () => {
    const download = state.updates.download;
    if (download) await revealPath(download.path);
  },
  "updates-close": () => app.closeDrawer(),
};
