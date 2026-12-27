import {
  $,
  state,
  app,
  FORMAT_LABEL,
  CONFLICT_POLICIES,
  esc,
  formatBytes,
  formatDate,
  formatMs,
  basename,
  joinPath,
  defaultExtractDest,
  dirname,
  errorMessage,
  isCancelledMessage,
  isPasswordMessage,
  newJobId,
  sortEntries,
  sortHeaderHtml,
  nextSort,
  showToast,
} from "./util.js";
import {
  checkConflicts,
  convertArchive,
  deleteEntries,
  extractAndOpen,
  getResource,
  invoke,
  pickArchive,
  pickFolder,
  pickSave,
  renameEntry,
  revealPath,
} from "./bridge.js";
import { errorPanelHtml, loadingPanelHtml, resultStats, rowIconSvg, warningNotes } from "./ui.js";
import { askPassword, withPasswordPrompt } from "./modal.js";
import {
  cancelModeJob,
  maybeStopRamPolling,
  progressPanelHtml,
  startRamPolling,
  updateProgressUI,
} from "./progress.js";

let previewSeq = 0;
let previewRestoreFocus = null;

function selectable(entry) {
  return !entry.is_dir && !entry.is_symlink && entry.supported !== false;
}

function emptyBatch() {
  return { tasks: [], index: -1, running: false, finished: false, cancelled: false };
}

function extractPreset(format) {
  const map = {
    zip: ["compatible", 6],
    "7z": ["balanced", 6],
    kgb: ["legacy-kgb", 3],
    zpaq: ["extreme", 3],
    rar: ["balanced", 6],
  };
  return map[format] || ["balanced", 6];
}

async function extractForecast(format) {
  const [presetId, level] = extractPreset(format);
  if (presetId === "extreme" && !state.caps.zpaq) return 144;
  try {
    const res = await getResource(format, level);
    return res.extract_mb;
  } catch {
    return 0;
  }
}

function visibleEntries() {
  const info = state.archive.info;
  if (!info) return [];
  const q = state.archive.filter.trim().toLowerCase();
  const filtered = q ? info.entries.filter((entry) => entry.path.toLowerCase().includes(q)) : info.entries;
  const accessors = {
    name: (entry) => entry.path,
    size: (entry) => (entry.is_dir ? 0 : entry.size),
    ratio: (entry) => (entry.is_dir ? 1 : entry.compressed_size != null && entry.size > 0 ? entry.compressed_size / entry.size : 1),
    type: (entry) => (entry.is_dir ? "Folder" : entry.method || "unknown"),
    date: (entry) => entry.modified || 0,
  };
  return sortEntries(filtered, state.archive.sort, accessors);
}

export function archiveActive() {
  return Boolean(state.archive.path);
}

export function isBusy() {
  if (state.drawer.type === "extract") return state.extract.status === "running" || state.extractBatch.running;
  if (state.drawer.type === "test") return state.test.status === "running";
  return false;
}

function resetExtractState() {
  const e = state.extract;
  e.dest = "";
  e.destUserEdited = false;
  e.status = "idle";
  e.error = null;
  e.report = null;
  e.jobId = null;
  e.lastProgress = null;
  e.ramForecast = null;
  e.conflict = state.prefs.defaultConflict || "ask";
  e.activeConflict = null;
  e.conflictSummary = null;
  e.verifyFirst = Boolean(state.prefs.verifyBeforeExtract);
  e.verifyReport = null;
  e.renameTo = "";
}

function resetTestState() {
  const t = state.test;
  t.path = "";
  t.password = "";
  t.info = null;
  t.status = "idle";
  t.error = null;
  t.report = null;
  t.jobId = null;
  t.lastProgress = null;
  t.ramForecast = null;
}

function resetArchiveState() {
  const a = state.archive;
  a.path = "";
  a.password = "";
  a.info = null;
  a.status = "idle";
  a.error = null;
  a.filter = "";
  a.selection = new Set();
  a.failed = new Set();
  a.diagnostic = null;
  resetExtractState();
  resetTestState();
  state.extractBatch = emptyBatch();
  state.preview = { open: false, path: null, entry: null };
  const modal = $("#preview-modal");
  if (modal) modal.hidden = true;
}

export function closeArchive({ silent = false } = {}) {
  const archivePath = state.archive.path;
  cancelModeJob("extract");
  cancelModeJob("test");
  resetArchiveState();
  if (state.drawer.type === "extract" || state.drawer.type === "test") {
    app.closeDrawer();
  }
  if (silent) {
    app.renderList();
    app.updateChrome();
    return;
  }
  const parent = archivePath ? dirname(archivePath) : null;
  (async () => {
    const browser = await import("./browser.js");
    app.renderList();
    app.updateChrome();
    if (parent && parent !== state.browser.path) await browser.browseTo(parent);
    else {
      browser.render();
      app.updateChrome();
    }
  })();
}

async function loadDiagnostic(path) {
  let diag = null;
  try {
    diag = await invoke("diagnose_file", { path });
  } catch {
    diag = null;
  }
  if (state.archive.path === path && state.archive.status === "error") {
    state.archive.diagnostic = diag;
    app.renderList();
    app.updateChrome();
  }
}

export async function openArchiveFromPath(path, { autoExtract = false, keepDrawer = false } = {}) {
  cancelModeJob("extract");
  cancelModeJob("test");
  const a = state.archive;
  a.path = path;
  a.password = "";
  a.info = null;
  a.status = "loading";
  a.error = null;
  a.filter = "";
  a.selection = new Set();
  a.failed = new Set();
  a.diagnostic = null;
  resetExtractState();
  resetTestState();
  if (!keepDrawer && state.drawer.type && state.drawer.type !== "create") {
    app.closeDrawer({ silent: true });
  }
  app.renderList();
  app.updateChrome();
  try {
    const info = await withPasswordPrompt(
      (password) => invoke("list_archive_cmd", { path, password: password || null }),
      {
        get: () => a.password,
        set: (pw) => {
          a.password = pw;
        },
        title: "Password required",
        message: "This archive protects its file list. Enter the password to open it.",
      }
    );
    if (a.path !== path) return;
    a.info = info;
    a.status = "loaded";
    a.selection = new Set(info.entries.filter(selectable).map((entry) => entry.path));
    state.extract.dest = state.prefs.defaultDestination || defaultExtractDest(path);
    state.extract.destUserEdited = false;
    state.extract.conflict = state.prefs.defaultConflict || "ask";
    state.extract.verifyFirst = Boolean(state.prefs.verifyBeforeExtract);
    app.rememberRecent(path);
    app.renderList();
    app.updateChrome();
    if (autoExtract) {
      app.openDrawer("extract");
      await runExtract();
    }
  } catch (err) {
    if (a.path !== path) return;
    const msg = errorMessage(err);
    if (msg === "prompt cancelled") {
      resetArchiveState();
      app.renderList();
      app.updateChrome();
      return;
    }
    a.status = "error";
    a.error = msg;
    a.diagnostic = null;
    app.renderList();
    app.updateChrome();
    loadDiagnostic(path);
  }
}

function ratioLabel(entry) {
  if (entry.is_dir) return "";
  if (entry.size === 0) {
    return entry.compressed_size != null || (state.archive.info && state.archive.info.solid) ? "0%" : "";
  }
  if (entry.compressed_size != null) {
    return `${Math.round((entry.compressed_size / entry.size) * 100)}%`;
  }
  if (state.archive.info && state.archive.info.solid) return "solid";
  return "";
}

function ratioColumnIsSolid() {
  const info = state.archive.info;
  if (!info || !info.solid) return false;
  return info.entries.every((entry) => entry.is_dir || entry.compressed_size == null);
}

