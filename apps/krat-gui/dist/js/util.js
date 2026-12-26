export const IS_TAURI = Boolean(
  window.__TAURI__ && window.__TAURI__.core && typeof window.__TAURI__.core.invoke === "function"
);

export const PRESETS = {
  compatible: {
    id: "compatible",
    label: "Compatible",
    format: "zip",
    ext: "zip",
    defaultLevel: 6,
    tagline: "ZIP · Deflate · opens anywhere",
    speed: "Fast",
  },
  balanced: {
    id: "balanced",
    label: "Balanced",
    format: "7z",
    ext: "7z",
    defaultLevel: 6,
    tagline: "7z · solid LZMA2 · the everyday sweet spot",
    speed: "Minutes per GB",
  },
  extreme: {
    id: "extreme",
    label: "Extreme",
    format: "zpaq",
    ext: "zpaq",
    defaultLevel: 3,
    tagline: "ZPAQ · context mixing · slow but tiny",
    speed: "Slow (context mixing)",
  },
  "legacy-kgb": {
    id: "legacy-kgb",
    label: "Legacy KGB",
    format: "kgb",
    ext: "kgb",
    defaultLevel: 3,
    tagline: "KGB · PAQ6 lineage · symmetric RAM cost",
    speed: "Very slow (PAQ6 lineage)",
  },
  rar: {
    id: "rar",
    label: "RAR · external WinRAR CLI",
    format: "rar",
    ext: "rar",
    defaultLevel: 3,
    tagline: "RAR · uses installed WinRAR/RAR CLI · RAR5 -hp encryption",
    speed: "Depends on external RAR tool",
  },
};

export const PRESET_ORDER = ["compatible", "balanced", "extreme", "legacy-kgb"];
export const FORMAT_LABEL = { zip: "ZIP", "7z": "7z", rar: "RAR", kgb: "KGB", zpaq: "ZPAQ" };
export const FORMAT_PRESET = {
  zip: "compatible",
  "7z": "balanced",
  kgb: "legacy-kgb",
  zpaq: "extreme",
  rar: "rar",
};
export const ARCHIVE_EXTENSIONS = ["zip", "7z", "rar", "kgb", "zpaq"];
export const CONFLICT_POLICIES = [
  { id: "overwrite", label: "Overwrite existing files", hint: "Replace files that already exist in the destination." },
  { id: "skip", label: "Skip existing files", hint: "Leave existing files untouched and only write new ones." },
  { id: "rename", label: "Keep both (auto-rename)", hint: "Write the new file as name (1).ext instead of replacing anything." },
  { id: "ask", label: "Ask me", hint: "Check for conflicts first and let you choose what to do." },
];
export const DEFAULT_PREFERENCES = {
  defaultDestination: "",
  defaultPreset: "balanced",
  defaultConflict: "ask",
  verifyBeforeExtract: false,
  finderActions: true,
  autoCheckUpdates: true,
};

export function normalizePreferences(raw) {
  const input = raw && typeof raw === "object" ? raw : {};
  const preset =
    PRESETS[input.defaultPreset] && input.defaultPreset !== "rar" ? input.defaultPreset : "balanced";
  const conflict = CONFLICT_POLICIES.some((item) => item.id === input.defaultConflict)
    ? input.defaultConflict
    : "ask";
  return {
    defaultDestination: typeof input.defaultDestination === "string" ? input.defaultDestination : "",
    defaultPreset: preset,
    defaultConflict: conflict,
    verifyBeforeExtract: Boolean(input.verifyBeforeExtract),
    finderActions: input.finderActions !== false,
    autoCheckUpdates: input.autoCheckUpdates !== false,
  };
}
export const CRYPTO_HINTS = {
  zip: "Password: WinZip AES-256 (AE-2) encrypts file data. Filenames stay readable.",
  "7z": "Password: AES-256 encrypts file data and the archive headers.",
  kgb: "Password: XChaCha20-Poly1305 payload keyed by Argon2id (19 MiB, 2 passes). Header metadata stays readable, and CRCs are checked after decryption.",
  zpaq: "Password: libzpaq native -key encryption. Archive headers are encrypted too.",
  rar: "Password: RAR5 header encryption (-hp) through the external rar tool. The password is passed to that tool; use a strong unique password.",
};

