import {
  $,
  state,
  app,
  esc,
  formatBytes,
  formatDate,
  errorMessage,
  sortEntries,
  sortHeaderHtml,
  nextSort,
} from "./util.js";
import { readDirectory, pickFolder, revealPath } from "./bridge.js";
import { emptyStateHtml, errorPanelHtml, loadingPanelHtml, rowIconSvg } from "./ui.js";

export function browserActive() {
  return !state.archive.path;
}

export function selectedItems() {
  const set = state.browser.selected;
  return state.browser.entries
    .filter((entry) => set.has(entry.path))
    .map((entry) => ({ path: entry.path, kind: entry.isDir ? "folder" : "file" }));
}

export function selectedArchivePaths() {
  const set = state.browser.selected;
  return state.browser.entries
    .filter((entry) => !entry.isDir && entry.isArchive && set.has(entry.path))
    .map((entry) => entry.path);
}

export async function browseTo(path) {
  state.browser.loading = true;
  state.browser.error = null;
  render();
  app.updateChrome();
  try {
    const listing = await readDirectory(path);
    state.browser.path = listing.path;
    state.browser.parent = listing.parent;
    state.browser.entries = listing.entries || [];
    state.browser.loading = false;
    state.browser.error = null;
    state.browser.selected = new Set();
    state.lastFolder = state.browser.path;
    app.persistUiStateSoon();
  } catch (err) {
    state.browser.loading = false;
    state.browser.error = errorMessage(err);
    state.browser.entries = [];
    state.browser.selected = new Set();
    if (path) state.browser.path = path;
  }
  if (browserActive()) {
    render();
    app.updateChrome();
  }
}

export async function refreshBrowser() {
  await browseTo(state.browser.path || null);
}

function sortedEntries() {
  const accessors = {
    name: (entry) => entry.name,
    size: (entry) => (entry.isDir ? 0 : entry.size),
    type: (entry) => entry.kind || (entry.isDir ? "Folder" : "File"),
    date: (entry) => entry.modified || 0,
  };
  return sortEntries(state.browser.entries, state.browser.sort, accessors);
}

function rowsHtml() {
  const { selected } = state.browser;
  return sortedEntries()
    .map((entry, rowIndex) => {
      const isSelected = selected.has(entry.path);
      const checkbox = `<input type="checkbox" data-browser-check="${esc(entry.path)}" aria-label="Select ${esc(entry.name)}"${isSelected ? " checked" : ""} tabindex="-1">`;
      return `<tr data-browser-row="${esc(entry.path)}" data-selectable="true" tabindex="${rowIndex === 0 ? "0" : "-1"}"${isSelected ? ' class="selected"' : ""}>
        <td class="col-check">${checkbox}</td>
        <td><div class="row-name">${rowIconSvg({ isDir: entry.isDir, isSymlink: entry.isSymlink, isArchive: entry.isArchive, name: entry.name })}<span class="row-text"><span class="row-title">${esc(entry.name)}</span></span></div></td>
        <td class="col-size">${entry.isDir ? "" : esc(formatBytes(entry.size))}</td>
        <td class="col-type">${esc(entry.kind || (entry.isDir ? "Folder" : "File"))}</td>
        <td class="col-date">${esc(formatDate(entry.modified))}</td>
      </tr>`;
    })
    .join("");
}