function archiveRowsHtml() {
  const info = state.archive.info;
  if (!info) return "";
  const entries = visibleEntries();
  const locked = state.extract.status === "running" && !state.extractBatch.running;
  const solidCol = ratioColumnIsSolid();
  if (!entries.length) {
    const total = info.entries.length;
    const message = total
      ? `No entries match “${esc(state.archive.filter.trim())}”. Clear the filter to see all ${total} entries.`
      : "This archive has no entries.";
    return `<tr><td colspan="6" class="table-empty">${message}</td></tr>`;
  }
  return entries
    .map((entry, rowIndex) => {
      const canSelect = selectable(entry);
      const selected = canSelect && state.archive.selection.has(entry.path);
      const disabled = !canSelect || locked;
      const failed = state.archive.failed.has(entry.path);
      const flags = [];
      if (failed) flags.push('<span class="tag tag-fail">failed</span>');
      if (entry.is_symlink) flags.push('<span class="tag tag-warn">symlink</span>');
      if (entry.encrypted) flags.push('<span class="tag tag-lock">encrypted</span>');
      if (entry.supported === false) flags.push('<span class="tag tag-warn">unsupported</span>');
      const reason = entry.is_symlink
        ? "Symbolic links are rejected by default"
        : entry.supported === false
          ? entry.unsupported_reason || "This entry cannot be extracted"
          : "";
      const checkbox = `<input type="checkbox" data-archive-check="${esc(entry.path)}" aria-label="Select ${esc(entry.path)}"${selected ? " checked" : ""}${disabled ? " disabled" : ""}${reason ? ` title="${esc(reason)}"` : ""} tabindex="-1">`;
      const icon = rowIconSvg({ isDir: entry.is_dir, isSymlink: entry.is_symlink, isArchive: false, name: entry.path });
      const rowClass = [selected ? "selected" : "", failed ? "failed" : ""].filter(Boolean).join(" ");
      return `<tr data-archive-row="${esc(entry.path)}" data-selectable="${canSelect && !locked ? "true" : "false"}" tabindex="${rowIndex === 0 ? "0" : "-1"}"${rowClass ? ` class="${rowClass}"` : ""}>
        <td class="col-check">${checkbox}</td>
        <td><div class="row-name">${icon}<span class="row-text"><span class="row-title${entry.supported === false ? " is-unsupported" : ""}">${esc(entry.path)}</span>${flags.length ? `<span class="row-flags">${flags.join("")}</span>` : ""}</span></div></td>
        <td class="col-size">${entry.is_dir ? "" : esc(formatBytes(entry.size))}</td>
        <td class="col-ratio${solidCol ? " is-solid" : ""}">${esc(ratioLabel(entry))}</td>
        <td class="col-type">${esc(entry.is_dir ? "Folder" : entry.method || "unknown")}</td>
        <td class="col-date">${esc(formatDate(entry.modified))}</td>
      </tr>`;
    })
    .join("");
}

function diagnosticFor(error) {
  const diag = state.archive.diagnostic;
  if (!diag) return "";
  let command = diag.cliTest || diag.cli_test || "";
  if (isPasswordMessage(error || "")) command = `${command} -p '<password>'`;
  else if (!diag.detected) command = diag.cliAnalyze || diag.cli_analyze || command;
  const signature = diag.detected || diag.detectionError || diag.detection_error || "unknown";
  const head = diag.headHex || diag.head_hex || "";
  return `<div class="diagnostic">
    <div class="diag-row"><span class="diag-label">First bytes</span><code class="diag-bytes">${esc(head || "(empty)")}</code></div>
    <div class="diag-row"><span class="diag-label">Signature</span><span>${esc(signature)}</span></div>
    ${diag.extension ? `<div class="diag-row"><span class="diag-label">Extension</span><span>.${esc(diag.extension)} is never trusted on its own</span></div>` : ""}
    <div class="diag-cli"><code>${esc(command)}</code><button class="text-btn" type="button" data-action="copy-cli" data-command="${esc(command)}">Copy command</button></div>
  </div>`;
}

export function renderList() {
  if (!archiveActive()) return;
  const host = $("#list-content");
  if (!host) return;
  const a = state.archive;
  if (a.status === "loading") {
    host.innerHTML = `<div class="list-state">${loadingPanelHtml("Opening archive", "Reading the archive directory and entry table.", a.path)}</div>`;
    return;
  }
  if (a.status === "error" || !a.info) {
    host.innerHTML = `<div class="list-state"><div class="error-panel" role="alert">
      <p class="error-label">Could not open archive</p>
      <h2 class="error-title">That archive did not open.</h2>
      <p class="error-text">${esc(a.error || "Unknown error")}</p>
      ${diagnosticFor(a.error || "")}
      <div class="result-actions">
        <button class="pill pill-primary" type="button" data-action="archive-retry">Try again</button>
        <button class="pill" type="button" data-action="tool-open">Open another archive</button>
        <button class="pill" type="button" data-action="browse-home">Browse home folder</button>
      </div>
    </div></div>`;
    return;
  }
  const info = a.info;
  const selectableEntries = info.entries.filter(selectable);
  const selectedCount = selectableEntries.filter((entry) => a.selection.has(entry.path)).length;
  const allSelected = selectableEntries.length > 0 && selectedCount === selectableEntries.length;
  const someSelected = selectedCount > 0 && !allSelected;
  const sort = a.sort;
  host.innerHTML = `<table class="file-table" aria-label="Archive entries">
    <thead>
      <tr>
        <th class="col-check"><input type="checkbox" id="archive-select-all" aria-label="Select all extractable entries"${allSelected ? " checked" : ""}${someSelected ? ' data-indeterminate="true"' : ""}></th>
        ${sortHeaderHtml({ scope: "archive", key: "name", label: "Name", sort })}
        ${sortHeaderHtml({ scope: "archive", key: "size", label: "Size", alignRight: true, sort })}
        ${sortHeaderHtml({ scope: "archive", key: "ratio", label: "Ratio", alignRight: true, sort })}
        ${sortHeaderHtml({ scope: "archive", key: "type", label: "Type", sort })}
        ${sortHeaderHtml({ scope: "archive", key: "date", label: "Date modified", sort })}
      </tr>
    </thead>
    <tbody>${archiveRowsHtml()}</tbody>
  </table>`;
  const selectAll = $("#archive-select-all");
  if (selectAll && someSelected) selectAll.indeterminate = true;
}

export function syncSelectionDom() {
  const a = state.archive;
  const info = a.info;
  if (!info) return;
  for (const row of document.querySelectorAll("[data-archive-row]")) {
    const path = row.dataset.archiveRow;
    const selected = a.selection.has(path) && row.dataset.selectable === "true";
    row.classList.toggle("selected", selected);
    const box = row.querySelector("[data-archive-check]");
    if (box) box.checked = selected;
  }
  const selectableEntries = info.entries.filter(selectable);
  const count = selectableEntries.filter((entry) => a.selection.has(entry.path)).length;
  const selectAll = $("#archive-select-all");
  if (selectAll) {
    selectAll.checked = count > 0 && count === selectableEntries.length;
    selectAll.indeterminate = count > 0 && count < selectableEntries.length;
  }
  updateExtractControls();
  app.updateChrome();
}

export function toggleSelection(path, force) {
  const info = state.archive.info;
  if (!info || (state.extract.status === "running" && !state.extractBatch.running)) return;
  const entry = info.entries.find((item) => item.path === path);
  if (!entry || !selectable(entry)) return;
  const next = typeof force === "boolean" ? force : !state.archive.selection.has(path);
  if (next) state.archive.selection.add(path);
  else state.archive.selection.delete(path);
  syncSelectionDom();
}

export function toggleSelectAll(checked) {
  const info = state.archive.info;
  if (!info || (state.extract.status === "running" && !state.extractBatch.running)) return;
  state.archive.selection = checked
    ? new Set(info.entries.filter(selectable).map((entry) => entry.path))
    : new Set();
  syncSelectionDom();
}

export function setFilter(value) {
  state.archive.filter = value;
  renderList();
  app.updateChrome();
}

export function retryOpen() {
  if (state.archive.path) openArchiveFromPath(state.archive.path);
}

