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
};

export const PRESET_ORDER = ["compatible", "balanced", "extreme", "legacy-kgb"];
export const FORMAT_LABEL = { zip: "ZIP", "7z": "7z", rar: "RAR", kgb: "KGB", zpaq: "ZPAQ" };
export const FORMAT_PRESET = {
  zip: "compatible",
  "7z": "balanced",
  kgb: "legacy-kgb",
  zpaq: "extreme",
  rar: "balanced",
};
export const ARCHIVE_EXTENSIONS = ["zip", "7z", "rar", "kgb", "zpaq"];
export const CRYPTO_HINTS = {
  zip: "Password: WinZip AES-256 (AE-2) encrypts file data. Filenames stay readable.",
  "7z": "Password: AES-256 encrypts file data and the archive headers.",
  kgb: "Password: XChaCha20-Poly1305 payload keyed by Argon2id (19 MiB, 2 passes). Header metadata stays readable, and CRCs are checked after decryption.",
  zpaq: "Password: libzpaq native -key encryption. Archive headers are encrypted too.",
};

export const state = {
  view: "home",
  caps: { version: "0.1.0", zpaq: false, platform: "", arch: "" },
  jobModes: new Map(),
  resourceCache: new Map(),
  ramRss: 0,
  toastTimer: null,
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
  create: {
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
    ramForecast: null,
  },
  open: {
    path: "",
    password: "",
    info: null,
    status: "idle",
    error: null,
    filter: "",
    selection: new Set(),
    dest: "",
    destUserEdited: false,
    report: null,
    jobId: null,
    lastProgress: null,
    ramForecast: null,
  },
  test: {
    path: "",
    password: "",
    info: null,
    infoError: null,
    status: "idle",
    error: null,
    report: null,
    jobId: null,
    lastProgress: null,
    ramForecast: null,
  },
};

export const nav = { go: () => {} };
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
  return ARCHIVE_EXTENSIONS.includes(base.slice(idx + 1));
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
  const base = basename(archivePath);
  const parent = dirname(archivePath);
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
  }, 3400);
}