export const state = {
  caps: { version: "0.3.0", zpaq: false, rarCreator: false, platform: "", arch: "", homeDir: "" },
  prefs: { ...DEFAULT_PREFERENCES },
  recentArchives: [],
  lastFolder: null,
  ui: { windowWidth: null, windowHeight: null },
  finderStatus: { supported: false, installed: false, detail: null },
  updates: {
    status: "idle",
    result: null,
    error: null,
    jobId: null,
    lastProgress: null,
    ramForecast: null,
    download: null,
    autoChecked: false,
  },
  jobModes: new Map(),
  resourceCache: new Map(),
  ramRss: 0,
  toastTimer: null,
  openMenu: null,
  browser: {
    path: "",
    parent: null,
    entries: [],
    loading: false,
    error: null,
    selected: new Set(),
    sort: { key: "name", dir: "asc" },
    editingPath: false,
  },
  archive: {
    path: "",
    password: "",
    info: null,
    status: "idle",
    error: null,
    filter: "",
    selection: new Set(),
    sort: { key: "name", dir: "asc" },
    failed: new Set(),
    diagnostic: null,
  },
  extract: {
    dest: "",
    destUserEdited: false,
    status: "idle",
    error: null,
    report: null,
    jobId: null,
    lastProgress: null,
    ramForecast: null,
    verifyFirst: false,
    verifyReport: null,
    renameTo: "",
    conflict: "ask",
    activeConflict: null,
    conflictSummary: null,
  },
  extractBatch: {
    tasks: [],
    index: -1,
    running: false,
    finished: false,
    cancelled: false,
  },
  create: {
    mode: "create",
    archivePath: "",
    updateInfo: null,
    items: [],
    preset: "balanced",
    level: 6,
    destination: "",
    destUserEdited: false,
    password: "",
    status: "idle",
    error: null,
    report: null,
    jobId: null,
    lastProgress: null,
    resource: { compress_mb: 0, extract_mb: 0 },
    resourceRequest: 0,
    analysis: null,
    analysisLoading: false,
    analysisRequest: 0,
    ramForecast: null,
    batch: false,
  },
  createBatch: {
    tasks: [],
    index: -1,
    running: false,
    finished: false,
    cancelled: false,
    preset: "balanced",
    level: 6,
    password: "",
    resource: { compress_mb: 0, extract_mb: 0 },
  },
  analyze: {
    items: [],
    report: null,
    status: "idle",
    error: null,
    jobId: null,
    lastProgress: null,
    selectedPreset: null,
    ramForecast: null,
  },
  test: {
    path: "",
    password: "",
    info: null,
    status: "idle",
    error: null,
    report: null,
    jobId: null,
    lastProgress: null,
    ramForecast: null,
  },
  installer: {
    identity: null,
    items: [],
    productName: "",
    productVersion: "1.0.0",
    publisher: "",
    installDirName: "",
    tier: "fastest",
    welcomeTitle: "Welcome",
    welcomeBody: "Thank you for choosing this application. Click Next to continue.",
    termsTitle: "Terms and Conditions",
    termsBody: "Please review and accept these terms before installing.",
    termsCheckboxLabel: "I accept the Terms and Conditions",
    requireAccept: true,
    sideImage: null,
    apiKey: "",
    uploadUnknown: false,
    skipCloudScan: false,
    output: "",
    estimate: null,
    estimateLoading: false,
    estimateRequest: 0,
    status: "idle",
    jobId: null,
    lastProgress: null,
    ramForecast: null,
    report: null,
    error: null,
  },
  installerRun: {
    modalOpen: false,
    path: "",
    step: "loading",
    info: null,
    error: null,
    accepted: false,
    destination: "",
    jobId: null,
    lastProgress: null,
    ramForecast: null,
    report: null,
  },
  drawer: { type: null },
  aboutOpen: false,
  preview: { open: false, path: null, entry: null },
};

export const app = {
  renderShell: () => {},
  renderList: () => {},
  updateChrome: () => {},
  openDrawer: () => {},
  renderDrawer: () => {},
  updateDrawerHeader: () => {},
  closeDrawer: () => {},
  closeMenus: () => {},
  refreshDrawerBusy: () => {},
  afterArchiveClosed: () => {},
  persistUiStateSoon: () => {},
  saveUiState: async () => {},
  rememberRecent: () => {},
  renderRecentMenu: () => {},
};