function selectedFileEntries() {
  const info = state.archive.info;
  if (!info) return [];
  return info.entries.filter((entry) => selectable(entry) && state.archive.selection.has(entry.path));
}

function selectedCount() {
  return selectedFileEntries().length;
}

function selectedPaths() {
  const info = state.archive.info;
  if (!info) return [];
  return info.entries
    .filter((entry) => state.archive.selection.has(entry.path))
    .map((entry) => entry.path);
}

export async function deleteSelectedEntries() {
  const paths = selectedPaths();
  if (!paths.length) {
    showToast("Select one or more entries to delete.");
    return;
  }
  if (!window.confirm(`Delete ${paths.length} selected entr${paths.length === 1 ? "y" : "ies"} from the archive?`)) {
    return;
  }
  const jobId = newJobId();
  try {
    await deleteEntries(
      {
        archive: state.archive.path,
        entries: paths,
        password: state.archive.password || null,
      },
      jobId,
    );
    showToast(`Deleted ${paths.length} entr${paths.length === 1 ? "y" : "ies"}.`);
    await openArchiveFromPath(state.archive.path, { keepDrawer: true });
  } catch (err) {
    showToast(errorMessage(err));
  }
}

export async function renameSelectedEntry() {
  const paths = selectedPaths();
  if (paths.length !== 1) {
    showToast("Select exactly one entry to rename.");
    return;
  }
  const from = paths[0];
  const to = window.prompt("New archive path", from);
  if (!to || to === from) return;
  const jobId = newJobId();
  try {
    await renameEntry(
      {
        archive: state.archive.path,
        from,
        to,
        password: state.archive.password || null,
      },
      jobId,
    );
    showToast(`Renamed ${from} → ${to}.`);
    await openArchiveFromPath(state.archive.path, { keepDrawer: true });
  } catch (err) {
    showToast(errorMessage(err));
  }
}

export async function convertCurrentArchive() {
  if (!state.archive.path) return;
  const stem = basename(state.archive.path).replace(/\.[^.]+$/, "");
  const destination = await pickSave(`${stem}.7z`, "7z", dirname(state.archive.path));
  if (!destination) return;
  const jobId = newJobId();
  try {
    await convertArchive(
      {
        source: state.archive.path,
        destination,
        sourcePassword: state.archive.password || null,
      },
      jobId,
    );
    showToast(`Converted to ${basename(destination)}.`);
  } catch (err) {
    showToast(errorMessage(err));
  }
}

function extractBlocker() {
  if (!selectedCount()) return "Select entries in the list first.";
  if (!state.extract.dest || !state.extract.dest.trim()) return "Choose an output folder.";
  return "";
}

function updateExtractControls() {
  if (state.drawer.type !== "extract") return;
  const countEl = document.querySelector("[data-extract-count]");
  const info = state.archive.info;
  const total = info ? info.entries.filter(selectable).length : 0;
  const chosen = selectedFileEntries();
  const count = chosen.length;
  if (countEl) {
    countEl.innerHTML = `<span><strong>${count}</strong> of <strong>${total}</strong> extractable entries selected</span>`;
  }
  const renameWrap = document.querySelector("[data-extract-rename]");
  if (renameWrap) {
    const single = count === 1;
    renameWrap.hidden = !single;
    if (single) {
      const input = renameWrap.querySelector("input");
      if (input) input.placeholder = basename(chosen[0].path);
    } else if (state.extract.renameTo) {
      state.extract.renameTo = "";
      const input = renameWrap.querySelector("input");
      if (input) input.value = "";
    }
  }
  const start = $("#extract-start");
  const block = extractBlocker();
  if (start) {
    start.disabled = Boolean(block);
    start.textContent =
      count === total && total > 0
        ? `Extract all ${count} files`
        : count
          ? `Extract ${count} file${count === 1 ? "" : "s"}`
          : "Extract files";
  }
  const blockerEl = $("#extract-blocker");
  if (blockerEl) blockerEl.textContent = block || "";
}

function unsupportedBoxHtml() {
  const info = state.archive.info;
  if (!info) return "";
  const unsupported = info.entries.filter((entry) => entry.supported === false);
  if (!unsupported.length) return "";
  return `<div class="unsupported-box" role="status">
    <h3>${unsupported.length} member${unsupported.length === 1 ? "" : "s"} cannot be extracted in this build</h3>
    <ul>${unsupported
      .map((entry) => `<li><span class="unsupported-path">${esc(entry.path)}</span> ${esc(entry.unsupported_reason || "unsupported feature")}</li>`)
      .join("")}</ul>
  </div>`;
}

function extractIdleHtml() {
  const a = state.archive;
  const info = a.info;
  const e = state.extract;
  const tags = [
    `<span class="tag">${esc(info.format_label || FORMAT_LABEL[info.format] || info.format)}</span>`,
    `<span class="tag">${esc(formatBytes(info.archive_size))}</span>`,
  ];
  if (info.solid) tags.push('<span class="tag tag-muted">solid</span>');
  if (info.encrypted) tags.push(`<span class="tag tag-lock">${a.password ? "password set" : "encrypted"}</span>`);
  return `<div class="field-block">
      <span class="field-label">Archive</span>
      <div class="result-line result-dest">${esc(a.path)}</div>
      <div class="entry-flags">${tags.join("")}</div>
    </div>
    ${unsupportedBoxHtml()}
    <div class="field-block">
      <label class="field-label" for="extract-dest">Extract to</label>
      <div class="input-row">
        <input id="extract-dest" class="text-input" type="text" spellcheck="false" autocomplete="off" placeholder="Choose an output folder" value="${esc(e.dest)}">
        <button class="pill pill-sm" type="button" data-action="extract-pick-dest">Choose folder</button>
      </div>
      ${e.destUserEdited ? "" : `<p class="field-hint">${state.prefs.defaultDestination ? "Default folder from Preferences. Edit it or choose a folder to override." : "Suggested next to the archive. Edit it or choose a folder to override."}</p>`}
    </div>
    <div class="field-block">
      <label class="field-label" for="extract-conflict">If files already exist</label>
      <select id="extract-conflict" class="select-input">
        ${CONFLICT_POLICIES.map((item) => `<option value="${esc(item.id)}"${e.conflict === item.id ? " selected" : ""}>${esc(item.label)}</option>`).join("")}
      </select>
      <p class="field-hint">${esc((CONFLICT_POLICIES.find((item) => item.id === e.conflict) || CONFLICT_POLICIES[3]).hint)}</p>
    </div>
    <div class="field-block">
      <label class="field-label" for="extract-password">Archive password <span class="field-hint-inline">${info.encrypted ? "required" : "if needed"}</span></label>
      <input id="extract-password" class="text-input" type="password" autocomplete="current-password" placeholder="${info.encrypted ? "Enter the archive password" : "Enter a password only if the archive is encrypted"}" value="${esc(a.password || "")}">
      <p class="field-hint">${info.encrypted ? "This archive is encrypted. Enter its password before extracting, or Krat will prompt when it is needed." : "Leave empty unless this archive needs a password. Krat also prompts automatically if encryption is detected during extraction."}</p>
    </div>
    <div class="field-block" data-extract-rename>
      <label class="field-label" for="extract-rename">Extract as <span class="field-hint-inline">one selected file</span></label>
      <input id="extract-rename" class="text-input" type="text" spellcheck="false" autocomplete="off" placeholder="Keep original name" value="${esc(e.renameTo)}">
      <p class="field-hint">Optional new file name inside the same extracted folder.</p>
    </div>
    <div class="summary-line" data-extract-count></div>
    <label class="check-row"><input type="checkbox" id="extract-verify-first"${e.verifyFirst ? " checked" : ""}> Test archive checksums before extracting</label>
    <p class="field-hint">With this on, Krat runs the integrity check first and stops if any entry fails. Files are staged to a temp name and moved into place only after their CRC matches. Absolute paths, <code>..</code> traversal, symlinks and expansion bombs are rejected.</p>
    ${warningNotes(info.warnings)}
    <div class="form-actions">
      <button class="pill pill-primary" type="button" id="extract-start" data-action="extract-start">Extract files</button>
      <span class="field-hint" id="extract-blocker"></span>
    </div>`;
}

