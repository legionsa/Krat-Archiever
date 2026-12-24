import {
  $,
  state,
  FORMAT_LABEL,
  esc,
  formatBytes,
  formatMs,
  defaultExtractDest,
  errorMessage,
  isCancelledMessage,
  isPasswordMessage,
  newJobId,
  showToast,
  nav,
} from "./util.js";
import { invoke, getResource, revealPath } from "./bridge.js";
import { emptyStateHtml, errorPanelHtml, loadingPanelHtml, resultStats, warningNotes } from "./ui.js";
import { askPassword, isPromptCancel, withPasswordPrompt } from "./modal.js";
import {
  cancelModeJob,
  maybeStopRamPolling,
  progressPanelHtml,
  startRamPolling,
  updateProgressUI,
} from "./progress.js";

function selectable(entry) {
  return !entry.is_dir && !entry.is_symlink && entry.supported !== false;
}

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

function visibleEntries() {
  const info = state.open.info;
  if (!info) return [];
  const q = state.open.filter.trim().toLowerCase();
  if (!q) return info.entries;
  return info.entries.filter((entry) => entry.path.toLowerCase().includes(q));
}

function renderRows() {
  const tbody = $("#open-rows");
  if (!tbody || !state.open.info) return;
  const entries = visibleEntries();
  const locked = state.open.status === "extracting";
  if (!entries.length) {
    const total = state.open.info.entries.length;
    const message = total
      ? `No entries match “${esc(state.open.filter.trim())}”. Clear the filter to see all ${total} entries.`
      : "This archive has no entries.";
    tbody.innerHTML = `<tr><td colspan="5" class="empty-rows">${message}</td></tr>`;
    return;
  }
  tbody.innerHTML = entries
    .map((entry) => {
      const canSelect = selectable(entry);
      const checked = canSelect && state.open.selection.has(entry.path);
      const disabled = !canSelect || locked;
      const flags = [];
      if (entry.is_dir) flags.push('<span class="tag tag-muted">folder</span>');
      if (entry.is_symlink) flags.push('<span class="tag tag-warn">symlink</span>');
      if (entry.encrypted) flags.push('<span class="tag tag-lock">encrypted</span>');
      if (entry.supported === false) {
        flags.push(
          `<span class="tag tag-warn" title="${esc(entry.unsupported_reason || "")}">unsupported</span>`
        );
      }
      const kind = entry.is_dir ? '<span class="entry-kind">DIR</span>' : "";
      const reason = entry.is_dir
        ? ""
        : entry.is_symlink
          ? "Symbolic links are rejected by default"
          : entry.supported === false
            ? entry.unsupported_reason || "This entry cannot be extracted"
            : "";
      const checkbox = `<input type="checkbox" data-entry-check="${esc(entry.path)}" aria-label="Select ${esc(entry.path)}"${checked ? " checked" : ""}${disabled ? " disabled" : ""}${reason ? ` title="${esc(reason)}"` : ""}>`;
      return `<tr data-entry-row="${esc(entry.path)}"${canSelect ? ' data-selectable="true"' : ""}>
        <td class="col-check">${checkbox}</td>
        <td class="col-size">${entry.is_dir ? "" : esc(formatBytes(entry.size))}</td>
        <td class="col-method">${esc(entry.is_dir ? "folder" : entry.method || "unknown")}</td>
        <td class="entry-name${entry.supported === false ? " is-unsupported" : ""}">${kind}${esc(entry.path)}</td>
        <td class="col-flags"><div class="entry-flags">${flags.join("")}</div></td>
      </tr>`;
    })
    .join("");
}