export function render() {
  const host = $("#list-content");
  if (!host) return;
  const b = state.browser;
  if (b.loading) {
    host.innerHTML = `<div class="list-state">${loadingPanelHtml("Folder", "Reading folder contents…", b.path || "")}</div>`;
    return;
  }
  if (b.error) {
    host.innerHTML = `<div class="list-state">${errorPanelHtml({
      label: "Folder unavailable",
      title: "That folder could not be opened.",
      message: b.error,
      actions: [
        { action: "browse-retry", label: "Try again", primary: true },
        { action: "browse-reveal", label: "Open in Finder" },
        { action: "browse-home", label: "Go home" },
        { action: "browse-pick", label: "Choose folder…" },
      ],
    })}</div>`;
    return;
  }
  if (!b.entries.length) {
    host.innerHTML = `<div class="list-state">${emptyStateHtml({
      eyebrow: "{ Empty folder }",
      title: "Nothing in here yet.",
      text: "Pick another folder, or press Up to go back. Hidden files are skipped.",
      actions: [{ action: "browse-pick", label: "Choose folder…", primary: true }],
    })}</div>`;
    return;
  }
  const allSelected = b.entries.length > 0 && b.entries.every((entry) => b.selected.has(entry.path));
  const someSelected = b.entries.some((entry) => b.selected.has(entry.path));
  const sort = b.sort;
  host.innerHTML = `<table class="file-table" aria-label="Folder contents">
    <thead>
      <tr>
        <th class="col-check"><input type="checkbox" id="browser-select-all" aria-label="Select all items"${allSelected ? " checked" : ""}${someSelected && !allSelected ? ' data-indeterminate="true"' : ""}></th>
        ${sortHeaderHtml({ scope: "browser", key: "name", label: "Name", sort })}
        ${sortHeaderHtml({ scope: "browser", key: "size", label: "Size", alignRight: true, sort })}
        ${sortHeaderHtml({ scope: "browser", key: "type", label: "Item type", sort })}
        ${sortHeaderHtml({ scope: "browser", key: "date", label: "Date modified", sort })}
      </tr>
    </thead>
    <tbody>${rowsHtml()}</tbody>
  </table>`;
  const selectAll = $("#browser-select-all");
  if (selectAll && someSelected && !allSelected) selectAll.indeterminate = true;
}

export function syncSelectionDom() {
  const b = state.browser;
  for (const row of document.querySelectorAll("[data-browser-row]")) {
    const path = row.dataset.browserRow;
    const selected = b.selected.has(path);
    row.classList.toggle("selected", selected);
    const box = row.querySelector("[data-browser-check]");
    if (box) box.checked = selected;
  }
  const selectAll = $("#browser-select-all");
  if (selectAll) {
    const count = b.selected.size;
    selectAll.checked = count > 0 && count === b.entries.length;
    selectAll.indeterminate = count > 0 && count < b.entries.length;
  }
  app.updateChrome();
}

export function toggleSelection(path, force) {
  const entry = state.browser.entries.find((item) => item.path === path);
  if (!entry) return;
  const next = typeof force === "boolean" ? force : !state.browser.selected.has(path);
  if (next) state.browser.selected.add(path);
  else state.browser.selected.delete(path);
  syncSelectionDom();
}

export function toggleSelectAll(checked) {
  state.browser.selected = checked ? new Set(state.browser.entries.map((entry) => entry.path)) : new Set();
  syncSelectionDom();
}

export async function openEntry(path) {
  const entry = state.browser.entries.find((item) => item.path === path);
  if (!entry) return;
  if (entry.isDir) {
    await browseTo(entry.path);
    return;
  }
  if (entry.isArchive) {
    const archive = await import("./archive.js");
    await archive.openArchiveFromPath(entry.path);
  }
}

export function showBrowserError(message) {
  const host = $("#list-content");
  if (!host) return;
  host.innerHTML = `<div class="list-state">${errorPanelHtml({
    label: "Cannot show folder",
    title: "Something went wrong.",
    message,
    actions: [{ action: "browse-home", label: "Go home", primary: true }],
  })}</div>`;
}

function sortBy(key) {
  if (!["name", "size", "type", "date"].includes(key)) return;
  state.browser.sort = nextSort(state.browser.sort, key);
  render();
  app.updateChrome();
  app.persistUiStateSoon();
  const btn = document.querySelector(`[data-action="sort-browser"][data-key="${key}"]`);
  if (btn) btn.focus();
}

export const actions = {
  "sort-browser": (el) => sortBy(el.dataset.key),
  "browse-home": async () => {
    const archive = await import("./archive.js");
    archive.closeArchive({ silent: true });
    await browseTo(null);
  },
  "browse-retry": async () => {
    await browseTo(state.browser.path || null);
  },
  "browse-reveal": () => {
    if (state.browser.path) revealPath(state.browser.path);
  },
  "browse-pick": async () => {
    const path = await pickFolder(state.browser.path || null);
    if (path) {
      const archive = await import("./archive.js");
      archive.closeArchive({ silent: true });
      await browseTo(path);
    }
  },
};