function extractResultHtml(report) {
  return `<div class="result-panel">
    <p class="result-kicker">Extraction complete</p>
    <p class="result-big">${report.files_extracted} file${report.files_extracted === 1 ? "" : "s"}</p>
    <p class="result-line result-dest">${esc(report.dest)}</p>
    ${resultStats([
      { value: formatBytes(report.bytes_written), label: "written" },
      { value: `${report.dirs_created} folders`, label: "created or matched" },
      { value: `${report.entries_skipped} skipped`, label: "not selected or conflict-skipped" },
      { value: formatMs(report.elapsed_ms), label: "elapsed" },
    ])}
    ${warningNotes(report.warnings)}
    <div class="result-actions">
      <button class="pill pill-primary" type="button" data-action="extract-reveal">Reveal output folder</button>
      <button class="pill" type="button" data-action="extract-done">Done</button>
    </div>
  </div>`;
}

function queueListHtml(tasks, { revealAction = null } = {}) {
  if (!tasks.length) return "";
  const marks = { pending: "·", loading: "…", running: ">", done: "✓", failed: "!", cancelled: "×" };
  return `<div class="queue-list">${tasks
    .map((task, index) => {
      const label = basename(task.path || task.label || task.source || task.dest || "task");
      const mark = marks[task.status] || "·";
      let detail = "";
      if (task.status === "done") {
        if (task.files != null) detail = `${task.files} files · ${formatBytes(task.bytes || 0)} → ${task.dest || ""}`;
        else detail = task.dest || "";
      } else if (task.status === "failed") {
        detail = "";
      } else if (task.status === "running") {
        detail = task.dest || "";
      } else if (task.status === "loading") {
        detail = "Opening archive…";
      }
      const reveal =
        revealAction && task.status === "done" && task.dest
          ? `<button class="text-btn" type="button" data-action="${revealAction}" data-index="${index}">Reveal</button>`
          : "";
      return `<div class="queue-item ${esc(task.status)}">
        <span class="queue-mark" aria-hidden="true">${mark}</span>
        <div class="queue-body">
          <span class="queue-label">${esc(label)}</span>
          ${detail ? `<span class="queue-detail">${esc(detail)}</span>` : ""}
          ${task.error ? `<span class="queue-error">${esc(task.error)}</span>` : ""}
        </div>
        ${reveal}
      </div>`;
    })
    .join("")}</div>`;
}

function renderExtractBatchDrawer() {
  const host = $("#drawer-body");
  if (!host) return;
  const batch = state.extractBatch;
  const tasks = batch.tasks;
  const done = tasks.filter((t) => t.status === "done");
  const failed = tasks.filter((t) => t.status === "failed");
  app.updateDrawerHeader({
    eyebrow: "{ Extract }",
    title: batch.running ? "Extracting archives" : "Batch extraction",
  });
  if (batch.running) {
    const task = tasks[batch.index] || tasks[0];
    const total = tasks.length;
    const info = state.archive.info;
    const zpaq = info && info.format === "zpaq";
    const current = `${batch.index + 1} of ${total} · ${basename(task ? task.path : "")}`;
    host.innerHTML =
      progressPanelHtml({
        mode: "extract",
        kicker: `Extracting ${current}`,
        progress: state.extract.lastProgress,
        cancelAction: "extract-cancel",
        hint: zpaq ? "libzpaq decodes the JIDAC stream in one pass. The bar updates when the pass finishes; Cancel stops the batch." : null,
      }) + queueListHtml(tasks);
    if (state.extract.lastProgress) updateProgressUI("extract", state.extract.lastProgress);
    return;
  }
  const lastDone = [...tasks].reverse().find((task) => task.status === "done" && task.dest);
  const totalFiles = done.reduce((sum, task) => sum + (task.files || 0), 0);
  const totalBytes = done.reduce((sum, task) => sum + (task.bytes || 0), 0);
  host.innerHTML = `<div class="result-panel">
    <p class="result-kicker">${failed.length ? "Batch extraction finished with problems" : "Batch extraction complete"}</p>
    <p class="result-big">${done.length} of ${tasks.length}</p>
    <p class="result-line">Archives were extracted to folders next to each original file.${done.length < tasks.length ? " Cancelled or failed archives were skipped." : ""}</p>
    ${resultStats([
      { value: `${done.length}`, label: "archives extracted" },
      { value: `${totalFiles} files`, label: "written" },
      { value: formatBytes(totalBytes), label: "total bytes" },
      { value: `${failed.length}`, label: "failed" },
    ])}
    ${queueListHtml(tasks, { revealAction: "extract-batch-reveal" })}
    <div class="result-actions">
      ${lastDone ? '<button class="pill pill-primary" type="button" data-action="extract-batch-reveal-last">Reveal last output</button>' : ""}
      <button class="pill" type="button" data-action="extract-done">Done</button>
    </div>
  </div>`;
}

export function renderExtractDrawer() {
  if (state.drawer.type !== "extract") return;
  const batch = state.extractBatch;
  if (batch.tasks.length && (batch.running || batch.finished)) {
    renderExtractBatchDrawer();
    return;
  }
  app.updateDrawerHeader({ eyebrow: "{ Extract }", title: "Extract archive" });
  const host = $("#drawer-body");
  if (!host) return;
  const e = state.extract;
  if (e.status === "running") {
    const zpaq = state.archive.info && state.archive.info.format === "zpaq";
    host.innerHTML = progressPanelHtml({
      mode: "extract",
      kicker: e.verifying ? "Verifying before extraction" : "Extracting archive",
      progress: e.lastProgress,
      cancelAction: "extract-cancel",
      hint: zpaq ? "libzpaq decodes the JIDAC stream in one pass. The bar updates when the pass finishes; Cancel is checked around the call." : null,
    });
    if (e.lastProgress) updateProgressUI("extract", e.lastProgress);
    return;
  }
  if (e.status === "conflict") {
    const cs = e.conflictSummary || { count: 0, total_files: 0, sample: [] };
    host.innerHTML = `<div class="result-panel conflict-panel">
      <p class="result-kicker">Existing files found</p>
      <p class="result-big">${cs.count}</p>
      <p class="result-line">${cs.count} of ${cs.total_files} selected file${cs.total_files === 1 ? "" : "s"} already exist in <span class="result-dest">${esc(e.dest)}</span>.</p>
      ${cs.sample && cs.sample.length ? `<ul class="conflict-list">${cs.sample.map((name) => `<li>${esc(name)}</li>`).join("")}${cs.count > cs.sample.length ? `<li>… and ${cs.count - cs.sample.length} more</li>` : ""}</ul>` : ""}
      <p class="field-hint">Choose how Krat should handle these existing files for this extraction.</p>
      <div class="result-actions">
        <button class="pill pill-primary" type="button" data-action="extract-conflict-overwrite">Overwrite existing</button>
        <button class="pill" type="button" data-action="extract-conflict-skip">Skip existing</button>
        <button class="pill" type="button" data-action="extract-conflict-rename">Keep both (rename new)</button>
        <button class="pill" type="button" data-action="extract-conflict-cancel">Cancel</button>
      </div>
    </div>`;
    return;
  }
  if (e.status === "verify-failed") {
    const failures = (e.verifyReport && e.verifyReport.failures) || [];
    host.innerHTML = errorPanelHtml({
      label: "Verification failed",
      title: "Krat stopped before extracting.",
      message: `${failures.length} problem${failures.length === 1 ? "" : "s"} found. Nothing was extracted.\n\n${failures.join("\n")}`,
      actions: [
        { action: "extract-ignore-verify", label: "Extract anyway", primary: true },
        { action: "extract-reset", label: "Back to entries" },
      ],
    });
    return;
  }
  if (e.status === "done" && e.report) {
    host.innerHTML = extractResultHtml(e.report);
    return;
  }
  if (e.status === "cancelled") {
    host.innerHTML = errorPanelHtml({
      label: "Cancelled",
      title: "Extraction cancelled.",
      message: "Krat removed the file that was mid-extraction. Files already moved into place stay where they are.",
      actions: [
        { action: "extract-start", label: "Extract again", primary: true },
        { action: "extract-reset", label: "Back to entries" },
      ],
    });
    return;
  }
  if (e.status === "error") {
    host.innerHTML = errorPanelHtml({
      label: "Extraction failed",
      title: "The current file was not written.",
      message: e.error || "Unknown error",
      actions: [
        { action: "extract-start", label: "Try again", primary: true },
        { action: "extract-reset", label: "Back to entries" },
      ],
    });
    return;
  }
  host.innerHTML = extractIdleHtml();
  updateExtractControls();
}