function updateSelectionUi() {
  const info = state.open.info;
  if (!info) return;
  const s = state.open;
  const selectableEntries = info.entries.filter(selectable);
  const selectedCount = selectableEntries.filter((entry) => s.selection.has(entry.path)).length;
  const countEl = $("#open-count");
  if (countEl) {
    countEl.textContent = `${selectedCount} of ${selectableEntries.length} selected`;
  }
  const extractBtn = $("#open-extract");
  if (extractBtn) {
    const extracting = s.status === "extracting";
    const hasDest = Boolean(s.dest.trim());
    extractBtn.disabled = selectedCount === 0 || extracting || !hasDest;
    if (selectedCount === 0) extractBtn.textContent = "Select files to extract";
    else if (selectedCount === selectableEntries.length) extractBtn.textContent = `Extract all ${selectedCount} files`;
    else extractBtn.textContent = `Extract ${selectedCount} file${selectedCount === 1 ? "" : "s"}`;
  }
}

function jobSlotHtml() {
  const s = state.open;
  if (s.status === "extracting") {
    const zpaq = s.info && s.info.format === "zpaq";
    return progressPanelHtml({
      mode: "open",
      kicker: "Extracting archive",
      progress: s.lastProgress,
      cancelAction: "open-cancel",
      hint: zpaq
        ? "libzpaq decodes the JIDAC stream in one pass. The bar updates when the pass finishes; Cancel is checked around the call."
        : null,
    });
  }
  if (s.status === "extracted" && s.report) {
    const r = s.report;
    return `<div class="result-panel">
      <p class="result-kicker">Extraction complete</p>
      <p class="result-big">${r.files_extracted} file${r.files_extracted === 1 ? "" : "s"}</p>
      <p class="result-line result-dest">${esc(r.dest)}</p>
      ${resultStats([
        { value: formatBytes(r.bytes_written), label: "written" },
        { value: `${r.dirs_created} folders`, label: "created or matched" },
        { value: `${r.entries_skipped} skipped`, label: "not selected" },
        { value: formatMs(r.elapsed_ms), label: "elapsed" },
      ])}
      ${warningNotes(r.warnings)}
      <div class="result-actions">
        <button class="pill pill-primary" type="button" data-action="open-reveal">Reveal output folder</button>
        <button class="pill" type="button" data-action="open-extract-more">Extract more</button>
      </div>
    </div>`;
  }
  if (s.status === "cancelled") {
    return errorPanelHtml({
      label: "Cancelled",
      title: "Extraction cancelled.",
      message: "Krat removed the file that was mid-extraction. Files already moved into place stay where they are.",
      actions: [
        { action: "open-extract", label: "Extract again", primary: true },
        { action: "open-dismiss", label: "Back to entries" },
      ],
    });
  }
  if (s.status === "error") {
    return errorPanelHtml({
      label: "Extraction failed",
      title: "The current file was not written.",
      message: s.error || "Unknown error",
      actions: [{ action: "open-dismiss", label: "Back to entries" }],
    });
  }
  return "";
}

