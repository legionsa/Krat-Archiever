import { state, PRESETS, FORMAT_LABEL, mockEmit } from "./util.js";

const mockJobs = new Map();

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
  const locked = lower.includes("locked") || lower.includes("vault") || lower.includes("encrypted");
  if (locked) {
    if (!password) throw "a password is required";
    if (password !== "krat") throw "wrong password";
  }
  const ext = lower.includes(".") ? lower.slice(lower.lastIndexOf(".") + 1) : "7z";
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
    format_label: FORMAT_LABEL[format] || format.toUpperCase(),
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
          : `PAQ6 lineage -m${request.level == null ? 3 : request.level}`;
  const stages = [
    { stage: "Checksumming inputs", from: 0, to: 0.08, ms: 240 },
    {
      stage: `Compressing solid stream (${compLabel})`,
      from: 0.08,
      to: 0.95,
      ms: preset.id === "legacy-kgb" ? 2200 : 1500,
    },
    { stage: "Sealing archive", from: 0.95, to: 1, ms: 240 },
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
    elapsed_ms: 2140,
    warnings: [],
  };
}

async function mockExtract(jobId, request) {
  const info = state.open.info || mockArchiveInfo(request.archive, request.password);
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
    entries_skipped: Math.max(0, info.entries.filter((e) => !e.is_dir && !e.is_symlink && e.supported).length - fileEntries.length),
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

export async function mockInvoke(cmd, args = {}) {
  if (cmd === "get_capabilities") {
    return { version: "0.1.0", zpaq: true, platform: "web-preview", arch: "demo" };
  }
  if (cmd === "pick_files") {
    return [
      "/Users/you/backups/site-2026/index.html",
      "/Users/you/backups/site-2026/app.js",
      "/Users/you/backups/notes.md",
    ];
  }
  if (cmd === "pick_folder") return "/Users/you/backups/site-2026";
  if (cmd === "pick_archive") return "/Users/you/archives/handoff.7z";
  if (cmd === "pick_save") {
    const name = args.defaultName || `archive.${args.extension || "zip"}`;
    return `/Users/you/backups/${name}`;
  }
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
  if (cmd === "reveal_path") return null;
  throw new Error(`Unknown command: ${cmd}`);
}