function applyTestFailures(report) {
  const failed = new Set();
  const info = state.archive.info;
  if (info && report && Array.isArray(report.failures)) {
    for (const failure of report.failures) {
      const match = info.entries.find((entry) => String(failure).startsWith(`${entry.path}:`));
      if (match) failed.add(match.path);
    }
  }
  state.archive.failed = failed;
}

export async function runExtract() {
  const e = state.extract;
  const a = state.archive;
  if (!a.info || e.status === "running") return;
  const inBatch = state.extractBatch.running;
  if (!inBatch && state.drawer.type !== "extract") app.openDrawer("extract");
  const dest = (e.dest || (inBatch ? defaultExtractDest(a.path) : "")).trim();
  if (!dest) {
    renderExtractDrawer();
    return;
  }
  if (!inBatch && !selectedCount()) {
    renderExtractDrawer();
    return;
  }
  let policy = e.activeConflict || (e.conflict === "ask" ? null : e.conflict) || "overwrite";
  if (!inBatch && e.conflict === "ask" && !e.activeConflict) {
    const fileEntries = selectedFileEntries();
    const selectionPaths = fileEntries.map((entry) => entry.path);
    let summary = { count: 0, total_files: selectionPaths.length, sample: [] };
    try {
      summary = await checkConflicts(a.path, dest, a.password || null, selectionPaths);
    } catch (err) {
      const msg = errorMessage(err);
      if (isPasswordMessage(msg)) {
        // Password handling happens in the main extraction path below.
      } else {
        e.status = "error";
        e.error = msg;
        if (state.drawer.type === "extract") renderExtractDrawer();
        app.updateChrome();
        return;
      }
    }
    if (summary && summary.count > 0) {
      e.status = "conflict";
      e.conflictSummary = summary;
      if (state.drawer.type === "extract") renderExtractDrawer();
      app.updateChrome();
      return;
    }
    policy = "overwrite";
  }
  e.conflictSummary = null;
  cancelModeJob("extract");
  const jobId = newJobId("extract");
  const verifyFirst = e.verifyFirst && !inBatch;
  e.status = "running";
  e.error = null;
  e.report = null;
  e.verifyReport = null;
  e.verifying = verifyFirst;
  e.jobId = jobId;
  e.lastProgress = null;
  e.ramForecast = await extractForecast(a.info.format);
  state.jobModes.set(jobId, "extract");
  startRamPolling();
  if (state.drawer.type !== "extract") app.openDrawer("extract");
  else renderExtractDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  app.renderList();
  const single = inBatch ? null : selectedFileEntries()[0] || null;
  const renameTo = single ? (e.renameTo || "").trim() : "";
  try {
    if (verifyFirst) {
      const testReport = await invoke("test_archive_cmd", {
        path: a.path,
        password: a.password || null,
        jobId,
      });
      if (e.jobId !== jobId) return;
      applyTestFailures(testReport);
      if (!testReport.ok) {
        e.status = "verify-failed";
        e.verifyReport = testReport;
        e.verifying = false;
        return;
      }
      e.verifying = false;
      e.lastProgress = null;
      if (state.drawer.type === "extract") renderExtractDrawer();
      app.renderList();
    }
    const selection = inBatch ? new Set(a.info.entries.filter(selectable).map((entry) => entry.path)) : new Set(a.selection);
    const fileEntries = a.info.entries.filter(selectable);
    const allSelected = selection.size === fileEntries.length && fileEntries.length > 0;
    for (const entry of a.info.entries) {
      if (!entry.is_dir) continue;
      const prefix = `${entry.path.replace(/\/+$/, "")}/`;
      if (allSelected || Array.from(selection).some((path) => path.startsWith(prefix))) selection.add(entry.path);
    }
    const request = {
      archive: a.path,
      destination: dest,
      password: a.password || null,
      selection: Array.from(selection),
      overwrite: policy === "overwrite",
      conflict: policy,
      allowSymlinks: false,
    };
    const report = await invoke("extract_archive_cmd", { request, jobId });
    if (e.jobId !== jobId) return;
    if (single && renameTo) {
      const original = joinPath(dest, single.path);
      try {
        await invoke("rename_file", { from: original, newName: renameTo });
      } catch (err) {
        report.warnings = [...(report.warnings || []), `Extracted with the original name: ${errorMessage(err)}`];
      }
    }
    e.report = report;
    e.status = "done";
  } catch (err) {
    if (e.jobId !== jobId) return;
    const msg = errorMessage(err);
    if (isPasswordMessage(msg)) {
      e.jobId = null;
      state.jobModes.delete(jobId);
      maybeStopRamPolling();
      const pw = await askPassword({
        title: "Password required",
        message: "This archive's contents are encrypted. Enter the password to extract.",
        error: /required/i.test(msg) ? null : msg,
        confirm: "Unlock and extract",
      });
      if (pw === null) {
        a.password = "";
        e.status = "idle";
        e.verifying = false;
        if (state.drawer.type === "extract") renderExtractDrawer();
        app.refreshDrawerBusy();
        app.updateChrome();
        return;
      }
      a.password = pw;
      e.status = "idle";
      e.verifying = false;
      if (state.drawer.type === "extract") renderExtractDrawer();
      await runExtract();
      return;
    }
    if (isCancelledMessage(msg)) {
      e.status = "cancelled";
      e.error = null;
    } else {
      e.status = "error";
      e.error = msg;
    }
    e.verifying = false;
  } finally {
    if (e.jobId === jobId) {
      e.jobId = null;
      e.activeConflict = null;
      state.jobModes.delete(jobId);
      maybeStopRamPolling();
      if (state.drawer.type === "extract") renderExtractDrawer();
      app.refreshDrawerBusy();
      app.updateChrome();
      app.renderList();
    }
  }
}

export function cancelExtract() {
  const batch = state.extractBatch;
  if (batch.running) {
    cancelModeJob("extract");
    batch.cancelled = true;
    batch.running = false;
    batch.finished = true;
    for (const task of batch.tasks) {
      if (task.status === "running" || task.status === "loading") task.status = "cancelled";
      else if (task.status === "pending") task.status = "cancelled";
    }
    state.extract.status = "idle";
    state.extract.error = null;
    state.extract.jobId = null;
    state.extract.verifying = false;
    if (state.drawer.type === "extract") renderExtractDrawer();
    app.refreshDrawerBusy();
    app.updateChrome();
    app.renderList();
    return;
  }
  const e = state.extract;
  if (e.status !== "running") return;
  cancelModeJob("extract");
  e.status = "cancelled";
  e.error = null;
  e.verifying = false;
  if (state.drawer.type === "extract") renderExtractDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  app.renderList();
}

export function startExtractBatch(paths) {
  const list = (paths || []).filter(Boolean);
  if (!list.length) return;
  const batch = state.extractBatch;
  if (!batch.running) {
    state.extractBatch = emptyBatch();
  }
  const target = state.extractBatch;
  for (const path of list) {
    target.tasks.push({
      path,
      dest: defaultExtractDest(path),
      status: "pending",
      files: 0,
      bytes: 0,
      error: null,
    });
  }
  if (!target.running) {
    target.running = true;
    target.finished = false;
    target.cancelled = false;
    target.index = -1;
    app.openDrawer("extract");
    runBatchNext();
  } else if (state.drawer.type === "extract") {
    renderExtractDrawer();
  }
}

