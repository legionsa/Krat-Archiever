import { state, PRESETS, FORMAT_LABEL, mockEmit, basename, showToast } from "./util.js";

const mockJobs = new Map();
const mockInstallerPackages = new Map();
const MOCK_UI_KEY = "krat-mock-ui-state";
let mockFinderInstalled = true;

function mockUiDefaults() {
  return {
    windowWidth: null,
    windowHeight: null,
    recentArchives: [],
    lastFolder: null,
    browserSort: null,
    archiveSort: null,
    preferences: {
      defaultDestination: null,
      defaultPreset: "balanced",
      defaultConflict: "ask",
      verifyBeforeExtract: false,
      finderActions: true,
      autoCheckUpdates: true,
    },
  };
}

function mockLoadUiState() {
  const base = mockUiDefaults();
  try {
    const raw = window.localStorage.getItem(MOCK_UI_KEY);
    if (raw) {
      const saved = JSON.parse(raw);
      return {
        ...base,
        ...saved,
        preferences: { ...base.preferences, ...(saved.preferences || {}) },
      };
    }
  } catch {
    /* ignore storage errors */
  }
  return base;
}

function mockSaveUiState(incoming) {
  const base = mockUiDefaults();
  const saved = {
    ...base,
    ...(incoming || {}),
    recentArchives: Array.from(new Set((incoming && incoming.recentArchives) || [])).slice(0, 8),
    preferences: { ...base.preferences, ...((incoming && incoming.preferences) || {}) },
  };
  try {
    window.localStorage.setItem(MOCK_UI_KEY, JSON.stringify(saved));
  } catch {
    /* ignore storage errors */
  }
  return null;
}

function mockConflictCount() {
  const params = new URLSearchParams(window.location.search);
  const raw = Number(params.get("conflicts") || "0");
  return Number.isFinite(raw) && raw > 0 ? Math.min(10, Math.floor(raw)) : 0;
}

const LZMA_DICT_MB = [0.25, 0.5, 1, 2, 3, 4, 8, 16, 24, 48];
const PAQ_MEMORY_MB = [1.5, 3, 6, 18, 64, 154, 202, 404, 808, 1616];

function resourceEstimateSync(format, level) {
  const l = Math.max(0, Math.min(9, Number(level) || 0));
  if (format === "zip") return { compress_mb: 24, extract_mb: 8 };
  if (format === "7z") {
    const dict = LZMA_DICT_MB[l];
    return { compress_mb: dict * 11.5 + 16, extract_mb: dict + 12 };
  }
  if (format === "kgb") {
    const mem = PAQ_MEMORY_MB[l];
    return { compress_mb: mem, extract_mb: mem };
  }
  if (format === "zpaq") return { compress_mb: 160, extract_mb: 144 };
  return { compress_mb: 16, extract_mb: 96 };
}

const BASE_TIME = Math.floor(Date.UTC(2026, 11, 20, 10, 0, 0) / 1000);

const TINY_PNG_BASE64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9Y9Z1ZkAAAAASUVORK5CYII=";
const TINY_PNG_DATA_URL = `data:image/png;base64,${TINY_PNG_BASE64}`;
const TINY_PNG_SHA256 = "b".repeat(64);

const TIER_SPECS = [
  { id: "fastest", label: "Fastest", tagline: "Store · no compression · instant packing", ratio: 1.0, packSpeed: "Instant", installSpeed: "Instant", compressRamMb: 8, extractRamMb: 8 },
  { id: "quick", label: "Quick", tagline: "Light deflate · fast packing and unpacking", ratio: 0.88, packSpeed: "Fast", installSpeed: "Fast", compressRamMb: 16, extractRamMb: 8 },
  { id: "balanced", label: "Balanced", tagline: "Solid LZMA2 · the everyday sweet spot", ratio: 0.6, packSpeed: "Minutes per GB", installSpeed: "Fast", compressRamMb: 96, extractRamMb: 32 },
  { id: "small", label: "Small", tagline: "Higher compression · smaller download", ratio: 0.4, packSpeed: "Slow", installSpeed: "Minutes per GB", compressRamMb: 192, extractRamMb: 64 },
  { id: "smallest", label: "Smallest", tagline: "Maximum compression · slowest packing", ratio: 0.28, packSpeed: "Very slow", installSpeed: "Slow", compressRamMb: 384, extractRamMb: 128 },
];

function mockFsSize(path) {
  const entry = mockFs[path];
  if (!entry) return { total: 0, files: 0, dirs: 0 };
  let total = entry.files.reduce((sum, [, size]) => sum + size, 0);
  let files = entry.files.length;
  let dirs = entry.dirs.length;
  for (const dir of entry.dirs) {
    const sub = mockFsSize(`${path}/${dir}`);
    total += sub.total;
    files += sub.files;
    dirs += sub.dirs;
  }
  return { total, files, dirs };
}

const mockFs = {
  "/Users/you": {
    dirs: ["Desktop", "Documents", "Downloads", "backups", "archives"],
    files: [
      ["README.md", 4210, "Markdown document"],
      ["krat-notes.txt", 1280, "Text document"],
    ],
  },
  "/Users/you/Desktop": {
    dirs: ["assets"],
    files: [
      ["release-plan.txt", 2410, "Text document"],
      ["design-review.md", 8320, "Markdown document"],
      ["hero-banner.png", 482000, "PNG image"],
      ["old-site.zip", 12900000, "ZIP archive"],
      ["screenshots.rar", 842000, "RAR archive"],
    ],
  },
  "/Users/you/Desktop/assets": {
    dirs: [],
    files: [
      ["logo.svg", 4100, "SVG image"],
      ["palette.json", 820, "JSON document"],
      ["cover.png", 240000, "PNG image"],
    ],
  },
  "/Users/you/Documents": {
    dirs: ["invoices"],
    files: [
      ["roadmap.md", 5900, "Markdown document"],
      ["meeting-notes.txt", 3400, "Text document"],
      ["archive.kgb", 128000, "KGB archive"],
    ],
  },
  "/Users/you/Documents/invoices": {
    dirs: [],
    files: [
      ["2026-11.pdf", 48200, "PDF document"],
      ["2026-12.pdf", 51100, "PDF document"],
    ],
  },
  "/Users/you/Downloads": {
    dirs: [],
    files: [
      ["installer.dmg", 48200000, "DMG file"],
      ["handoff.7z", 1284602, "7z archive"],
      ["photo-library.zpaq", 12800000, "ZPAQ archive"],
    ],
  },
  "/Users/you/backups": {
    dirs: ["site-2026", "database"],
    files: [
      ["notes.md", 6100, "Markdown document"],
      ["site-2026.zip", 1284602, "ZIP archive"],
      ["logs.kgb", 482000, "KGB archive"],
      ["project.7z", 841000, "7z archive"],
      ["memory.zpaq", 512000, "ZPAQ archive"],
    ],
  },
  "/Users/you/backups/site-2026": {
    dirs: ["src"],
    files: [
      ["index.html", 4820, "HTML document"],
      ["styles.css", 6210, "Stylesheet"],
      ["app.js", 18420, "JavaScript"],
      ["README.md", 2310, "Markdown document"],
    ],
  },
  "/Users/you/backups/site-2026/src": {
    dirs: [],
    files: [
      ["main.ts", 12100, "TypeScript"],
      ["archive.ts", 19200, "TypeScript"],
      ["render.ts", 8400, "TypeScript"],
    ],
  },
  "/Users/you/backups/database": {
    dirs: [],
    files: [
      ["schema.sql", 12400, "SQL file"],
      ["dump.sql", 1280000, "SQL file"],
    ],
  },
  "/Users/you/archives": {
    dirs: [],
    files: [
      ["handoff.7z", 1284602, "7z archive"],
      ["site-2026.zip", 1284602, "ZIP archive"],
      ["locked.zip", 1289033, "ZIP archive"],
      ["corrupt.7z", 1284602, "7z archive"],
      ["logs.kgb", 482000, "KGB archive"],
      ["memory.zpaq", 512000, "ZPAQ archive"],
      ["legacy.rar", 842000, "RAR archive"],
      ["notes.txt", 980, "Text document"],
    ],
  },
};

