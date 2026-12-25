import {
  $,
  state,
  app,
  PRESETS,
  PRESET_ORDER,
  CONFLICT_POLICIES,
  DEFAULT_PREFERENCES,
  normalizePreferences,
  esc,
  errorMessage,
  showToast,
} from "./util.js";
import { pickFolder, finderActionsStatus, setFinderActions } from "./bridge.js";

function finderSupported() {
  return state.caps.platform !== "linux";
}

function isWindowsShell() {
  return state.caps.platform === "windows";
}

function integrationName() {
  return isWindowsShell() ? "Explorer context menu entries" : "Finder Quick Actions";
}

function finderStatusText() {
  const status = state.finderStatus || {};
  if (status.detail) return status.detail;
  if (!finderSupported()) return "Finder Quick Actions and Explorer context menu registration are available on macOS and Windows only.";
  if (isWindowsShell()) {
    return status.installed ? "Both Explorer context menu entries are registered." : "Explorer context menu entries are not registered yet.";
  }
  return status.installed ? "Both Quick Actions are installed." : "Quick Actions are not installed yet.";
}

async function refreshFinderStatus() {
  if (!finderSupported()) {
    state.finderStatus = {
      supported: false,
      installed: false,
      detail: "Finder Quick Actions and Explorer context menu registration are available on macOS and Windows only.",
    };
    return;
  }
  try {
    state.finderStatus = await finderActionsStatus();
  } catch (err) {
    state.finderStatus = { supported: true, installed: false, detail: errorMessage(err) };
  }
  const el = $("#pref-finder-status");
  if (el) el.textContent = finderStatusText();
}

function formHtml() {
  const p = normalizePreferences(state.prefs);
  const presetOptions = PRESET_ORDER.map((id) => {
    const preset = PRESETS[id];
    const unavailable = preset.format === "zpaq" && !state.caps.zpaq;
    return `<option value="${esc(id)}"${p.defaultPreset === id ? " selected" : ""}${unavailable ? " disabled" : ""}>${esc(preset.label)} · ${esc(preset.format.toUpperCase())}${unavailable ? " (not in this build)" : ""}</option>`;
  }).join("");
  const conflictOptions = CONFLICT_POLICIES.map(
    (item) => `<option value="${esc(item.id)}"${p.defaultConflict === item.id ? " selected" : ""}>${esc(item.label)}</option>`
  ).join("");
  const finderBlock = finderSupported()
    ? `<div class="field-block pref-finder-block">
        <label class="check-row"><input type="checkbox" id="pref-finder"${p.finderActions ? " checked" : ""}> ${isWindowsShell() ? "Install Explorer context menu entries" : "Install Finder Quick Actions"}</label>
        <p class="field-hint">${isWindowsShell() ? "Registers “Compress with Krat (.zip)” and “Compress with Krat (.zpaq)” in the Windows Explorer right-click menu for files and folders (HKCU, current user; no admin needed)." : "Adds “Compress with Krat (.zip)” and “Compress with Krat (.zpaq)” to the Finder right-click menu."}</p>
        <p class="field-hint" id="pref-finder-status" role="status">${esc(finderStatusText())}</p>
      </div>`
    : `<div class="field-block pref-finder-block">
        <p class="field-label">Finder Quick Actions / Explorer context menu</p>
        <p class="field-hint">Shell integration is built in for macOS and Windows. On Linux use the packaged desktop and Nautilus scripts.</p>
      </div>`;
  return `<div class="preferences-panel">
    <div class="field-block">
      <label class="field-label" for="pref-dest">Default extraction folder</label>
      <div class="input-row">
        <input id="pref-dest" class="text-input" type="text" spellcheck="false" autocomplete="off" placeholder="Leave empty to extract next to each archive" value="${esc(p.defaultDestination)}">
        <button class="pill pill-sm" type="button" data-action="prefs-pick-dest">Choose folder</button>
        <button class="pill pill-sm" type="button" data-action="prefs-clear-dest">Clear</button>
      </div>
      <p class="field-hint">Used as the starting destination whenever the Extract drawer opens. You can still change it for any extraction.</p>
    </div>
    <div class="field-row">
      <div class="field-block">
        <label class="field-label" for="pref-preset">Default compression preset</label>
        <select id="pref-preset" class="select-input">${presetOptions}</select>
        <p class="field-hint">Pre-selected when you start a new archive from the toolbar or Command menu.</p>
      </div>
      <div class="field-block">
        <label class="field-label" for="pref-conflict">If files already exist</label>
        <select id="pref-conflict" class="select-input">${conflictOptions}</select>
        <p class="field-hint">Default policy for extraction. “Ask me” checks the destination first and asks before writing.</p>
      </div>
    </div>
    <div class="field-block">
      <label class="check-row"><input type="checkbox" id="pref-verify"${p.verifyBeforeExtract ? " checked" : ""}> Verify archive checksums before extracting</label>
      <p class="field-hint">When on, extraction runs the integrity test first and stops if any entry fails. You can still toggle it per extraction.</p>
    </div>
    <div class="field-block">
      <label class="check-row"><input type="checkbox" id="pref-auto-updates"${p.autoCheckUpdates ? " checked" : ""}> Automatically check for updates on launch</label>
      <p class="field-hint">Fetches Krat's <code>update.json</code> manifest from the GitHub repository. No telemetry or archive data is sent; downloads only start when you click “Download update”.</p>
    </div>
    <hr class="hairline">
    ${finderBlock}
    <div class="form-actions">
      <button class="pill pill-primary" type="button" data-action="prefs-save">Save preferences</button>
      <button class="pill" type="button" data-action="prefs-reset">Reset defaults</button>
      <button class="pill" type="button" data-action="drawer-close">Cancel</button>
    </div>
  </div>`;
}