function finishBatch() {
  const batch = state.extractBatch;
  batch.running = false;
  batch.finished = true;
  state.extract.status = "idle";
  state.extract.jobId = null;
  state.extract.error = null;
  state.extract.verifying = false;
  if (state.drawer.type === "extract") renderExtractDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  app.renderList();
}

async function runBatchNext() {
  const batch = state.extractBatch;
  if (batch.cancelled) {
    finishBatch();
    return;
  }
  const nextIndex = batch.index + 1;
  if (nextIndex >= batch.tasks.length) {
    finishBatch();
    return;
  }
  batch.index = nextIndex;
  const task = batch.tasks[nextIndex];
  task.status = "loading";
  task.error = null;
  if (state.drawer.type !== "extract") app.openDrawer("extract");
  else renderExtractDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  await openArchiveFromPath(task.path, { keepDrawer: true });
  if (batch.cancelled) {
    if (task.status === "loading" || task.status === "running") task.status = "cancelled";
    return;
  }
  if (state.archive.status !== "loaded" || state.archive.path !== task.path || !state.archive.info) {
    task.status = "failed";
    const archiveError = state.archive.error || (state.archive.status === "idle" ? "Password prompt cancelled" : "Archive could not be opened");
    const unsupported = state.archive.info && state.archive.info.entries.filter((e) => e.supported === false).length;
    task.error = unsupported ? `${archiveError} (${unsupported} unsupported entries)` : archiveError;
    await runBatchNext();
    return;
  }
  state.extract.dest = defaultExtractDest(task.path);
  state.extract.destUserEdited = false;
  state.extract.status = "idle";
  state.extract.error = null;
  state.extract.report = null;
  const prefConflict = state.prefs.defaultConflict || "ask";
  state.extract.conflict = prefConflict === "ask" ? "rename" : prefConflict;
  state.extract.activeConflict = null;
  state.extract.conflictSummary = null;
  state.extract.verifyFirst = Boolean(state.prefs.verifyBeforeExtract);
  state.extract.verifyReport = null;
  state.extract.renameTo = "";
  task.status = "running";
  if (state.drawer.type !== "extract") app.openDrawer("extract");
  else renderExtractDrawer();
  await runExtract();
  if (batch.cancelled) {
    if (task.status === "running" || task.status === "loading") task.status = "cancelled";
    return;
  }
  if (state.extract.status === "done" && state.extract.report) {
    task.status = "done";
    task.files = state.extract.report.files_extracted;
    task.bytes = state.extract.report.bytes_written;
    task.dest = state.extract.report.dest;
  } else {
    task.status = "failed";
    task.error = state.extract.error || "Extraction did not complete";
  }
  await runBatchNext();
}

function testResultHtml(report) {
  const ok = Boolean(report.ok);
  const failures = report.failures || [];
  const count = Number(report.files_checked) || 0;
  const line = ok
    ? `${count} file${count === 1 ? "" : "s"} checked, ${formatBytes(report.bytes_verified)} read and verified in ${formatMs(report.elapsed_ms)}.`
    : `${failures.length} problem${failures.length === 1 ? "" : "s"} found across ${count} checked file${count === 1 ? "" : "s"}. Failures are flagged in the list.`;
  return `<div class="result-panel">
    <p class="result-kicker">Verification result</p>
    <p class="result-big ${ok ? "result-ok" : "result-failed"}">${ok ? "OK" : "FAILED"}</p>
    <p class="result-line">${esc(line)}</p>
    ${failures.length ? `<ul class="test-failures">${failures.map((failure) => `<li>${esc(failure)}</li>`).join("")}</ul>` : ""}
    ${resultStats([
      { value: `${count}`, label: "files checked" },
      { value: formatBytes(report.bytes_verified), label: "bytes verified" },
      { value: formatMs(report.elapsed_ms), label: "elapsed" },
    ])}
    <div class="result-actions">
      <button class="pill pill-primary" type="button" data-action="test-start">Verify again</button>
      <button class="pill" type="button" data-action="test-reveal">Reveal archive</button>
      <button class="pill" type="button" data-action="test-done">Done</button>
    </div>
  </div>`;
}

export function renderTestDrawer() {
  if (state.drawer.type !== "test") return;
  app.updateDrawerHeader({ eyebrow: "{ Verify }", title: "Test archive" });
  const host = $("#drawer-body");
  if (!host) return;
  const t = state.test;
  const a = state.archive;
  const meta = a.info
    ? `<div class="field-block">
        <span class="field-label">Archive</span>
        <div class="result-line result-dest">${esc(t.path)}</div>
        <div class="summary-line"><span><strong>${esc(a.info.format_label || FORMAT_LABEL[a.info.format] || a.info.format)}</strong></span><span><strong>${a.info.entries.filter((entry) => !entry.is_dir).length}</strong> files</span><span><strong>${esc(formatBytes(a.info.archive_size))}</strong> archive</span>${a.info.encrypted ? '<span class="tag tag-lock">encrypted</span>' : ""}</div>
      </div>
      <div class="field-block">
        <label class="field-label" for="test-password">Archive password <span class="field-hint-inline">${a.info.encrypted ? "required" : "if needed"}</span></label>
        <input id="test-password" class="text-input" type="password" autocomplete="current-password" placeholder="${a.info.encrypted ? "Enter the archive password" : "Enter a password only if the archive is encrypted"}" value="${esc(t.password || a.password || "")}">
        <p class="field-hint">${a.info.encrypted ? "Enter the password before verifying so Krat can decrypt every entry." : "Leave empty unless this archive needs a password. Krat prompts if verification hits encryption."}</p>
      </div>`
    : "";
  if (t.status === "running") {
    const zpaq = a.info && a.info.format === "zpaq";
    host.innerHTML =
      meta +
      progressPanelHtml({
        mode: "test",
        kicker: "Verifying archive",
        progress: t.lastProgress,
        cancelAction: "test-cancel",
        hint: zpaq ? "libzpaq verifies the JIDAC stream in one pass with its own -test mode. The bar updates when the pass finishes." : null,
      });
    if (t.lastProgress) updateProgressUI("test", t.lastProgress);
    return;
  }
  if (t.status === "done" && t.report) {
    host.innerHTML = meta + testResultHtml(t.report);
    return;
  }
  if (t.status === "cancelled") {
    host.innerHTML =
      meta +
      errorPanelHtml({
        label: "Cancelled",
        title: "Verification cancelled.",
        message: "Nothing was written to disk. Run it again whenever you like.",
        actions: [
          { action: "test-start", label: "Verify again", primary: true },
          { action: "test-reset", label: "Back" },
        ],
      });
    return;
  }
  if (t.status === "error") {
    host.innerHTML =
      meta +
      errorPanelHtml({
        label: "Verification did not run",
        title: "Krat could not verify that archive.",
        message: t.error || "Unknown error",
        actions: [
          { action: "test-start", label: "Try again", primary: true },
          { action: "test-reset", label: "Back" },
        ],
      });
    return;
  }
  host.innerHTML =
    meta +
    `<p class="field-hint">Krat reads every entry and compares it with the checksums stored in the archive. Failures are listed by file and flagged in the list. Nothing is written to disk.</p>
    <div class="form-actions">
      <button class="pill pill-primary" type="button" data-action="test-start">Verify archive</button>
    </div>`;
}

export function renderDrawer() {
  if (state.drawer.type === "extract") renderExtractDrawer();
  else if (state.drawer.type === "test") renderTestDrawer();
}