const ARCHIVE_EXT = ["zip", "7z", "rar", "kgb", "zpaq"];

function isArchive(name) {
  const idx = name.lastIndexOf(".");
  return idx > 0 && ARCHIVE_EXT.includes(name.slice(idx + 1).toLowerCase());
}

function mockReadDirectory(rawPath) {
  const path = (rawPath || "/Users/you").replace(/\/+$/, "") || "/";
  const folder = mockFs[path];
  if (!folder) throw `Cannot open folder: No such file or directory (os error 2)`;
  const entries = [];
  let stamp = BASE_TIME;
  for (const name of folder.dirs) {
    const full = `${path}/${name}`;
    entries.push({
      name,
      path: full,
      isDir: true,
      isSymlink: false,
      size: 0,
      modified: stamp,
      kind: name.toLowerCase().endsWith(".app") ? "Application" : "Folder",
      isArchive: false,
    });
    stamp -= 3600;
  }
  for (const [name, size, kind] of folder.files) {
    entries.push({
      name,
      path: `${path}/${name}`,
      isDir: false,
      isSymlink: false,
      size,
      modified: stamp,
      kind,
      isArchive: isArchive(name),
    });
    stamp -= 5400;
  }
  const parent = path === "/" ? null : path.slice(0, path.lastIndexOf("/")) || "/";
  return {
    path,
    parent,
    entries,
    totalSize: entries.reduce((sum, e) => sum + (e.isDir ? 0 : e.size), 0),
    fileCount: entries.filter((e) => !e.isDir).length,
    dirCount: entries.filter((e) => e.isDir).length,
  };
}

const mockEntries = [
  { path: "docs", is_dir: true, is_symlink: false, supported: true, encrypted: false, size: 0, method: "folder" },
  { path: "docs/spec.md", is_dir: false, is_symlink: false, supported: true, encrypted: false, size: 48210, compressed_size: 12880, crc32: 1244597811, method: "LZMA2", modified: 1798000000 },
  { path: "docs/notes.txt", is_dir: false, is_symlink: false, supported: true, encrypted: false, size: 12980, compressed_size: 4120, crc32: 2201148093, method: "LZMA2", modified: 1798001200 },
  { path: "src", is_dir: true, is_symlink: false, supported: true, encrypted: false, size: 0, method: "folder" },
  { path: "src/main.rs", is_dir: false, is_symlink: false, supported: true, encrypted: false, size: 18402, compressed_size: 5310, crc32: 3180041122, method: "LZMA2", modified: 1798004200 },
  { path: "src/archive.rs", is_dir: false, is_symlink: false, supported: true, encrypted: false, size: 26711, compressed_size: 7480, crc32: 610442119, method: "LZMA2", modified: 1798004400 },
  { path: "media", is_dir: true, is_symlink: false, supported: true, encrypted: false, size: 0, method: "folder" },
  { path: "media/hero.png", is_dir: false, is_symlink: false, supported: true, encrypted: false, size: 2411000, compressed_size: 2411000, crc32: 1882204411, method: "LZMA2", modified: 1798008100 },
  { path: "media/legacy.cab", is_dir: false, is_symlink: false, supported: false, unsupported_reason: "unsupported compression method 14", encrypted: false, size: 911000, compressed_size: 310200, crc32: 99110022, method: "Method 14", modified: 1798008900 },
  { path: "LICENSE", is_dir: false, is_symlink: false, supported: true, encrypted: false, size: 1070, compressed_size: 640, crc32: 40211133, method: "LZMA2", modified: 1798009900 },
];

function mockArchiveInfo(path, password) {
  const lower = path.toLowerCase();
  if (lower.includes("not-an-archive") || lower.includes("broken")) throw "invalid or corrupted archive: bad magic";
  const locked = lower.includes("locked") || lower.includes("vault") || lower.includes("encrypted");
  if (locked) {
    if (!password) throw "a password is required";
    if (password !== "krat") throw "wrong password";
  }
  let cleanLower = lower;
  const isSplit = /\.001$/.test(cleanLower);
  if (isSplit) cleanLower = cleanLower.slice(0, -4);
  const ext = cleanLower.includes(".") ? cleanLower.slice(cleanLower.lastIndexOf(".") + 1) : "7z";
  const format = ["zip", "7z", "rar", "kgb", "zpaq"].includes(ext) ? ext : "7z";
  const solid = format !== "zip";
  const entries = mockEntries.map((entry) => {
    const copy = { ...entry };
    if (copy.is_dir) return copy;
    if (format === "zip") {
      copy.method = "Deflate";
      copy.encrypted = locked;
    } else if (format === "kgb") {
      copy.method = "CM -m3";
      copy.encrypted = locked;
    } else if (format === "zpaq") {
      copy.method = "ZPAQ";
      copy.encrypted = locked;
    } else if (format === "rar") {
      copy.method = "RAR5";
      copy.encrypted = locked;
    } else {
      copy.method = "LZMA2";
      copy.encrypted = locked;
    }
    return copy;
  });
  const total = entries.reduce((sum, e) => sum + (e.is_dir ? 0 : e.size), 0);
  const compressed = locked ? 1289033 : 1284602;
  return {
    format,
    format_label: `${FORMAT_LABEL[format] || format.toUpperCase()}${isSplit ? " · split" : ""}`,
    path,
    archive_size: compressed,
    entries,
    total_size: total,
    total_compressed: compressed,
    encrypted: locked,
    solid,
    comment: null,
    warnings: format === "rar" ? ["RAR member 'media/legacy.cab' cannot be extracted: unsupported compression method 14"] : [],
  };
}