function workspaceHtml() {
  const s = state.open;
  const info = s.info;
  const entries = info.entries;
  const fileCount = entries.filter((entry) => !entry.is_dir).length;
  const dirCount = entries.filter((entry) => entry.is_dir).length;
  const unsupported = entries.filter((entry) => entry.supported === false);
  const solidTag = info.solid
    ? '<span class="tag tag-muted">solid</span>'
    : '<span class="tag tag-muted">independent entries</span>';
  const lockTag = info.encrypted
    ? `<span class="tag tag-lock">${s.password ? "password set" : "encrypted"}</span>`
    : "";
  const unsupportedBox = unsupported.length
    ? `<div class="unsupported-box" role="status">
        <h3>${unsupported.length} member${unsupported.length === 1 ? "" : "s"} cannot be extracted in this build</h3>
        <ul>${unsupported
          .map(
            (entry) =>
              `<li><span class="unsupported-path">${esc(entry.path)}</span> ${esc(entry.unsupported_reason || "unsupported feature")}</li>`
          )
          .join("")}</ul>
      </div>`
    : "";
  const jobSlot = jobSlotHtml();
  return `<div class="archive-bar">
      <div class="archive-main">
        <h2 class="archive-name">${esc(basenameOf(s.path))}</h2>
        <div class="archive-meta">
          <span class="tag">${esc(info.format_label || FORMAT_LABEL[info.format] || info.format)}</span>
          <span class="tag">${esc(formatBytes(info.archive_size))}</span>
          ${solidTag}
          ${lockTag}
          <span>${fileCount} files · ${dirCount} folders · ${formatBytes(info.total_size)} uncompressed</span>
        </div>
      </div>
      <div class="archive-bar-actions">
        ${info.encrypted ? '<button class="pill pill-sm" type="button" data-action="open-change-password">Change password</button>' : ""}
        <button class="pill pill-sm" type="button" data-action="open-pick">Open another</button>
        <button class="pill pill-sm" type="button" data-action="open-close">Close</button>
      </div>
    </div>
    ${unsupportedBox}
    ${warningNotes(info.warnings)}
    <div class="open-job-slot" id="open-job-slot">${jobSlot}</div>
    <section class="panel table-panel" aria-label="Archive entries">
      <div class="table-toolbar">
        <div class="filter-wrap">
          <input id="open-filter" class="filter-input" type="search" placeholder="Filter entries by name" aria-label="Filter entries by name" autocomplete="off" spellcheck="false" value="${esc(s.filter)}">
        </div>
        <div class="table-actions">
          <button class="text-btn" type="button" data-action="open-select-all">Select all</button>
          <button class="text-btn" type="button" data-action="open-select-none">Select none</button>
          <span class="table-count" id="open-count"></span>
        </div>
      </div>
      <div class="table-wrap">
        <table class="entries-table">
          <thead>
            <tr>
              <th class="col-check"><span class="sr-only">Select</span></th>
              <th class="col-size">Size</th>
              <th class="col-method">Method</th>
              <th>Name</th>
              <th class="col-flags">Flags</th>
            </tr>
          </thead>
          <tbody id="open-rows"></tbody>
        </table>
      </div>
      <div class="extract-bar">
        <div class="extract-dest">
          <label class="field-label" for="open-dest">Extract to</label>
          <div class="input-row">
            <input id="open-dest" class="text-input" type="text" spellcheck="false" autocomplete="off" placeholder="Choose an output folder" value="${esc(s.dest)}">
            <button class="pill pill-sm" type="button" data-action="open-pick-dest">Choose folder</button>
          </div>
        </div>
        <div class="extract-actions">
          <button class="pill" type="button" data-action="open-verify">Verify archive</button>
          <button class="pill pill-primary" type="button" id="open-extract" data-action="open-extract">Extract selected</button>
        </div>
      </div>
    </section>`;
}

function basenameOf(path) {
  const clean = String(path).replace(/[\\/]+$/, "");
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || clean;
}

function emptyBodyHtml() {
  const s = state.open;
  if (s.status === "loading") {
    return loadingPanelHtml("Opening archive", "Reading the archive directory and entry table.", s.path);
  }
  if (s.status === "error" && !s.info) {
    const actions = [
      { action: "open-retry", label: "Try again", primary: true },
      { action: "open-pick", label: "Open another archive" },
    ];
    if (s.path) actions.push({ action: "open-analyze-instead", label: "Analyze it as plain data" });
    return errorPanelHtml({
      label: "Could not open archive",
      title: "That file did not open.",
      message: s.error || "Unknown error",
      actions,
    });
  }
  return `<div class="panel open-empty">
    <p class="eyebrow">{ Nothing open yet }</p>
    <h2 class="empty-title">Drop an archive here, or pick one.</h2>
    <p class="empty-text">Krat sniffs magic bytes instead of trusting extensions. ZIP, 7z, RAR, KGB and ZPAQ all open here. Entries land in a table you can filter, verify and extract selectively.</p>
    <p class="empty-text">Extraction refuses absolute paths and <code>..</code> traversal, rejects symlinks by default, caps decompression bombs and stages each file to a temp name until its CRC matches.</p>
    <div class="report-actions">
      <button class="pill pill-primary" type="button" data-action="open-pick">Choose an archive</button>
    </div>
  </div>`;
}