export async function runTest() {
  const t = state.test;
  const a = state.archive;
  if (!t.path || t.status === "running") return;
  if (state.drawer.type !== "test") app.openDrawer("test");
  cancelModeJob("test");
  const jobId = newJobId("test");
  if (!t.password) t.password = a.password || "";
  if (!t.info) t.info = a.info || null;
  t.status = "running";
  t.error = null;
  t.report = null;
  t.jobId = jobId;
  t.lastProgress = null;
  t.ramForecast = a.info ? await extractForecast(a.info.format) : null;
  state.archive.failed = new Set();
  state.jobModes.set(jobId, "test");
  startRamPolling();
  if (state.drawer.type !== "test") app.openDrawer("test");
  else renderTestDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  app.renderList();
  try {
    const report = await invoke("test_archive_cmd", {
      path: t.path,
      password: t.password || null,
      jobId,
    });
    if (t.jobId !== jobId) return;
    t.report = report;
    t.status = "done";
    applyTestFailures(report);
  } catch (err) {
    if (t.jobId !== jobId) return;
    const msg = errorMessage(err);
    if (isPasswordMessage(msg)) {
      t.jobId = null;
      state.jobModes.delete(jobId);
      maybeStopRamPolling();
      const pw = await askPassword({
        title: "Password required",
        message: "This archive's contents are encrypted. Enter the password to verify every byte.",
        error: /required/i.test(msg) ? null : msg,
        confirm: "Unlock and verify",
      });
      if (pw === null) {
        t.password = "";
        t.status = "idle";
        if (state.drawer.type === "test") renderTestDrawer();
        app.refreshDrawerBusy();
        return;
      }
      t.password = pw;
      a.password = pw;
      t.status = "idle";
      if (state.drawer.type === "test") renderTestDrawer();
      await runTest();
      return;
    }
    if (isCancelledMessage(msg)) {
      t.status = "cancelled";
      t.error = null;
    } else {
      t.status = "error";
      t.error = msg;
    }
  } finally {
    if (t.jobId === jobId) {
      t.jobId = null;
      state.jobModes.delete(jobId);
      maybeStopRamPolling();
      if (state.drawer.type === "test") renderTestDrawer();
      app.refreshDrawerBusy();
      app.updateChrome();
      app.renderList();
    }
  }
}

export function cancelTest() {
  const t = state.test;
  if (t.status !== "running") return;
  cancelModeJob("test");
  t.status = "cancelled";
  t.error = null;
  if (state.drawer.type === "test") renderTestDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
}

export async function refreshArchive() {
  const a = state.archive;
  if (!a.path) return;
  try {
    const info = await withPasswordPrompt(
      (password) => invoke("list_archive_cmd", { path: a.path, password: password || null }),
      {
        get: () => a.password,
        set: (pw) => {
          a.password = pw;
        },
        title: "Password required",
        message: "Enter the archive password to refresh its contents.",
      }
    );
    if (state.archive.path !== a.path) return;
    a.info = info;
    a.status = "loaded";
    a.error = null;
    a.diagnostic = null;
    a.failed = new Set();
    a.selection = new Set(info.entries.filter(selectable).map((entry) => entry.path));
    state.extract.dest = state.prefs.defaultDestination || defaultExtractDest(a.path);
    state.extract.destUserEdited = false;
    app.renderList();
    app.updateChrome();
  } catch (err) {
    if (state.archive.path !== a.path) return;
    const msg = errorMessage(err);
    if (msg === "prompt cancelled") return;
    a.status = "error";
    a.error = msg;
    app.renderList();
    app.updateChrome();
  }
}

export function openExtractDrawer(autoStart = false) {
  if (!state.archive.info) return;
  if (state.extractBatch.running) {
    app.openDrawer("extract");
    return;
  }
  state.extractBatch = emptyBatch();
  if (state.extract.status === "running") {
    app.openDrawer("extract");
    return;
  }
  if (["done", "error", "cancelled", "verify-failed", "conflict"].includes(state.extract.status)) {
    state.extract.status = "idle";
    state.extract.report = null;
    state.extract.error = null;
    state.extract.verifyReport = null;
    state.extract.conflictSummary = null;
  }
  if (state.extract.status === "idle") {
    state.extract.conflict = state.prefs.defaultConflict || "ask";
    state.extract.activeConflict = null;
    state.extract.verifyFirst = Boolean(state.prefs.verifyBeforeExtract);
    if (!state.extract.destUserEdited) {
      state.extract.dest = state.prefs.defaultDestination || defaultExtractDest(state.archive.path);
    }
  }
  app.openDrawer("extract");
  if (autoStart) runExtract();
}

export function openTestDrawer(autoStart = true) {
  if (!state.archive.info) return;
  const t = state.test;
  t.path = state.archive.path;
  t.password = state.archive.password || "";
  t.info = state.archive.info;
  t.status = "idle";
  t.error = null;
  t.report = null;
  t.lastProgress = null;
  t.ramForecast = null;
  app.openDrawer("test");
  if (autoStart) runTest();
}

function previewMetaHtml(entry) {
  const parts = [];
  if (entry.size != null) parts.push(`<span><strong>${esc(formatBytes(entry.size))}</strong> size</span>`);
  if (!entry.is_dir) {
    const ratio = ratioLabel(entry);
    if (ratio) parts.push(`<span><strong>${esc(ratio)}</strong> ratio</span>`);
  }
  if (entry.method) parts.push(`<span><strong>${esc(entry.method)}</strong></span>`);
  if (entry.modified) parts.push(`<span><strong>${esc(formatDate(entry.modified))}</strong></span>`);
  if (entry.crc32 != null) parts.push(`<span>CRC32 <strong>${esc((entry.crc32 >>> 0).toString(16).padStart(8, "0"))}</strong></span>`);
  if (entry.encrypted) parts.push('<span class="tag tag-lock">encrypted</span>');
  if (entry.supported === false) parts.push('<span class="tag tag-warn">unsupported</span>');
  return parts.join("");
}

export async function openPreview(entryPath) {
  const info = state.archive.info;
  if (!info) return;
  const entry = info.entries.find((item) => item.path === entryPath);
  if (!entry || entry.is_dir) return;
  const modal = $("#preview-modal");
  if (!modal) return;
  previewRestoreFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  state.preview = { open: true, path: entryPath, entry };
  $("#preview-title").textContent = basename(entry.path);
  $("#preview-meta").innerHTML = previewMetaHtml(entry);
  const contentEl = $("#preview-content");
  const extractBtn = $("#preview-extract");
  const openBtn = $("#preview-open");
  if (extractBtn) extractBtn.disabled = !entry.supported || entry.is_symlink;
  if (openBtn) {
    openBtn.disabled = !entry.supported || entry.is_symlink;
    openBtn.textContent = "Open with default app";
  }
  modal.hidden = false;
  const seq = ++previewSeq;
  if (!entry.supported) {
    contentEl.innerHTML = `<span class="preview-note">${esc(entry.unsupported_reason || "This entry cannot be previewed.")}</span>`;
  } else if (entry.is_symlink) {
    contentEl.innerHTML = `<span class="preview-note">Symbolic link. Links are rejected by default during extraction.</span>`;
  } else {
    contentEl.textContent = "Loading preview…";
    try {
      const data = await withPasswordPrompt(
        (password) =>
          invoke("preview_entry_cmd", {
            path: state.archive.path,
            entry: entry.path,
            password: password || null,
            maxBytes: 65536,
          }),
        {
          get: () => state.archive.password,
          set: (pw) => {
            state.archive.password = pw;
          },
          title: "Password required",
          message: "This entry is encrypted. Enter the archive password to preview it.",
        }
      );
      if (seq !== previewSeq || !state.preview.open) return;
      if (data.kind === "empty") {
        contentEl.innerHTML = `<span class="preview-note">${esc(data.text || "This file is empty.")}</span>`;
      } else {
        let text = data.text || "";
        if (data.truncated) {
          text += `\n\n… preview truncated at ${formatBytes(data.bytes_shown)} of ${formatBytes(data.total_size)}. Extract the file to read all of it.`;
        }
        contentEl.textContent = text;
      }
    } catch (err) {
      if (seq !== previewSeq) return;
      const msg = errorMessage(err);
      contentEl.innerHTML = `<span class="preview-note">${esc(msg === "prompt cancelled" ? "Preview cancelled." : msg)}</span>`;
    }
  }
  const closeBtn = modal.querySelector(".preview-head .icon-btn");
  if (closeBtn) setTimeout(() => closeBtn.focus(), 0);
}