export function renderDrawer() {
  if (state.drawer.type !== "preferences") return;
  app.updateDrawerHeader({ eyebrow: "{ Settings }", title: "Preferences" });
  const host = $("#drawer-body");
  if (!host) return;
  host.innerHTML = formHtml();
  refreshFinderStatus();
}

export function openPreferences() {
  app.openDrawer("preferences");
}

function collectForm() {
  const dest = ($("#pref-dest") && $("#pref-dest").value.trim()) || "";
  const preset = ($("#pref-preset") && $("#pref-preset").value) || DEFAULT_PREFERENCES.defaultPreset;
  const conflict = ($("#pref-conflict") && $("#pref-conflict").value) || DEFAULT_PREFERENCES.defaultConflict;
  const verify = Boolean($("#pref-verify") && $("#pref-verify").checked);
  const finderEl = $("#pref-finder");
  const finderActions = finderEl ? Boolean(finderEl.checked) : Boolean(state.prefs.finderActions);
  const autoEl = $("#pref-auto-updates");
  const autoCheckUpdates = autoEl ? Boolean(autoEl.checked) : Boolean(state.prefs.autoCheckUpdates);
  return normalizePreferences({
    defaultDestination: dest,
    defaultPreset: preset,
    defaultConflict: conflict,
    verifyBeforeExtract: verify,
    finderActions,
    autoCheckUpdates,
  });
}

export const actions = {
  "open-preferences": () => openPreferences(),
  "prefs-pick-dest": async () => {
    const input = $("#pref-dest");
    const start = input && input.value.trim() ? input.value.trim() : state.browser.path || null;
    const folder = await pickFolder(start);
    if (folder && input) input.value = folder;
  },
  "prefs-clear-dest": () => {
    const input = $("#pref-dest");
    if (input) input.value = "";
  },
  "prefs-reset": async () => {
    const host = $("#drawer-body");
    const preset = PRESETS[DEFAULT_PREFERENCES.defaultPreset] ? DEFAULT_PREFERENCES.defaultPreset : "balanced";
    state.prefs = normalizePreferences({ ...DEFAULT_PREFERENCES, defaultPreset: preset });
    if (host) host.innerHTML = formHtml();
    refreshFinderStatus();
    await app.saveUiState(true);
    showToast("Preferences reset to defaults.");
  },
  "prefs-save": async () => {
    const next = collectForm();
    if (next.defaultPreset === "extreme" && !state.caps.zpaq) {
      next.defaultPreset = "balanced";
      showToast("Extreme (ZPAQ) is not available in this build; using Balanced instead.");
    }
    if (finderSupported()) {
      try {
        const status = await setFinderActions(next.finderActions);
        if (status) state.finderStatus = status;
        showToast(
          next.finderActions
            ? `Preferences saved. ${integrationName()} are installed.`
            : `Preferences saved. ${integrationName()} were removed.`
        );
      } catch (err) {
        showToast(`Preferences saved, but ${integrationName().toLowerCase()} could not be updated: ${errorMessage(err)}`);
      }
    } else {
      showToast("Preferences saved.");
    }
    state.prefs = next;
    await app.saveUiState(true);
    app.closeDrawer();
    app.updateChrome();
  },
};