export const mockListeners = new Map();

export const $ = (selector, root = document) => root.querySelector(selector);
export const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));

export function esc(value) {
  return String(value == null ? "" : value).replace(/[&<>"']/g, (ch) => {
    return { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[ch];
  });
}

export function setText(el, text) {
  if (el) el.textContent = text;
}

export function errorMessage(err) {
  if (typeof err === "string") return err;
  if (err && typeof err.message === "string") return err.message;
  return String(err);
}

export function isCancelledMessage(msg) {
  return /cancelled|canceled/i.test(msg);
}

export function isPasswordMessage(msg) {
  return /password/i.test(msg);
}

export function formatBytes(bytes) {
  const value = Number(bytes) || 0;
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = Math.abs(value);
  let unit = 0;
  while (v >= 1024 && unit < units.length - 1) {
    v /= 1024;
    unit += 1;
  }
  if (unit === 0) return `${Math.round(value)} B`;
  return `${v >= 100 ? v.toFixed(0) : v.toFixed(1)} ${units[unit]}`;
}

export function formatEta(seconds) {
  const total = Math.max(0, Math.round(Number(seconds) || 0));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  if (h > 0) return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  return `${m}:${String(s).padStart(2, "0")}`;
}

export function formatMs(ms) {
  const value = Number(ms) || 0;
  if (value < 1000) return `${Math.round(value)} ms`;
  if (value < 60000) return `${(value / 1000).toFixed(2)} s`;
  return `${Math.floor(value / 60000)}m ${Math.round((value % 60000) / 1000)}s`;
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

export function formatDate(unix) {
  if (!unix) return "";
  const date = new Date(Number(unix) * 1000);
  if (Number.isNaN(date.getTime())) return "";
  const day = String(date.getDate()).padStart(2, "0");
  const month = MONTHS[date.getMonth()];
  const year = date.getFullYear();
  const hh = String(date.getHours()).padStart(2, "0");
  const mm = String(date.getMinutes()).padStart(2, "0");
  return `${day} ${month} ${year}, ${hh}:${mm}`;
}

export function trimTrailingSep(path) {
  return String(path).replace(/[\\/]+$/, "");
}

export function basename(path) {
  const clean = trimTrailingSep(path);
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || clean;
}

export function dirname(path) {
  const clean = trimTrailingSep(path);
  const idx = Math.max(clean.lastIndexOf("/"), clean.lastIndexOf("\\"));
  if (idx < 0) return "";
  if (idx === 0) return clean[0];
  return clean.slice(0, idx);
}

export function joinPath(dir, name) {
  if (!dir) return name;
  if (dir === "/") return `/${name}`;
  if (/^[A-Za-z]:$/.test(dir)) return `${dir}\\${name}`;
  const sep = dir.includes("\\") && !dir.includes("/") ? "\\" : "/";
  return `${trimTrailingSep(dir)}${sep}${name}`;
}

export function stripExtension(name) {
  const idx = name.lastIndexOf(".");
  return idx > 0 ? name.slice(0, idx) : name;
}

export function isArchiveName(path) {
  const base = basename(path).toLowerCase();
  const idx = base.lastIndexOf(".");
  if (idx < 0) return false;
  const ext = base.slice(idx + 1);
  if (ARCHIVE_EXTENSIONS.includes(ext)) return true;
  return /^\d{3,}$/.test(ext) && ext === "001";
}

export function inferKind(path) {
  const s = String(path);
  if (/[\\/]$/.test(s)) return "folder";
  if (isArchiveName(s)) return "file";
  return /\.[A-Za-z0-9]{1,8}$/.test(basename(s)) ? "file" : "folder";
}

export function defaultDestination(items, ext) {
  if (!items.length) return "";
  const first = items[0];
  const base = basename(first.path);
  const parent = dirname(first.path);
  let stem = base;
  if (items.length > 1) {
    stem = "krat-archive";
  } else if (first.kind === "file") {
    stem = stripExtension(base);
  }
  return joinPath(parent, `${stem || "archive"}.${ext}`);
}

export function defaultExtractDest(archivePath) {
  let base = basename(archivePath);
  const parent = dirname(archivePath);
  if (/\.001$/i.test(base)) base = stripExtension(base);
  return joinPath(parent, stripExtension(base) || "extracted");
}

export function newJobId(prefix) {
  return `${prefix}-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
}

export function uniqueItems(existing, incoming) {
  const seen = new Set(existing.map((item) => item.path));
  const merged = existing.slice();
  for (const item of incoming) {
    if (!seen.has(item.path)) {
      seen.add(item.path);
      merged.push(item);
    }
  }
  return merged;
}

export function mockEmit(name, payload) {
  const list = mockListeners.get(name) || [];
  for (const cb of list) cb({ payload });
}

export function showToast(message) {
  const toast = $("#toast");
  if (!toast) return;
  toast.textContent = message;
  toast.hidden = false;
  clearTimeout(state.toastTimer);
  state.toastTimer = setTimeout(() => {
    toast.hidden = true;
  }, 3800);
}

export function sortEntries(entries, sort, accessors) {
  const direction = sort.dir === "desc" ? -1 : 1;
  return entries.slice().sort((a, b) => {
    const da = a.is_dir || a.isDir ? 0 : 1;
    const db = b.is_dir || b.isDir ? 0 : 1;
    if (da !== db) return da - db;
    let cmp = 0;
    if (sort.key === "name") {
      cmp = accessors.name(a).localeCompare(accessors.name(b), undefined, { numeric: true, sensitivity: "base" });
    } else if (sort.key === "size") {
      cmp = accessors.size(a) - accessors.size(b);
    } else if (sort.key === "type") {
      cmp = accessors.type(a).localeCompare(accessors.type(b), undefined, { sensitivity: "base" });
    } else if (sort.key === "date") {
      cmp = (accessors.date(a) || 0) - (accessors.date(b) || 0);
    } else if (sort.key === "ratio" && accessors.ratio) {
      cmp = accessors.ratio(a) - accessors.ratio(b);
    }
    return cmp * direction;
  });
}

export function sortHeaderHtml({ scope, key, label, alignRight = false, sort }) {
  const active = sort.key === key;
  const dir = sort.dir === "asc" ? "ascending" : "descending";
  const arrow = active ? (sort.dir === "asc" ? "↑" : "↓") : "";
  const ariaSort = active ? dir : "none";
  const cls = `sort-btn${active ? " active" : ""}`;
  return `<th class="sortable${alignRight ? " col-size" : ""}" aria-sort="${ariaSort}"><button class="${cls}" type="button" data-action="sort-${scope}" data-key="${key}" title="Sort by ${label.toLowerCase()}"><span>${label}</span>${arrow ? `<span class="sort-arrow" aria-hidden="true">${arrow}</span>` : ""}</button></th>`;
}

export function nextSort(current, key) {
  if (current.key === key) return { key, dir: current.dir === "asc" ? "desc" : "asc" };
  return { key, dir: "asc" };
}

export function pathCrumbs(path) {
  const raw = String(path || "");
  if (!raw) return [];
  const isWindows = /^[A-Za-z]:[\\/]/.test(raw);
  const sepMatch = raw.includes("\\") && !raw.includes("/") ? "\\" : "/";
  if (isWindows) {
    const drive = raw.slice(0, 2);
    const sep = raw[2] === "\\" ? "\\" : "/";
    const rest = raw.slice(3).split(/[\\/]/).filter(Boolean);
    const crumbs = [{ label: drive, path: `${drive}${sep}` }];
    let current = `${drive}${sep}`;
    for (const part of rest) {
      current = current.endsWith(sep) ? `${current}${part}` : `${current}${sep}${part}`;
      crumbs.push({ label: part, path: current });
    }
    return crumbs;
  }
  const sep = sepMatch;
  if (!raw.startsWith("/") && !raw.startsWith("\\")) {
    return [{ label: raw, path: raw }];
  }
  const parts = raw.split(/[\\/]/).filter(Boolean);
  const crumbs = [{ label: sep === "\\" ? "\\" : "/", path: "/" }];
  let current = "";
  for (const part of parts) {
    current = `${current}/${part}`;
    crumbs.push({ label: part, path: current });
  }
  return crumbs;
}