export function closePreview() {
  const modal = $("#preview-modal");
  if (!modal || modal.hidden) return;
  modal.hidden = true;
  previewSeq += 1;
  state.preview = { open: false, path: null, entry: null };
  if (previewRestoreFocus && document.contains(previewRestoreFocus)) {
    previewRestoreFocus.focus();
  }
  previewRestoreFocus = null;
}

async function openEntryWithDefaultApp(entryPath) {
  if (!entryPath || !state.archive.path) return;
  const btn = $("#preview-open");
  const previousLabel = btn ? btn.textContent : "";
  if (btn) {
    btn.disabled = true;
    btn.textContent = "Opening…";
  }
  try {
    await withPasswordPrompt(
      (password) => extractAndOpen(state.archive.path, entryPath, password || null),
      {
        get: () => state.archive.password,
        set: (pw) => {
          state.archive.password = pw;
        },
        title: "Password required",
        message: "This entry is encrypted. Enter the archive password to open it.",
      }
    );
    showToast(`Opened ${basename(entryPath)} in the default app.`);
  } catch (err) {
    const msg = errorMessage(err);
    if (msg === "prompt cancelled") showToast("Open cancelled.");
    else showToast(msg);
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.textContent = previousLabel || "Open with default app";
    }
  }
}

async function copyText(text) {
  try {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    /* fall through to execCommand */
  }
  try {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(area);
    return ok;
  } catch {
    return false;
  }
}

export function sortBy(key) {
  if (!["name", "size", "ratio", "type", "date"].includes(key)) return;
  state.archive.sort = nextSort(state.archive.sort, key);
  renderList();
  app.updateChrome();
  app.persistUiStateSoon();
  const btn = document.querySelector(`[data-action="sort-archive"][data-key="${key}"]`);
  if (btn) btn.focus();
}

export function setConflict(value) {
  if (!CONFLICT_POLICIES.some((item) => item.id === value)) return;
  state.extract.conflict = value;
  state.extract.activeConflict = null;
  const hint = document.querySelector("#extract-conflict")?.parentElement?.querySelector(".field-hint");
  if (hint) hint.textContent = (CONFLICT_POLICIES.find((item) => item.id === value) || CONFLICT_POLICIES[3]).hint;
}

export function setVerifyFirst(value) {
  state.extract.verifyFirst = Boolean(value);
}

export function setExtractPassword(value) {
  state.archive.password = value;
}

export function setTestPassword(value) {
  state.test.password = value;
  if (state.archive.path) state.archive.password = value;
}

export function setRenameTo(value) {
  state.extract.renameTo = value;
}

export function setExtractDest(value) {
  state.extract.dest = value;
  state.extract.destUserEdited = true;
  updateExtractControls();
}

export const actions = {
  "sort-archive": (el) => sortBy(el.dataset.key),
  "archive-retry": () => retryOpen(),
  "close-archive": () => closeArchive(),
  "extract-start": () => runExtract(),
  "extract-cancel": () => cancelExtract(),
  "extract-reset": () => {
    state.extract.status = "idle";
    state.extract.report = null;
    state.extract.error = null;
    state.extract.verifyReport = null;
    if (state.drawer.type === "extract") renderExtractDrawer();
    app.refreshDrawerBusy();
    app.updateChrome();
  },
  "extract-ignore-verify": async () => {
    state.extract.verifyFirst = false;
    state.extract.verifyReport = null;
    state.extract.status = "idle";
    if (state.drawer.type === "extract") renderExtractDrawer();
    await runExtract();
    app.updateChrome();
  },
  "extract-done": async () => {
    if (state.extractBatch.finished) state.extractBatch = emptyBatch();
    app.closeDrawer();
    app.renderList();
    app.updateChrome();
    if (!state.archive.path) {
      const browser = await import("./browser.js");
      await browser.refreshBrowser();
    }
  },
  "extract-batch-reveal": (el) => {
    const index = Number(el.dataset.index);
    const task = state.extractBatch.tasks[index];
    if (task && task.dest) revealPath(task.dest);
  },
  "extract-batch-reveal-last": () => {
    const task = [...state.extractBatch.tasks].reverse().find((item) => item.status === "done" && item.dest);
    if (task) revealPath(task.dest);
  },
  "extract-reveal": () => {
    const dest = (state.extract.report && state.extract.report.dest) || state.extract.dest;
    if (dest) revealPath(dest);
  },
  "extract-pick-dest": async () => {
    const e = state.extract;
    const startDir = e.dest ? dirname(e.dest) || e.dest : state.browser.path || null;
    const dest = await pickFolder(startDir);
    if (dest) {
      e.dest = dest;
      e.destUserEdited = true;
      const input = $("#extract-dest");
      if (input) input.value = dest;
      updateExtractControls();
    }
  },
  "test-start": () => runTest(),
  "test-cancel": () => cancelTest(),
  "test-reset": () => {
    state.test.status = "idle";
    state.test.report = null;
    state.test.error = null;
    if (state.drawer.type === "test") renderTestDrawer();
    app.refreshDrawerBusy();
    app.updateChrome();
  },
  "test-done": () => {
    app.closeDrawer();
    app.renderList();
    app.updateChrome();
  },
  "test-reveal": () => {
    if (state.test.path) revealPath(state.test.path);
  },
  "preview-entry": () => {
    const chosen = selectedFileEntries();
    if (chosen.length === 1) openPreview(chosen[0].path);
  },
  "preview-close": () => closePreview(),
  "preview-open": async () => {
    if (!state.preview.path) return;
    await openEntryWithDefaultApp(state.preview.path);
    app.updateChrome();
  },
  "open-selected-entry": async () => {
    const chosen = selectedFileEntries();
    if (chosen.length === 1) {
      await openEntryWithDefaultApp(chosen[0].path);
      app.updateChrome();
    }
  },
  "extract-conflict-overwrite": async () => {
    const e = state.extract;
    e.activeConflict = "overwrite";
    e.status = "idle";
    if (state.drawer.type === "extract") renderExtractDrawer();
    await runExtract();
    app.updateChrome();
  },
  "extract-conflict-skip": async () => {
    const e = state.extract;
    e.activeConflict = "skip";
    e.status = "idle";
    if (state.drawer.type === "extract") renderExtractDrawer();
    await runExtract();
    app.updateChrome();
  },
  "extract-conflict-rename": async () => {
    const e = state.extract;
    e.activeConflict = "rename";
    e.status = "idle";
    if (state.drawer.type === "extract") renderExtractDrawer();
    await runExtract();
    app.updateChrome();
  },
  "extract-conflict-cancel": () => {
    const e = state.extract;
    e.status = "idle";
    e.conflictSummary = null;
    e.activeConflict = null;
    if (state.drawer.type === "extract") renderExtractDrawer();
    app.updateChrome();
  },
  "preview-extract": async () => {
    const path = state.preview.path;
    if (!path) return;
    closePreview();
    state.extractBatch = emptyBatch();
    state.archive.selection = new Set([path]);
    state.extract.renameTo = "";
    renderList();
    openExtractDrawer(false);
    if (state.drawer.type === "extract") renderExtractDrawer();
    await runExtract();
    app.updateChrome();
  },
  "copy-cli": async (el) => {
    const command = el.dataset.command || "";
    if (!command) return;
    const ok = await copyText(command);
    showToast(ok ? "Command copied." : "Copy failed. Select the command text and copy it manually.");
  },
};

export function pickArchiveAction() {
  return pickArchive();
}