export function render() {
  const host = $("#open-body");
  if (!host) return;
  const s = state.open;
  if (!s.info) {
    host.innerHTML = emptyBodyHtml();
    return;
  }
  host.innerHTML = workspaceHtml();
  renderRows();
  updateSelectionUi();
  const progressSlot = $("[data-progress-panel='open']");
  if (progressSlot && s.lastProgress) updateProgressUI("open", s.lastProgress);
}

function resetOpenState() {
  cancelModeJob("open");
  const s = state.open;
  s.path = "";
  s.password = "";
  s.info = null;
  s.status = "idle";
  s.error = null;
  s.filter = "";
  s.selection = new Set();
  s.dest = "";
  s.destUserEdited = false;
  s.report = null;
  s.jobId = null;
  s.lastProgress = null;
  s.ramForecast = null;
}

export async function loadArchive() {
  const s = state.open;
  const path = s.path.trim();
  if (!path) {
    s.status = "idle";
    if (state.view === "open") render();
    return;
  }
  cancelModeJob("open");
  s.status = "loading";
  s.error = null;
  s.info = null;
  s.report = null;
  s.lastProgress = null;
  s.filter = "";
  s.selection = new Set();
  if (state.view === "open") render();
  try {
    const info = await withPasswordPrompt(
      (password) => invoke("list_archive_cmd", { path, password: password || null }),
      {
        get: () => s.password,
        set: (pw) => {
          s.password = pw;
        },
        title: "Password required",
        message: "This archive protects its file list. Enter the password to open it.",
      }
    );
    if (s.path !== path) return;
    s.info = info;
    s.status = "loaded";
    s.destUserEdited = false;
    s.dest = defaultExtractDest(path);
    s.selection = new Set(info.entries.filter(selectable).map((entry) => entry.path));
    if (state.view === "open") render();
  } catch (err) {
    if (s.path !== path) return;
    if (isPromptCancel(err)) {
      s.status = "idle";
      s.error = null;
      s.password = "";
      if (state.view === "open") render();
      return;
    }
    s.status = "error";
    s.error = errorMessage(err);
    if (state.view === "open") render();
  }
}

function toggleEntry(path, forceValue) {
  const info = state.open.info;
  if (!info) return;
  const entry = info.entries.find((item) => item.path === path);
  if (!entry || !selectable(entry)) return;
  const has = state.open.selection.has(path);
  const next = typeof forceValue === "boolean" ? forceValue : !has;
  if (next) state.open.selection.add(path);
  else state.open.selection.delete(path);
  const boxes = Array.from(document.querySelectorAll("[data-entry-check]"));
  const box = boxes.find((el) => el.dataset.entryCheck === path);
  if (box) box.checked = next;
  updateSelectionUi();
}

export async function runExtract() {
  const s = state.open;
  const info = s.info;
  if (!info || s.status === "extracting") return;
  if (!s.selection.size) return;
  const dest = s.dest.trim();
  if (!dest) {
    showToast("Choose an output folder first.");
    return;
  }
  cancelModeJob("open");
  const jobId = newJobId("extract");
  s.status = "extracting";
  s.error = null;
  s.report = null;
  s.jobId = jobId;
  s.lastProgress = null;
  s.ramForecast = await extractForecast(info.format);
  state.jobModes.set(jobId, "open");
  startRamPolling();
  if (state.view === "open") render();
  try {
    const request = {
      archive: s.path,
      destination: dest,
      password: s.password || null,
      selection: Array.from(s.selection),
      overwrite: true,
      allowSymlinks: false,
    };
    const report = await invoke("extract_archive_cmd", { request, jobId });
    if (s.jobId !== jobId) return;
    s.report = report;
    s.status = "extracted";
  } catch (err) {
    if (s.jobId !== jobId) return;
    const msg = errorMessage(err);
    if (isPasswordMessage(msg)) {
      s.jobId = null;
      state.jobModes.delete(jobId);
      maybeStopRamPolling();
      const pw = await askPassword({
        title: "Password required",
        message: "This archive's contents are encrypted. Enter the password to extract.",
        error: /required/i.test(msg) ? null : msg,
        confirm: "Unlock and extract",
      });
      if (s.info !== info) return;
      if (pw === null) {
        s.password = "";
        s.status = "loaded";
        if (state.view === "open") render();
        return;
      }
      s.password = pw;
      s.status = "loaded";
      if (state.view === "open") render();
      await runExtract();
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
      if (state.view === "open") render();
    }
  }
}