function mockAnalyzeReport(paths) {
  const total = 1284000000;
  const estimates = [
    { preset: "compatible", format: "zip", label: "Compatible", tagline: PRESETS.compatible.tagline, estimated_ratio: 0.42, estimated_bytes: Math.round(total * 0.42), compress_ram_mb: 24, extract_ram_mb: 8, speed: "Fast", recommended: false },
    { preset: "balanced", format: "7z", label: "Balanced", tagline: PRESETS.balanced.tagline, estimated_ratio: 0.29, estimated_bytes: Math.round(total * 0.29), compress_ram_mb: 108, extract_ram_mb: 20, speed: "Minutes per GB", recommended: false },
    { preset: "extreme", format: "zpaq", label: "Extreme", tagline: PRESETS.extreme.tagline, estimated_ratio: 0.22, estimated_bytes: Math.round(total * 0.22), compress_ram_mb: 160, extract_ram_mb: 144, speed: "Slow (context mixing)", recommended: true },
    { preset: "legacy-kgb", format: "kgb", label: "Legacy KGB", tagline: PRESETS["legacy-kgb"].tagline, estimated_ratio: 0.25, estimated_bytes: Math.round(total * 0.25), compress_ram_mb: 18, extract_ram_mb: 18, speed: "Very slow (PAQ6 lineage)", recommended: false },
  ];
  return {
    root: paths.join(", "),
    files: 184,
    dirs: 23,
    total_bytes: total,
    sampled_bytes: 67108864,
    order0_entropy: 4.71,
    order1_entropy: 3.28,
    dedup_ratio: 0.14,
    unique_bytes_estimate: 1104240000,
    compressibility: "high",
    compressibility_label: "High: logs, code, structured text",
    compressibility_detail:
      "Order-0 entropy 4.71 bits/byte, order-1 3.28 bits/byte. Redundancy is strong; context mixing should pay off.",
    already_compressed: false,
    estimates,
    recommended: "extreme",
    recommendation:
      "Extreme (ZPAQ) captures the most redundancy. Balanced (7z LZMA2) is the faster compromise; Legacy KGB uses symmetric RAM and much more time.",
    warnings: ["Entropy was estimated from a 64 MB sample of 1.2 GB (184 files)."],
    elapsed_ms: 412,
  };
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function emitProgress(jobId, kind, stage, bytesDone, bytesTotal, currentPath, speed, eta, elapsed) {
  mockEmit("krat://progress", {
    job_id: jobId,
    kind,
    stage,
    current_path: currentPath,
    bytes_done: bytesDone,
    bytes_total: bytesTotal,
    files_done: 0,
    files_total: 0,
    throughput_bps: speed,
    eta_secs: eta,
    elapsed_secs: elapsed,
    message: null,
  });
}

async function mockAnalyze(jobId, paths) {
  const job = { cancelled: false };
  mockJobs.set(jobId, job);
  const stage = "Sampling data for entropy analysis";
  for (let i = 0; i <= 4; i += 1) {
    if (job.cancelled) {
      mockJobs.delete(jobId);
      throw "operation cancelled";
    }
    emitProgress(jobId, "analyze", stage, Math.round((67108864 * i) / 4), 67108864, paths[0] || null, 120 * 1024 * 1024, (4 - i) * 0.05, i * 0.05);
    await sleep(60);
  }
  mockJobs.delete(jobId);
  emitProgress(jobId, "analyze", "Analysis complete", 67108864, 67108864, paths[0] || null, 120 * 1024 * 1024, null, 0.24);
  return mockAnalyzeReport(paths);
}

async function mockCreate(jobId, request) {
  const preset = PRESETS[request.preset] || PRESETS.balanced;
  const job = { cancelled: false };
  mockJobs.set(jobId, job);
  const sameAsAnalyze =
    state.analyze.report &&
    state.analyze.items.length === request.sources.length &&
    state.analyze.items.every((item, i) => item.path === request.sources[i]);
  const bytesIn = sameAsAnalyze ? state.analyze.report.total_bytes : 486000000;
  const totalFiles = sameAsAnalyze ? state.analyze.report.files : 96;
  const ratioMap = { compatible: 0.42, balanced: 0.29, extreme: 0.22, "legacy-kgb": 0.25 };
  const bytesOut = Math.round(bytesIn * (ratioMap[preset.id] || 0.3));
  const speedMap = {
    compatible: 210 * 1024 * 1024,
    balanced: 34 * 1024 * 1024,
    extreme: 2.4 * 1024 * 1024,
    "legacy-kgb": 0.55 * 1024 * 1024,
  };
  const speed = speedMap[preset.id] || 30 * 1024 * 1024;
  const compLabel =
    preset.id === "compatible"
      ? "Deflate"
      : preset.id === "balanced"
        ? "LZMA2"
        : preset.id === "extreme"
          ? "ZPAQ"
          : preset.id === "rar"
            ? "RAR external CLI"
            : `PAQ6 lineage -m${request.level == null ? 3 : request.level}`;
  const stages = [
    { stage: "Checksumming inputs", from: 0, to: 0.08, ms: 220 },
    {
      stage: `Compressing solid stream (${compLabel})`,
      from: 0.08,
      to: 0.95,
      ms: preset.id === "legacy-kgb" ? 2000 : 1400,
    },
    { stage: "Sealing archive", from: 0.95, to: 1, ms: 220 },
  ];
  for (const stageInfo of stages) {
    const steps = 6;
    for (let i = 0; i <= steps; i += 1) {
      if (job.cancelled) {
        mockJobs.delete(jobId);
        throw "operation cancelled";
      }
      const frac = stageInfo.from + (stageInfo.to - stageInfo.from) * (i / steps);
      const bytes = Math.round(bytesIn * Math.min(1, frac / 0.95));
      mockEmit("krat://progress", {
        job_id: jobId,
        kind: "create",
        stage: stageInfo.stage,
        current_path: "site-2026/src/archive.ts",
        bytes_done: Math.min(bytes, bytesIn),
        bytes_total: bytesIn,
        files_done: Math.round(frac * totalFiles),
        files_total: totalFiles,
        throughput_bps: speed,
        eta_secs: Math.max(0, (bytesIn - bytes) / Math.max(1, speed)),
        elapsed_secs: 0.2 + frac * 3.2,
        message: null,
      });
      await sleep(stageInfo.ms / steps);
    }
  }
  mockJobs.delete(jobId);
  return {
    format: preset.format,
    destination: request.destination,
    files: totalFiles,
    dirs: sameAsAnalyze ? state.analyze.report.dirs : 14,
    bytes_in: bytesIn,
    bytes_out: bytesOut,
    ratio: bytesOut / bytesIn,
    elapsed_ms: 2040,
    warnings: [],
  };
}

function mockUpdateAsset(version) {
  const platform = new URLSearchParams(window.location.search).get("platform") || "web-preview";
  if (platform === "windows") {
    return {
      platform: "windows",
      name: `Krat_${version}_x64-setup.exe`,
      url: `https://github.com/legionsa/Krat-Archiever/releases/download/v${version}/Krat_${version}_x64-setup.exe`,
      sha256: "b".repeat(64),
      size: 5012764,
    };
  }
  if (platform === "linux") {
    return {
      platform: "linux-appimage",
      name: `Krat_${version}_amd64.AppImage`,
      url: `https://github.com/legionsa/Krat-Archiever/releases/download/v${version}/Krat_${version}_amd64.AppImage`,
      sha256: "c".repeat(64),
      size: 87964152,
    };
  }
  return {
    platform: "macos",
    name: `Krat_${version}_universal.dmg`,
    url: `https://github.com/legionsa/Krat-Archiever/releases/download/v${version}/Krat_${version}_universal.dmg`,
    sha256: "a".repeat(64),
    size: 8140800,
  };
}

function mockCheckForUpdates() {
  const params = new URLSearchParams(window.location.search);
  const simulate = params.get("update") === "1" || params.get("update") === "true";
  const currentVersion = "0.3.0";
  const latestVersion = simulate ? "0.3.0" : currentVersion;
  return {
    currentVersion,
    latestVersion,
    updateAvailable: simulate,
    notes: simulate
      ? "Preview update notes:\n• Faster RAR extraction\n• Installer builder with custom welcome and terms pages\n• Security fixes"
      : "You are running the latest Krat release.",
    publishedAt: simulate ? "2026-12-24" : null,
    manifestUrl: "https://raw.githubusercontent.com/legionsa/Krat-Archiever/main/update.json",
    asset: mockUpdateAsset(latestVersion),
  };
}

async function mockDownloadUpdate(jobId, request) {
  const job = { cancelled: false };
  mockJobs.set(jobId, job);
  const total = Number(request.expectedSize) || 8140800;
  const filename = String(request.filename || "Krat_update.dmg");
  const speed = 24 * 1024 * 1024;
  for (let i = 0; i <= 6; i += 1) {
    if (job.cancelled) {
      mockJobs.delete(jobId);
      throw "Download cancelled.";
    }
    const done = Math.round((total * i) / 6);
    mockEmit("krat://progress", {
      job_id: jobId,
      kind: "updates",
      stage: "Downloading update",
      current_path: filename,
      bytes_done: done,
      bytes_total: total,
      files_done: 0,
      files_total: 1,
      throughput_bps: speed,
      eta_secs: Math.max(0, (total - done) / speed),
      elapsed_secs: i * 0.25,
      message: null,
    });
    await sleep(90);
  }
  if (job.cancelled) {
    mockJobs.delete(jobId);
    throw "Download cancelled.";
  }
  mockJobs.delete(jobId);
  mockEmit("krat://progress", {
    job_id: jobId,
    kind: "updates",
    stage: "Update downloaded and verified",
    current_path: filename,
    bytes_done: total,
    bytes_total: total,
    files_done: 1,
    files_total: 1,
    throughput_bps: speed,
    eta_secs: 0,
    elapsed_secs: 1.5,
    message: null,
  });
  return {
    path: `/Users/you/Library/Application Support/dev.krat.archiver/updates/${filename}`,
    filename,
    size: total,
    sha256: String(request.sha256 || "a".repeat(64)),
  };
}

async function mockUpdate(jobId, request) {
  const archive = String(request.archive || "");
  if (archive.toLowerCase().endsWith(".rar")) throw "RAR archives are read-only";
  if (archive.toLowerCase().includes("legacy")) throw "Legacy KGB archives are read-only";
  const job = { cancelled: false };
  mockJobs.set(jobId, job);
  const sources = request.sources || [];
  const steps = 4;
  for (let i = 0; i <= steps; i += 1) {
    if (job.cancelled) {
      mockJobs.delete(jobId);
      throw "operation cancelled";
    }
    const frac = i / steps;
    mockEmit("krat://progress", {
      job_id: jobId,
      kind: "create",
      stage: "Updating archive entries",
      current_path: sources[0] ? basename(sources[0]) : null,
      bytes_done: Math.round(64000 * frac),
      bytes_total: 64000,
      files_done: Math.round(sources.length * frac),
      files_total: sources.length,
      throughput_bps: 24 * 1024 * 1024,
      eta_secs: (1 - frac) * 0.3,
      elapsed_secs: frac * 0.3,
      message: null,
    });
    await sleep(60);
  }
  mockJobs.delete(jobId);
  let cleanLower = archive.toLowerCase();
  if (cleanLower.endsWith(".001")) cleanLower = cleanLower.slice(0, -4);
  const ext = cleanLower.includes(".") ? cleanLower.slice(cleanLower.lastIndexOf(".") + 1) : "7z";
  const format = ["zip", "7z", "kgb", "zpaq"].includes(ext) ? ext : "7z";
  let added = 0;
  for (const source of sources) {
    const name = basename(source) || "added.txt";
    if (!mockEntries.some((entry) => entry.path === name)) {
      mockEntries.push({
        path: name,
        is_dir: false,
        is_symlink: false,
        supported: true,
        encrypted: Boolean(request.password),
        size: 1024,
        compressed_size: 512,
        crc32: 123456789,
        method: format === "zip" ? "Deflate" : "Added",
        modified: 1798010000,
      });
    }
    added += 1;
  }
  return {
    format,
    destination: archive,
    files: added,
    dirs: 0,
    bytes_in: 64000,
    bytes_out: 32000,
    ratio: 0.5,
    elapsed_ms: 260,
    warnings: [],
  };
}

async function mockEdit(jobId, request, kind) {
  const archive = String(request.archive || request.source || "");
  if (archive.toLowerCase().endsWith(".rar")) throw "RAR archives are read-only";
  if (archive.toLowerCase().includes("legacy")) throw "Legacy KGB archives are read-only";
  const job = { cancelled: false };
  mockJobs.set(jobId, job);
  const steps = 3;
  for (let i = 0; i <= steps; i += 1) {
    if (job.cancelled) {
      mockJobs.delete(jobId);
      throw "operation cancelled";
    }
    const frac = i / steps;
    mockEmit("krat://progress", {
      job_id: jobId,
      kind: "create",
      stage: kind === "delete" ? "Deleting entries" : kind === "rename" ? "Renaming entry" : "Converting archive",
      current_path: null,
      bytes_done: Math.round(48000 * frac),
      bytes_total: 48000,
      files_done: Math.round(frac),
      files_total: 1,
      throughput_bps: 20 * 1024 * 1024,
      eta_secs: (1 - frac) * 0.2,
      elapsed_secs: frac * 0.2,
      message: null,
    });
    await sleep(50);
  }
  mockJobs.delete(jobId);
  const destination = request.destination || archive;
  return {
    format: "zip",
    destination,
    files: 1,
    dirs: 0,
    bytes_in: 48000,
    bytes_out: 36000,
    ratio: 0.75,
    elapsed_ms: 160,
    warnings: [],
  };
}

async function mockExtract(jobId, request) {
  const info = state.archive.info || mockArchiveInfo(request.archive, request.password);
  await sleep(120);
  if (mockConflictCount() > 0 && request.conflict === "ask") {
    throw "conflict check was not resolved";
  }
  const job = { cancelled: false };
  mockJobs.set(jobId, job);
  const chosen = Array.from(request.selection || []);
  const chosenEntries = info.entries.filter((e) => chosen.includes(e.path));
  const fileEntries = chosenEntries.filter((e) => !e.is_dir);
  const bytesTotal = fileEntries.reduce((sum, e) => sum + e.size, 0);
  for (let i = 0; i <= 8; i += 1) {
    if (job.cancelled) {
      mockJobs.delete(jobId);
      throw "operation cancelled";
    }
    const frac = i / 8;
    mockEmit("krat://progress", {
      job_id: jobId,
      kind: "extract",
      stage: "Extracting archive entries",
      current_path: fileEntries[0] ? fileEntries[0].path : null,
      bytes_done: Math.round(bytesTotal * frac),
      bytes_total: bytesTotal,
      files_done: Math.round(fileEntries.length * frac),
      files_total: fileEntries.length,
      throughput_bps: 62 * 1024 * 1024,
      eta_secs: (1 - frac) * 1.4,
      elapsed_secs: frac * 1.4,
      message: null,
    });
    await sleep(120);
  }
  mockJobs.delete(jobId);
  return {
    format: info.format,
    dest: request.destination,
    files_extracted: fileEntries.length,
    dirs_created: info.entries.filter((e) => e.is_dir).length,
    bytes_written: bytesTotal,
    entries_skipped:
      Math.max(0, info.entries.filter((e) => !e.is_dir && !e.is_symlink && e.supported).length - fileEntries.length) +
      (mockConflictCount() > 0 && request.conflict === "skip" ? mockConflictCount() : 0),
    elapsed_ms: 1180,
    warnings: [],
  };
}

async function mockTest(jobId, path, password) {
  const info = mockArchiveInfo(path, password);
  const job = { cancelled: false };
  mockJobs.set(jobId, job);
  const fileCount = info.entries.filter((e) => !e.is_dir).length;
  for (let i = 0; i <= 8; i += 1) {
    if (job.cancelled) {
      mockJobs.delete(jobId);
      throw "operation cancelled";
    }
    const frac = i / 8;
    mockEmit("krat://progress", {
      job_id: jobId,
      kind: "test",
      stage: "Verifying archive entries",
      current_path: "docs/spec.md",
      bytes_done: Math.round(info.total_size * frac),
      bytes_total: info.total_size,
      files_done: Math.round(fileCount * frac),
      files_total: fileCount,
      throughput_bps: 140 * 1024 * 1024,
      eta_secs: (1 - frac) * 0.8,
      elapsed_secs: frac * 0.8,
      message: null,
    });
    await sleep(100);
  }
  mockJobs.delete(jobId);
  const corrupt = path.toLowerCase().includes("corrupt");
  return {
    format: info.format,
    ok: !corrupt,
    files_checked: fileCount,
    bytes_verified: info.total_size,
    failures: corrupt ? ["docs/spec.md: CRC-32 mismatch (expected 4a2f1c33, got 00000000)"] : [],
    elapsed_ms: 836,
  };
}

function mockPendingRequest() {
  const params = new URLSearchParams(window.location.search);
  const mode = params.get("os");
  if (!mode) return null;
  window.history.replaceState(null, "", window.location.pathname + window.location.hash);
  if (mode === "extract") {
    return { action: "extract", paths: ["/Users/you/archives/handoff.7z"], preset: null };
  }
  if (mode === "compress-zip") {
    return { action: "compress", preset: "compatible", paths: ["/Users/you/Desktop/release-plan.txt", "/Users/you/Desktop/assets"] };
  }
  if (mode === "compress-zpaq") {
    return { action: "compress", preset: "extreme", paths: ["/Users/you/Desktop/release-plan.txt"] };
  }
  return null;
}


function mockShellQuote(path) {
  return `"${String(path).replace(/"/g, '\\"')}"`;
}

function mockPreview(args) {
  const info = mockArchiveInfo(args.path || "", args.password || "");
  const entry = info.entries.find((item) => item.path === args.entry);
  if (!entry) throw `entry '${args.entry}' was not found in the archive`;
  if (entry.is_dir) throw "folders cannot be previewed";
  if (entry.supported === false) throw `entry '${entry.path}' cannot be previewed: ${entry.unsupported_reason}`;
  const previewable = info.format === "zip" || (info.format === "7z" && !info.solid);
  if (!previewable) {
    throw "Quick Look preview is available for ZIP entries and non-solid 7z archives only. This archive is solid.";
  }
  const name = entry.path.toLowerCase();
  let kind = "text";
  let text;
  if (name.endsWith(".png") || name.endsWith(".jpg") || name.endsWith(".gif")) {
    kind = "hex";
    text = "89504e47 0d0a1a0a 0000000d 49484452  ....PNG\r\n00000010 00000400 00000280 08060000   ........\r\n00000020 00f4db57 4d000000 49444154   .......W...IDAT\r\n";
  } else if (name.endsWith("spec.md")) {
    text = "# Handoff spec\n\nKrat keeps archives readable and extraction honest.\n\n- Hash checksums before trusting a byte\n- Stage every file to a temp name first\n- Never write outside the chosen output folder\n";
  } else if (name.endsWith("main.rs")) {
    text = "fn main() {\n    println!(\"Krat preview sample\");\n}\n";
  } else if (name.endsWith("archive.rs")) {
    text = "pub struct Archive {\n    pub entries: Vec<Entry>,\n}\n\nimpl Archive {\n    pub fn len(&self) -> usize {\n        self.entries.len()\n    }\n}\n";
  } else if (name.endsWith("notes.txt")) {
    text = "Meeting notes\n\nShip the archiver window first.\nThen add legacy KGB reading.\n";
  } else if (name.endsWith("license")) {
    text = "MIT OR Apache-2.0\n\nKrat runs entirely on this machine.\n";
  } else {
    text = `${entry.path}\n\nPreview sample text for the ${info.format_label || info.format} archive entry.\n`;
  }
  return {
    kind,
    text,
    bytes_shown: entry.size,
    total_size: entry.size,
    truncated: false,
  };
}

function mockDiagnose(args) {
  const path = String(args.path || "");
  const lower = path.toLowerCase();
  const quoted = mockShellQuote(path);
  const cli_test = `krat t ${quoted}`;
  const cli_analyze = `krat analyze ${quoted}`;
  const ext = lower.includes(".") ? lower.slice(lower.lastIndexOf(".") + 1) : null;
  if (lower.includes("corrupt")) {
    return {
      path,
      size: 1284602,
      headHex: "37 7a bc af 27 1c 00 04 8f 2f 1c 3e 00 00 00 00",
      detected: "7z: 7-Zip archive",
      detectionError: null,
      extension: "7z",
      cliTest: cli_test,
      cliAnalyze: cli_analyze,
    };
  }
  if (lower.includes("not-an-archive") || lower.includes("notes.txt") || !ext || !["zip", "7z", "rar", "kgb", "zpaq"].includes(ext)) {
    return {
      path,
      size: 4210,
      headHex: "de ad be ef 00 01 02 03 6b 72 61 74 20 66 69 6c",
      detected: null,
      detectionError: "unrecognized archive signature (first bytes: de ad be ef 00 01 02 03)",
      extension: ext,
      cliTest: cli_test,
      cliAnalyze: cli_analyze,
    };
  }
  const labels = { zip: "ZIP: ZIP archive", "7z": "7z: 7-Zip archive", rar: "RAR: RAR 5 archive", kgb: "KGB: Krat KGB v1", zpaq: "ZPAQ: ZPAQ archive" };
  const heads = { zip: "50 4b 03 04 14 00 00 00 08 00 21 00", "7z": "37 7a bc af 27 1c 00 04 8f 2f 1c 3e", rar: "52 61 72 21 1a 07 01 00", kgb: "4b 52 41 54 4b 47 42 01", zpaq: "37 6b 53 74 a0 31 83 d3 8c b2 28 b0 d3" };
  return {
    path,
    size: 1284602,
    headHex: heads[ext],
    detected: labels[ext],
    detectionError: null,
    extension: ext,
    cliTest: cli_test,
    cliAnalyze: cli_analyze,
  };
}

function buildOpenResult(request, report, path) {
  const manifest = {
    schema: "krat-installer/v1",
    productName: request.productName || "Demo App",
    productVersion: request.productVersion || "1.0.0",
    publisher: request.publisher || "Krat Demo",
    installDirName: request.installDirName || "Demo App",
    tier: request.tier || "balanced",
    payloadFormat: "krat-payload/v1",
    payloadSize: report.payloadSize || 0,
    payloadFileCount: report.payloadFileCount || 0,
    payloadTotalBytes: report.payloadTotalBytes || 0,
    welcome: { title: request.welcomeTitle || "Welcome", body: request.welcomeBody || "..." },
    terms: {
      title: request.termsTitle || "Terms and Conditions",
      body: request.termsBody || "...",
      checkboxLabel: request.termsCheckboxLabel || "I accept the Terms and Conditions",
      requireAccept: Boolean(request.requireAccept),
    },
    sideImage: request.sideImageBase64 ? { mime: request.sideImageMime || "image/png", size: request.sideImageBase64.length } : null,
    signing: {
      signer: "Krat Archiver",
      keyId: "krat-archiver-01",
      algorithm: "Ed25519",
      signedAtUnix: Math.floor(Date.now() / 1000),
    },
    scan: report.scan || null,
    createdAtUnix: Math.floor(Date.now() / 1000),
  };
  const defaultDestination = `/Users/you/Applications/${manifest.installDirName}`;
  return {
    package: { packagePath: path, packageSize: report.packageSize || 0, manifest, signing: manifest.signing, scan: manifest.scan, createdAtUnix: manifest.createdAtUnix },
    verification: { verified: true, signer: "Krat Archiver", keyId: "krat-archiver-01", publicKey: "e".repeat(64), signedAtUnix: manifest.signing.signedAtUnix, trusted: true, trustDetail: "Signed by Krat Archiver developer identity" },
    sideImageDataUrl: null,
    defaultDestination: defaultDestination,
  };
}

async function mockInstallerBuild(jobId, request) {
  const job = { cancelled: false };
  mockJobs.set(jobId, job);
  const sources = request.sources || [];
  let totalBytes = 0;
  let files = 0;
  for (const source of sources) {
    const size = mockFsSize(source);
    totalBytes += size.total;
    files += size.files;
  }
  if (!totalBytes && sources.length) {
    totalBytes = sources.length * 65536;
    files = sources.length;
  }
  const tier = request.tier || "balanced";
  const spec = TIER_SPECS.find((item) => item.id === tier) || TIER_SPECS[2];
  const ratio = spec.ratio;
  const payloadSize = Math.round(totalBytes * ratio);
  const speedMap = { fastest: 400 * 1024 * 1024, quick: 120 * 1024 * 1024, balanced: 34 * 1024 * 1024, small: 8 * 1024 * 1024, smallest: 2 * 1024 * 1024 };
  const speed = speedMap[tier] || 30 * 1024 * 1024;
  const stages = [
    { stage: "Reading signing identity", from: 0, to: 0.06, ms: 150 },
    { stage: "Scanning sources with cloud antivirus", from: 0.06, to: 0.22, ms: 400 },
    { stage: `Compressing payload (${spec.label})`, from: 0.22, to: 0.9, ms: 900 },
    { stage: "Signing and sealing installer", from: 0.9, to: 1, ms: 150 },
  ];
  for (const stageInfo of stages) {
    const steps = 6;
    for (let i = 0; i <= steps; i += 1) {
      if (job.cancelled) {
        mockJobs.delete(jobId);
        throw "operation cancelled";
      }
      const frac = stageInfo.from + (stageInfo.to - stageInfo.from) * (i / steps);
      mockEmit("krat://progress", {
        job_id: jobId,
        kind: "installer",
        stage: stageInfo.stage,
        current_path: sources[0] ? basename(sources[0]) : null,
        bytes_done: Math.round(totalBytes * frac),
        bytes_total: totalBytes,
        files_done: Math.round(files * frac),
        files_total: files,
        throughput_bps: speed,
        eta_secs: Math.max(0, (totalBytes - Math.round(totalBytes * frac)) / Math.max(1, speed)),
        elapsed_secs: 0.1 + frac * 1.6,
        message: null,
      });
      await sleep(stageInfo.ms / steps);
    }
  }
  if (job.cancelled) {
    mockJobs.delete(jobId);
    throw "operation cancelled";
  }
  mockJobs.delete(jobId);
  mockEmit("krat://progress", {
    job_id: jobId,
    kind: "installer",
    stage: "Signed and ready",
    bytes_done: totalBytes,
    bytes_total: totalBytes,
    files_done: files,
    files_total: files,
    throughput_bps: speed,
    eta_secs: 0,
    elapsed_secs: 1.6,
    message: null,
  });
  const output = request.output || "/Users/you/Desktop/Krat Installer.kratinst";
  const report = {
    output,
    packageSize: payloadSize + 4096,
    payloadSize,
    payloadSha256: "d".repeat(64),
    payloadFileCount: files,
    payloadTotalBytes: totalBytes,
    tier,
    compressionLabel: spec.label,
    scan: {
      provider: "VirusTotal",
      filesScanned: files,
      clean: files,
      unknown: 0,
      malicious: 0,
      suspicious: 0,
      uploaded: request.uploadUnknown ? Math.min(files, 2) : 0,
      warnings: request.skipCloudScan ? ["Cloud scan skipped"] : [],
      scannedAtUnix: Math.floor(Date.now() / 1000),
    },
    verification: {
      verified: true,
      signer: "Krat Archiver",
      keyId: "krat-archiver-01",
      publicKey: "e".repeat(64),
      signedAtUnix: Math.floor(Date.now() / 1000),
      trusted: true,
      trustDetail: "Signed by Krat Archiver developer identity",
    },
    identity: {
      signer: "Krat Archiver",
      keyId: "krat-archiver-01",
      algorithm: "Ed25519",
      keyPath: "/Library/Application Support/dev.krat.archiver/identity.pem",
    },
    sideImageSize: request.sideImageBase64 ? request.sideImageBase64.length : 0,
    elapsedMs: 1600,
    warnings: [],
  };
  mockInstallerPackages.set(output, { request, report });
  return report;
}

function mockInstallerOpen(path) {
  const lower = String(path || "").toLowerCase();
  const stored = lower.endsWith(".kratinst") ? mockInstallerPackages.get(path) : null;
  if (stored) return buildOpenResult(stored.request, stored.report, path);
  if (lower.endsWith(".kratinst")) {
    const request = {
      sources: [],
      output: path,
      productName: "Demo App",
      productVersion: "1.0.0",
      publisher: "Krat Demo",
      installDirName: "Demo App",
      tier: "balanced",
      welcomeTitle: "Welcome to Demo App",
      welcomeBody: "Thank you for installing Demo App. This is a demonstration installer package built with Krat.",
      termsTitle: "Terms and Conditions",
      termsBody: "By installing Demo App you agree to the terms and conditions below.",
      termsCheckboxLabel: "I accept the Terms and Conditions",
      requireAccept: true,
      sideImageBase64: null,
      sideImageMime: null,
      apiKey: null,
      uploadUnknown: false,
      skipCloudScan: false,
    };
    const report = {
      output: path,
      packageSize: 2400000,
      payloadSize: 1800000,
      payloadSha256: "c".repeat(64),
      payloadFileCount: 12,
      payloadTotalBytes: 3000000,
      tier: "balanced",
      compressionLabel: "LZMA2",
      scan: {
        provider: "VirusTotal",
        filesScanned: 12,
        clean: 12,
        unknown: 0,
        malicious: 0,
        suspicious: 0,
        uploaded: 0,
        warnings: [],
        scannedAtUnix: Math.floor(Date.now() / 1000),
      },
      verification: {
        verified: true,
        signer: "Krat Archiver",
        keyId: "krat-archiver-01",
        publicKey: "e".repeat(64),
        signedAtUnix: Math.floor(Date.now() / 1000),
        trusted: true,
        trustDetail: "Signed by Krat Archiver developer identity",
      },
      sideImageSize: 0,
      elapsedMs: 900,
      warnings: [],
    };
    return buildOpenResult(request, report, path);
  }
  throw `Not a Krat installer package: ${path}`;
}

async function mockInstallerInstall(jobId, path, destination, acceptTerms) {
  const job = { cancelled: false };
  mockJobs.set(jobId, job);
  const stages = [
    { stage: "Verifying signature", from: 0, to: 0.15, ms: 150 },
    { stage: "Preparing destination", from: 0.15, to: 0.25, ms: 100 },
    { stage: "Extracting files", from: 0.25, to: 0.9, ms: 700 },
    { stage: "Writing receipt", from: 0.9, to: 1, ms: 100 },
  ];
  const files = 12;
  const bytesTotal = 1800000;
  const speed = 62 * 1024 * 1024;
  for (const stageInfo of stages) {
    const steps = 6;
    for (let i = 0; i <= steps; i += 1) {
      if (job.cancelled) {
        mockJobs.delete(jobId);
        throw "operation cancelled";
      }
      const frac = stageInfo.from + (stageInfo.to - stageInfo.from) * (i / steps);
      mockEmit("krat://progress", {
        job_id: jobId,
        kind: "installer",
        stage: stageInfo.stage,
        current_path: "Demo App.app",
        bytes_done: Math.round(bytesTotal * frac),
        bytes_total: bytesTotal,
        files_done: Math.round(files * frac),
        files_total: files,
        throughput_bps: speed,
        eta_secs: Math.max(0, (bytesTotal - Math.round(bytesTotal * frac)) / Math.max(1, speed)),
        elapsed_secs: 0.1 + frac * 1.05,
        message: null,
      });
      await sleep(stageInfo.ms / steps);
    }
  }
  if (job.cancelled) {
    mockJobs.delete(jobId);
    throw "operation cancelled";
  }
  mockJobs.delete(jobId);
  mockEmit("krat://progress", {
    job_id: jobId,
    kind: "installer",
    stage: "Installation complete",
    bytes_done: bytesTotal,
    bytes_total: bytesTotal,
    files_done: files,
    files_total: files,
    throughput_bps: speed,
    eta_secs: 0,
    elapsed_secs: 1.05,
    message: null,
  });
  const openInfo = mockInstallerOpen(path);
  const installedManifest = (openInfo && openInfo.package && openInfo.package.manifest) || {};
  return {
    productName: installedManifest.productName || "Demo App",
    productVersion: installedManifest.productVersion || "1.0.0",
    publisher: installedManifest.publisher || "Krat Demo",
    destination,
    filesExtracted: files,
    dirsCreated: 4,
    bytesWritten: bytesTotal,
    entriesSkipped: 0,
    payloadSha256: "c".repeat(64),
    signer: "Krat Archiver",
    keyId: "krat-archiver-01",
    trusted: true,
    receiptPath: `${destination}/.krat-installer-receipt.json`,
    warnings: [],
  };
}

export async function mockInvoke(cmd, args = {}) {
  if (cmd === "get_capabilities") {
    const platform = new URLSearchParams(window.location.search).get("platform") || "web-preview";
    return { version: "0.3.0", zpaq: true, rarCreator: true, platform, arch: "demo", homeDir: "/Users/you" };
  }
  if (cmd === "read_directory") return mockReadDirectory(args.path);
  if (cmd === "pick_files") {
    return ["/Users/you/Desktop/release-plan.txt", "/Users/you/Desktop/design-review.md"];
  }
  if (cmd === "pick_folder") return "/Users/you/backups";
  if (cmd === "pick_archive") {
    const override = new URLSearchParams(window.location.search).get("pickArchive");
    return override || "/Users/you/archives/handoff.7z";
  }
  if (cmd === "pick_save") {
    const name = args.defaultName || `archive.${args.extension || "zip"}`;
    if (args.extension === "kratinst" || /\.kratinst$/i.test(name || "")) {
      return `/Users/you/Desktop/${name}`;
    }
    return `/Users/you/backups/${name}`;
  }
  if (cmd === "install_finder_actions") {
    mockFinderInstalled = true;
    return {
      installed: true,
      paths: ["~/Library/Services/Compress with Krat (.zip).workflow", "~/Library/Services/Compress with Krat (.zpaq).workflow"],
      message: "Preview: the desktop app would install both Finder Quick Actions for right-click compression.",
    };
  }
  if (cmd === "finder_actions_status" || cmd === "set_finder_actions") {
    if (cmd === "set_finder_actions") mockFinderInstalled = Boolean(args.enabled);
    const platform = new URLSearchParams(window.location.search).get("platform") || "web-preview";
    const isWindows = platform === "windows";
    return {
      supported: platform !== "linux",
      installed: mockFinderInstalled,
      detail: isWindows
        ? mockFinderInstalled
          ? "4/4 Explorer context menu entries registered"
          : "0/4 Explorer context menu entries registered"
        : mockFinderInstalled
          ? "Both Finder Quick Actions are installed."
          : "Finder Quick Actions are not installed.",
    };
  }
  if (cmd === "load_ui_state") return mockLoadUiState();
  if (cmd === "save_ui_state") return mockSaveUiState(args.state);
  if (cmd === "check_conflicts_cmd") {
    mockArchiveInfo(args.archive || "", args.password || "");
    const count = mockConflictCount();
    const files = mockEntries.filter((entry) => !entry.is_dir);
    return {
      count,
      total_files: files.length,
      sample: files.slice(0, Math.min(count, 5)).map((entry) => entry.path),
    };
  }
  if (cmd === "extract_and_open_cmd") {
    mockArchiveInfo(args.archive || "", args.password || "");
    await sleep(160);
    return `/tmp/krat-open/${basename(args.entry || "entry.txt")}`;
  }
  if (cmd === "update_archive_cmd") return mockUpdate(args.jobId, args.request || {});
  if (cmd === "delete_entries_cmd") return mockEdit(args.jobId, args.request || {}, "delete");
  if (cmd === "rename_entry_cmd") return mockEdit(args.jobId, args.request || {}, "rename");
  if (cmd === "convert_archive_cmd") return mockEdit(args.jobId, args.request || {}, "convert");
  if (cmd === "check_for_updates_cmd") return mockCheckForUpdates();
  if (cmd === "download_update_cmd") return mockDownloadUpdate(args.jobId, args);
  if (cmd === "open_downloaded_update_cmd") {
    showToast(`Preview: opened ${args.path}`);
    return args.path;
  }
  if (cmd === "take_pending_request") return mockPendingRequest();
  if (cmd === "analyze_paths_cmd") return mockAnalyze(args.jobId, args.paths || []);
  if (cmd === "create_archive_cmd") return mockCreate(args.jobId, args.request || {});
  if (cmd === "list_archive_cmd") return mockArchiveInfo(args.path || "", args.password || "");
  if (cmd === "extract_archive_cmd") return mockExtract(args.jobId, args.request || {});
  if (cmd === "test_archive_cmd") return mockTest(args.jobId, args.path || "", args.password || "");
  if (cmd === "cancel_job") {
    const job = mockJobs.get(args.jobId);
    if (job) job.cancelled = true;
    return null;
  }
  if (cmd === "resource_estimate") {
    return resourceEstimateSync(args.format, args.level == null ? 6 : args.level);
  }
  if (cmd === "process_memory") {
    const active = Array.from(state.jobModes.values());
    if (active.length) {
      const mode = active[active.length - 1];
      const p = state[mode] && state[mode].lastProgress;
      const forecast = (state[mode] && state[mode].ramForecast) || 120;
      const frac = p && p.bytes_total > 0 ? Math.min(1, p.bytes_done / p.bytes_total) : 0.4;
      return Math.round(Math.min(forecast * 0.94, forecast * (0.35 + frac * 0.55)) * 1024 * 1024);
    }
    return 118 * 1024 * 1024;
  }
  if (cmd === "preview_entry_cmd") return mockPreview(args);
  if (cmd === "rename_file") {
    const from = String(args.from || "");
    const name = String(args.newName || "").trim();
    if (!name || name.includes("/") || name.includes("\\") || name === "." || name === "..") throw "Enter a plain file name without folder separators.";
    const idx = Math.max(from.lastIndexOf("/"), from.lastIndexOf("\\"));
    return idx >= 0 ? `${from.slice(0, idx + 1)}${name}` : name;
  }
  if (cmd === "diagnose_file") return mockDiagnose(args);
  if (cmd === "reveal_path") return null;
  if (cmd === "installer_identity_cmd") {
    return {
      signer: "Krat Archiver",
      keyId: "krat-archiver-01",
      publicKey: "e".repeat(64),
      algorithm: "Ed25519",
      keyPath: "/Library/Application Support/dev.krat.archiver/identity.pem",
    };
  }
  if (cmd === "installer_pick_image_cmd") {
    return "/Users/you/Desktop/assets/cover.png";
  }
  if (cmd === "installer_read_image_cmd") {
    const path = args.path || "";
    return {
      mime: "image/png",
      base64: TINY_PNG_BASE64,
      sha256: TINY_PNG_SHA256,
      size: TINY_PNG_BASE64.length * 3 / 4,
      dataUrl: TINY_PNG_DATA_URL,
      name: basename(path) || "image.png",
    };
  }
  if (cmd === "installer_estimate_cmd") {
    const sources = args.sources || [];
    let totalBytes = 0;
    let files = 0;
    let dirs = 0;
    for (const source of sources) {
      const size = mockFsSize(source);
      totalBytes += size.total;
      files += size.files;
      dirs += size.dirs;
    }
    if (totalBytes === 0 && sources.length) {
      totalBytes = sources.length * 65536;
      files = sources.length;
      dirs = 1;
    }
    return {
      totalBytes,
      files,
      dirs,
      tiers: TIER_SPECS.map((spec) => ({
        ...spec,
        available: true,
        estimatedBytes: Math.round(totalBytes * spec.ratio),
      })),
      warnings: [],
    };
  }
  if (cmd === "installer_build_cmd") return mockInstallerBuild(args.jobId, args.request || {});
  if (cmd === "installer_open_cmd") return mockInstallerOpen(args.path || "");
  if (cmd === "installer_install_cmd") return mockInstallerInstall(args.jobId, args.path || "", args.destination || "", args.acceptTerms || false);
  if (cmd === "pick_installer_cmd") return "/Users/you/Desktop/Demo.kratinst";
  if (cmd === "installer_export_cmd") {
    await sleep(450);
    const output = args.outputPath || "/Users/you/Desktop/Demo_Installer.dmg";
    const ext = String(output).toLowerCase().endsWith(".exe") ? "exe" : "dmg";
    return {
      output,
      format: ext,
      size: 30 * 1024 * 1024,
      signed: false,
      signer: "ad-hoc",
      bundledRuntime: true,
      warnings: ["Preview: standalone export simulated; configure OS signing credentials for a signed artifact."],
    };
  }
  throw new Error(`Unknown command: ${cmd}`);
}
