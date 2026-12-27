import { IS_TAURI, state, mockListeners, showToast, basename } from "./util.js";
import { mockInvoke } from "./mock.js";

export async function invoke(cmd, args = {}) {
  if (IS_TAURI) return window.__TAURI__.core.invoke(cmd, args);
  return mockInvoke(cmd, args);
}

export async function listen(name, cb) {
  if (IS_TAURI) return window.__TAURI__.event.listen(name, cb);
  const list = mockListeners.get(name) || [];
  list.push(cb);
  mockListeners.set(name, list);
  return () => {};
}

export async function getResource(format, level) {
  const key = `${format}:${level}`;
  if (state.resourceCache.has(key)) return state.resourceCache.get(key);
  const res = await invoke("resource_estimate", { format, level });
  state.resourceCache.set(key, res);
  return res;
}

export async function readDirectory(path) {
  return invoke("read_directory", { path: path || null });
}

export async function pickFiles(startDir) {
  return invoke("pick_files", { startDir: startDir || null });
}

export async function pickFolder(startDir) {
  return invoke("pick_folder", { startDir: startDir || null });
}

export async function pickArchive() {
  return invoke("pick_archive");
}

export async function pickSave(defaultName, extension, startDir) {
  return invoke("pick_save", { defaultName, extension, startDir: startDir || null });
}

export async function takePendingRequest() {
  return invoke("take_pending_request");
}

export async function installFinderActions() {
  return invoke("install_finder_actions");
}

export async function revealPath(path) {
  if (!IS_TAURI) {
    showToast(`Preview: the desktop app would reveal ${basename(path)} in your file manager.`);
    return;
  }
  try {
    await invoke("reveal_path", { path });
  } catch (err) {
    showToast(String(err));
  }
}

export async function loadUiState() {
  return invoke("load_ui_state");
}

export async function saveUiState(stateObj) {
  return invoke("save_ui_state", { state: stateObj });
}

export async function checkConflicts(archive, destination, password, selection) {
  return invoke("check_conflicts_cmd", {
    archive,
    destination,
    password: password || null,
    selection: selection || null,
  });
}

export async function extractAndOpen(archive, entry, password) {
  return invoke("extract_and_open_cmd", {
    archive,
    entry,
    password: password || null,
  });
}

export async function updateArchive(request, jobId) {
  return invoke("update_archive_cmd", { request, jobId });
}

export async function deleteEntries(request, jobId) {
  return invoke("delete_entries_cmd", { request, jobId });
}

export async function renameEntry(request, jobId) {
  return invoke("rename_entry_cmd", { request, jobId });
}

export async function convertArchive(request, jobId) {
  return invoke("convert_archive_cmd", { request, jobId });
}

export async function finderActionsStatus() {
  return invoke("finder_actions_status");
}

export async function setFinderActions(enabled) {
  return invoke("set_finder_actions", { enabled });
}

export async function checkForUpdates() {
  return invoke("check_for_updates_cmd");
}

export async function downloadUpdate(request) {
  return invoke("download_update_cmd", request);
}

export async function openDownloadedUpdate(path) {
  return invoke("open_downloaded_update_cmd", { path });
}

export async function installerIdentity() {
  return invoke("installer_identity_cmd");
}

export async function installerPickImage() {
  return invoke("installer_pick_image_cmd");
}

export async function installerReadImage(path) {
  return invoke("installer_read_image_cmd", { path: path || null });
}

export async function installerEstimate(sources) {
  return invoke("installer_estimate_cmd", { sources: sources || [] });
}

export async function buildInstaller(request, jobId) {
  return invoke("installer_build_cmd", { request, jobId });
}

export async function openInstaller(path) {
  return invoke("installer_open_cmd", { path: path || null });
}

export async function installInstaller(path, destination, acceptTerms, jobId) {
  return invoke("installer_install_cmd", { path, destination, acceptTerms: Boolean(acceptTerms), jobId });
}

export async function pickInstaller() {
  return invoke("pick_installer_cmd");
}

export async function exportInstaller(packagePath, outputPath) {
  return invoke("installer_export_cmd", { packagePath, outputPath });
}

export async function setupNativeDrop(handler) {
  if (!IS_TAURI) return;
  const tauri = window.__TAURI__;
  try {
    const webview =
      (tauri.webview && typeof tauri.webview.getCurrentWebview === "function"
        ? tauri.webview.getCurrentWebview()
        : null) ||
      (tauri.webviewWindow && typeof tauri.webviewWindow.getCurrentWebview === "function"
        ? tauri.webviewWindow.getCurrentWebview()
        : null);
    if (webview && typeof webview.onDragDropEvent === "function") {
      await webview.onDragDropEvent((event) => {
        const payload = event && event.payload ? event.payload : event;
        if (!payload || !payload.type) return;
        if (payload.type === "enter" || payload.type === "over") {
          handler({ phase: "over", paths: payload.paths || [] });
        } else if (payload.type === "drop") {
          handler({ phase: "drop", paths: payload.paths || [] });
        } else if (payload.type === "leave") {
          handler({ phase: "leave", paths: [] });
        }
      });
      return;
    }
  } catch (err) {
    console.warn("Krat: native drag-drop listener unavailable", err);
  }
  try {
    await tauri.event.listen("tauri://drag-enter", () => handler({ phase: "over", paths: [] }));
    await tauri.event.listen("tauri://drag-over", () => handler({ phase: "over", paths: [] }));
    await tauri.event.listen("tauri://drag-drop", (event) =>
      handler({ phase: "drop", paths: (event.payload && event.payload.paths) || [] })
    );
    await tauri.event.listen("tauri://drag-leave", () => handler({ phase: "leave", paths: [] }));
  } catch (err) {
    console.warn("Krat: fallback drag-drop listener unavailable", err);
  }
}