export async function openArchiveFromPath(path) {
  resetOpenState();
  state.open.path = path;
  if (state.view !== "open") nav.go("open");
  await loadArchive();
}

export const actions = {
  "open-pick": async () => {
    const path = await invoke("pick_archive");
    if (path) await openArchiveFromPath(path);
  },
  "open-retry": async () => {
    await loadArchive();
  },
  "open-close": () => {
    resetOpenState();
    if (state.view === "open") render();
  },
  "open-analyze-instead": async () => {
    const path = state.open.path;
    if (!path) return;
    const analyze = await import("./analyze.js");
    state.analyze.items = [{ path, kind: "file" }];
    nav.go("analyze");
    await analyze.run();
  },
  "open-change-password": async () => {
    const s = state.open;
    const pw = await askPassword({
      title: "Archive password",
      message: "Enter the password for this archive. Krat will use it when you extract or verify.",
      confirm: "Save password",
    });
    if (pw === null) return;
    s.password = pw;
    if (s.status === "error" && s.info) {
      s.status = "loaded";
      s.error = null;
    }
    if (state.view === "open") render();
  },
  "open-verify": async () => {
    const s = state.open;
    if (!s.path) return;
    const test = await import("./test.js");
    test.openTestFor(s.path, s.password, true);
  },
  "open-extract": () => runExtract(),
  "open-cancel": () => {
    const s = state.open;
    if (s.status !== "extracting") return;
    cancelModeJob("open");
    s.status = "cancelled";
    s.error = null;
    if (state.view === "open") render();
  },
  "open-extract-more": () => {
    const s = state.open;
    s.status = "loaded";
    s.report = null;
    s.error = null;
    if (state.view === "open") render();
  },
  "open-dismiss": () => {
    const s = state.open;
    s.status = "loaded";
    s.error = null;
    if (state.view === "open") render();
  },
  "open-reveal": () => {
    const dest = (state.open.report && state.open.report.dest) || state.open.dest;
    if (dest) revealPath(dest);
  },
  "open-pick-dest": async () => {
    const dest = await invoke("pick_folder");
    if (dest) {
      state.open.dest = dest;
      state.open.destUserEdited = true;
      const input = $("#open-dest");
      if (input) input.value = dest;
      updateSelectionUi();
    }
  },
  "open-select-all": () => {
    if (state.open.status === "extracting") return;
    for (const entry of visibleEntries()) {
      if (selectable(entry)) state.open.selection.add(entry.path);
    }
    renderRows();
    updateSelectionUi();
  },
  "open-select-none": () => {
    if (state.open.status === "extracting") return;
    for (const entry of visibleEntries()) {
      if (selectable(entry)) state.open.selection.delete(entry.path);
    }
    renderRows();
    updateSelectionUi();
  },
};

export function setFilter(value) {
  state.open.filter = value;
  renderRows();
  updateSelectionUi();
}

export function setDestination(value) {
  state.open.dest = value;
  state.open.destUserEdited = true;
  updateSelectionUi();
}

export function toggleEntryFromRow(path) {
  toggleEntry(path);
}

export function toggleEntryFromCheckbox(path, checked) {
  toggleEntry(path, checked);
}

export function updateSelectionUiPublic() {
  updateSelectionUi();
}
