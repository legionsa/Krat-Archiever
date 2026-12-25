import {
  $,
  state,
  app,
  esc,
  formatBytes,
  formatMs,
  basename,
  dirname,
  newJobId,
  errorMessage,
  isCancelledMessage,
  uniqueItems,
} from "./util.js";
import {
  invoke,
  pickFiles,
  pickFolder,
  pickSave,
  installerIdentity,
  installerPickImage,
  installerReadImage,
  installerEstimate,
  buildInstaller,
  openInstaller,
  installInstaller,
  pickInstaller,
  exportInstaller,
  revealPath,
} from "./bridge.js";
import * as browser from "./browser.js";
import {
  cancelModeJob,
  maybeStopRamPolling,
  progressPanelHtml,
  startRamPolling,
  updateProgressUI,
} from "./progress.js";
import { errorPanelHtml, warningNotes, loadingPanelHtml, resultStats } from "./ui.js";

const TIER_ORDER = ["fastest", "quick", "balanced", "small", "smallest"];

const STATIC_TIERS = {
  fastest: { id: "fastest", label: "Fastest", tagline: "Store · no compression · instant packing", packSpeed: "Instant", installSpeed: "Instant", compressRamMb: 8, extractRamMb: 8 },
  quick: { id: "quick", label: "Quick", tagline: "Light deflate · fast packing and unpacking", packSpeed: "Fast", installSpeed: "Fast", compressRamMb: 16, extractRamMb: 8 },
  balanced: { id: "balanced", label: "Balanced", tagline: "Solid LZMA2 · the everyday sweet spot", packSpeed: "Minutes per GB", installSpeed: "Fast", compressRamMb: 96, extractRamMb: 32 },
  small: { id: "small", label: "Small", tagline: "Higher compression · smaller download", packSpeed: "Slow", installSpeed: "Minutes per GB", compressRamMb: 192, extractRamMb: 64 },
  smallest: { id: "smallest", label: "Smallest", tagline: "Maximum compression · slowest packing", packSpeed: "Very slow", installSpeed: "Slow", compressRamMb: 384, extractRamMb: 128 },
};

function tierStatic(id) {
  return STATIC_TIERS[id] || STATIC_TIERS.balanced;
}

function installDirFromProductName(name) {
  return String(name || "")
    .replace(/[^a-z0-9]+/gi, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "")
    .toLowerCase() || "krat-installer";
}

let installDirUserEdited = false;
let estimateTimer = null;

function installerBusy() {
  return state.installer.status === "running";
}

export function isBusy() {
  return installerBusy();
}

function blocker() {
  const s = state.installer;
  if (!s.items.length) return "Add files or a folder to start.";
  if (!String(s.productName || "").trim()) return "Enter a product name.";
  if (!String(s.productVersion || "").trim()) return "Enter a product version.";
  if (!String(s.installDirName || "").trim()) return "Enter a default install folder name.";
  if (!String(s.welcomeTitle || "").trim()) return "Enter a welcome page title.";
  if (!String(s.welcomeBody || "").trim()) return "Enter a welcome page message.";
  if (!String(s.termsTitle || "").trim()) return "Enter a terms page title.";
  if (s.requireAccept && !String(s.termsBody || "").trim()) return "Enter terms text or disable the acceptance checkbox.";
  if (!s.output || !s.output.trim()) return "Choose where to save the installer.";
  if (!TIER_ORDER.includes(s.tier)) return "Choose a compression tier.";
  return "";
}

function estimateFor(tierId) {
  const estimate = state.installer.estimate;
  if (!estimate || !Array.isArray(estimate.tiers)) return null;
  return estimate.tiers.find((t) => t && t.id === tierId) || null;
}

function normalizeEstimate(raw) {
  const tiers = (((raw && raw.tiers) || [])).map((tier) => ({
    ...tier,
    id: tier.id || tier.tier,
    label: tier.label || tier.tier || "Tier",
    tagline: tier.tagline || "",
    available: tier.available !== false,
    estimated_bytes: Number(tier.estimatedBytes ?? tier.estimated_bytes ?? 0),
    ratio: Number(tier.ratio ?? 0),
    compress_ram_mb: Number(tier.compressRamMb ?? tier.compress_ram_mb ?? 0),
    extract_ram_mb: Number(tier.extractRamMb ?? tier.extract_ram_mb ?? 0),
    pack_speed: tier.packSpeed || tier.pack_speed || "",
    install_speed: tier.installSpeed || tier.install_speed || "",
  }));
  return {
    ...(raw || {}),
    total_bytes: Number((raw && (raw.totalBytes ?? raw.total_bytes)) ?? 0),
    files: Number((raw && raw.files) || 0),
    dirs: Number((raw && raw.dirs) || 0),
    tiers,
    warnings: (raw && raw.warnings) || [],
  };
}

function normalizeInstallReport(raw, manifest, fallbackDestination) {
  const report = raw || {};
  const signing = (manifest && manifest.signing) || {};
  return {
    ...report,
    productName: report.productName ?? report.product_name ?? manifest.productName ?? "",
    productVersion: report.productVersion ?? report.product_version ?? manifest.productVersion ?? "",
    publisher: report.publisher ?? manifest.publisher ?? "",
    destination: report.destination ?? fallbackDestination ?? "",
    filesExtracted: Number(report.filesExtracted ?? report.files_extracted ?? 0),
    dirsCreated: Number(report.dirsCreated ?? report.dirs_created ?? 0),
    bytesWritten: Number(report.bytesWritten ?? report.bytes_written ?? 0),
    entriesSkipped: Number(report.entriesSkipped ?? report.entries_skipped ?? 0),
    payloadSha256: report.payloadSha256 ?? report.payload_sha256 ?? "",
    signer: report.signer ?? signing.signer ?? "Krat Archiver",
    keyId: report.keyId ?? report.key_id ?? signing.keyId ?? "",
    trusted: report.trusted !== false,
    receiptPath: report.receiptPath ?? report.receipt_path ?? "",
    warnings: report.warnings || [],
  };
}

async function refreshEstimate() {
  const s = state.installer;
  const requestId = ++s.estimateRequest;
  clearTimeout(estimateTimer);
  if (!s.items.length) {
    s.estimate = null;
    s.estimateLoading = false;
    if (state.drawer.type === "installer") renderDrawer();
    return;
  }
  s.estimateLoading = true;
  if (state.drawer.type === "installer") renderDrawer();
  estimateTimer = setTimeout(async () => {
    try {
      const estimate = await installerEstimate(s.items.map((item) => item.path));
      if (requestId !== s.estimateRequest) return;
      s.estimate = normalizeEstimate(estimate);
      s.estimateLoading = false;
      if (!installDirUserEdited && s.productName && (!s.installDirName || s.installDirName === installDirFromProductName(""))) {
        s.installDirName = installDirFromProductName(s.productName);
      }
      const total = Number(estimate.total_bytes) || 0;
      const tierEst = estimateFor(s.tier);
      s.ramForecast = tierEst && tierEst.compress_ram_mb ? tierEst.compress_ram_mb : null;
    } catch {
      if (requestId !== s.estimateRequest) return;
      s.estimate = null;
      s.estimateLoading = false;
    }
    if (state.drawer.type === "installer") renderDrawer();
  }, 300);
}

function tierCardHtml(tierId) {
  const s = state.installer;
  const estimate = s.estimate;
  const available = estimate && estimate.tiers && estimate.tiers.some((t) => t && t.id === tierId && t.available !== false);
  const tier = estimateFor(tierId) || tierStatic(tierId);
  const selected = s.tier === tierId;
  const total = Number(estimate && estimate.total_bytes) || 0;
  const estBytes = Number(tier.estimated_bytes) || 0;
  const ratio = total > 0 ? estBytes / total : 0;
  const packRam = Number(tier.compress_ram_mb) || 0;
  const extractRam = Number(tier.extract_ram_mb) || 0;
  const disabled = !available;
  return `<label class="tier-option${selected ? " selected" : ""}${disabled ? " disabled" : ""}">
    <input type="radio" name="installer-tier" value="${esc(tierId)}" data-installer-field="tier"${selected ? " checked" : ""}${disabled ? " disabled" : ""}>
    <span class="tier-mark" aria-hidden="true"></span>
    <div class="tier-main">
      <span class="tier-name">${esc(tier.label || tierId)}</span>
      <span class="tier-tagline">${esc(tier.tagline || "")}</span>
    </div>
    <div class="tier-figures">
      <div class="tier-est">
        <strong>${estBytes ? formatBytes(estBytes) : "—"}</strong>
        <span>${total > 0 ? `· ${(ratio * 100).toFixed(0)}%` : ""}</span>
      </div>
      <div class="tier-speed"><strong>Pack</strong> <span>${esc(tier.packSpeed || "")}</span></div>
      <div class="tier-speed"><strong>Install</strong> <span>${esc(tier.installSpeed || "")}</span></div>
      <div class="tier-ram"><strong>${packRam} MB</strong> <span>pack RAM</span></div>
    </div>
    ${disabled ? '<span class="tier-lock">Unavailable</span>' : ""}
  </label>`;
}

function identityHtml() {
  const s = state.installer;
  const id = s.identity;
  if (!id) {
    return `<div class="identity-strip"><span class="identity-label">Signing identity</span><span class="identity-value">Loading…</span></div>`;
  }
  return `<div class="identity-strip">
    <span class="identity-label">Signed with ${esc(id.signer || "Krat Archiver")}</span>
    <span class="identity-value">key ${esc(id.keyId || "")} · ${esc(id.algorithm || "")}</span>
    ${id.keyPath || id.key_path ? `<span class="identity-key">${esc(id.keyPath || id.key_path)}</span>` : ""}
  </div>`;
}

function sourcesHtml() {
  const s = state.installer;
  if (!s.items.length) {
    return `<p class="empty-sources">Nothing added yet. Add files or a folder.</p>`;
  }
  return `<div class="sources-list">${s.items
    .map((item, index) => {
      const kind = item.kind === "folder" ? "Folder" : "File";
      return `<div class="source-row">
        <span class="source-kind">${esc(kind)}</span>
        <span class="source-path">${esc(item.path)}</span>
        <button class="icon-btn" type="button" data-action="installer-remove-item" data-index="${index}" aria-label="Remove ${esc(basename(item.path))}">×</button>
      </div>`;
    })
    .join("")}</div>`;
}

function formHtml() {
  const s = state.installer;
  const tiers = (s.estimate && s.estimate.tiers && s.estimate.tiers.length ? s.estimate.tiers : TIER_ORDER).map((t) => t && t.id ? t.id : t).filter(Boolean);
  const tierCards = (tiers.length ? tiers : TIER_ORDER).map(tierCardHtml).join("");
  const est = s.estimate;
  const totalBytes = Number(est && est.total_bytes) || 0;
  const fileCount = Number(est && est.files) || 0;
  const dirCount = Number(est && est.dirs) || 0;
  const totalLabel = totalBytes ? formatBytes(totalBytes) : "—";
  const warnings = Array.isArray(est && est.warnings) ? est.warnings : [];
  const tierEst = estimateFor(s.tier);
  const estBytes = Number(tierEst && tierEst.estimated_bytes) || 0;
  const ratio = totalBytes > 0 ? estBytes / totalBytes : 0;
  const defaultOutput = s.output || (s.items.length ? joinSuggestedOutput() : "");
  const block = blocker();
  return `<div class="installer-form">
    ${identityHtml()}
    <hr class="hairline">

    <div class="field-block">
      <div class="panel-head">
        <span class="field-label">Sources</span>
        <div class="panel-actions">
          <button class="pill pill-sm" type="button" data-action="installer-add-files">Add files</button>
          <button class="pill pill-sm" type="button" data-action="installer-add-folder">Add folder</button>
          <button class="text-btn" type="button" data-action="installer-clear">Clear</button>
        </div>
      </div>
      <div id="installer-sources">${sourcesHtml()}</div>
      <p class="field-hint">${fileCount || totalBytes ? `<strong>${fileCount}</strong> file${fileCount === 1 ? "" : "s"} · ${totalLabel} uncompressed${dirCount ? ` · ${dirCount} folder${dirCount === 1 ? "" : "s"}` : ""}` : ""}</p>
    </div>
    <hr class="hairline">

    <fieldset class="preset-fieldset">
      <legend class="field-label">Compression tier</legend>
      <div class="tier-list">${tierCards}</div>
      ${warnings.length ? warningNotes(warnings) : ""}
    </fieldset>
    <hr class="hairline">

    <div class="field-row">
      <div class="field-block">
        <label class="field-label" for="installer-product-name">Product name</label>
        <input id="installer-product-name" class="text-input" type="text" spellcheck="false" autocomplete="off" data-installer-field="product-name" placeholder="My Product" value="${esc(s.productName)}">
      </div>
      <div class="field-block">
        <label class="field-label" for="installer-product-version">Version</label>
        <input id="installer-product-version" class="text-input" type="text" spellcheck="false" autocomplete="off" data-installer-field="product-version" placeholder="1.0.0" value="${esc(s.productVersion)}">
      </div>
    </div>
    <div class="field-row">
      <div class="field-block">
        <label class="field-label" for="installer-publisher">Publisher</label>
        <input id="installer-publisher" class="text-input" type="text" spellcheck="false" autocomplete="off" data-installer-field="publisher" placeholder="Krat Archiver" value="${esc(s.publisher)}">
      </div>
      <div class="field-block">
        <label class="field-label" for="installer-install-dir">Default install folder name</label>
        <input id="installer-install-dir" class="text-input" type="text" spellcheck="false" autocomplete="off" data-installer-field="install-dir" placeholder="${esc(installDirFromProductName(s.productName))}" value="${esc(s.installDirName)}">
      </div>
    </div>
    <hr class="hairline">

    <div class="field-block">
      <label class="field-label" for="installer-welcome-title">Welcome page title</label>
      <input id="installer-welcome-title" class="text-input" type="text" spellcheck="false" data-installer-field="welcome-title" placeholder="Welcome" value="${esc(s.welcomeTitle)}">
    </div>
    <div class="field-block">
      <label class="field-label" for="installer-welcome-body">Welcome page body</label>
      <textarea id="installer-welcome-body" class="text-input" data-installer-field="welcome-body" rows="4" spellcheck="false" placeholder="A short welcome message for the installer.">${esc(s.welcomeBody)}</textarea>
    </div>
    <hr class="hairline">

    <div class="field-block">
      <label class="field-label" for="installer-terms-title">Terms page title</label>
      <input id="installer-terms-title" class="text-input" type="text" spellcheck="false" data-installer-field="terms-title" placeholder="Terms and Conditions" value="${esc(s.termsTitle)}">
    </div>
    <div class="field-block">
      <label class="field-label" for="installer-terms-body">Terms page body</label>
      <textarea id="installer-terms-body" class="text-input" data-installer-field="terms-body" rows="6" spellcheck="false" placeholder="Terms and conditions text…">${esc(s.termsBody)}</textarea>
    </div>
    <div class="check-row">
      <input type="checkbox" id="installer-require-accept" data-installer-field="require-accept"${s.requireAccept ? " checked" : ""}>
      <label for="installer-require-accept">Require accepting terms before installing</label>
    </div>
    <div class="field-block">
      <label class="field-label" for="installer-terms-label">Acceptance checkbox label</label>
      <input id="installer-terms-label" class="text-input" type="text" spellcheck="false" data-installer-field="terms-label" placeholder="I accept the Terms and Conditions" value="${esc(s.termsCheckboxLabel)}">
    </div>
    <hr class="hairline">

    <div class="field-block">
      <div class="panel-head">
        <span class="field-label">Side image</span>
        <div class="panel-actions">
          <button class="pill pill-sm" type="button" data-action="installer-import-image">Import image</button>
          <button class="text-btn${!s.sideImage ? " hidden" : ""}" type="button" data-action="installer-clear-image">Remove</button>
        </div>
      </div>
      <div class="image-preview${s.sideImage ? "" : " hidden"}">
        <img class="preview-thumb" src="${esc(s.sideImage && s.sideImage.dataUrl ? s.sideImage.dataUrl : "")}" alt="Side image preview">
      </div>
      <p class="field-hint">PNG, JPEG or WebP, at most 2 MiB. Shown on the left of the installer welcome and terms pages.</p>
    </div>

    <div class="field-block">
      <legend class="field-label">Cloud antivirus</legend>
      <p class="field-hint">Packages are scanned with VirusTotal before packing using a free public API key. Files not found in VirusTotal can be uploaded (32 MiB limit each).</p>
      <div class="field-block">
        <label class="field-label" for="installer-api-key">VirusTotal API key</label>
        <input id="installer-api-key" class="text-input" type="password" autocomplete="new-password" data-installer-field="api-key" placeholder="Not stored; set VIRUSTOTAL_API_KEY to persist" value="${esc(s.apiKey)}">
      </div>
      <div class="check-row">
        <input type="checkbox" id="installer-upload-unknown" data-installer-field="upload-unknown"${s.uploadUnknown ? " checked" : ""}>
        <label for="installer-upload-unknown">Upload files not found in VirusTotal (≤32 MiB each)</label>
      </div>
      <div class="check-row">
        <input type="checkbox" id="installer-skip-cloud-scan" data-installer-field="skip-cloud-scan"${s.skipCloudScan ? " checked" : ""}>
        <label for="installer-skip-cloud-scan">Skip cloud scan (not recommended)</label>
      </div>
      <p class="field-hint">No key entered and no VIRUSTOTAL_API_KEY in the environment means the package is built without a cloud scan.</p>
    </div>
    <hr class="hairline">

    <div class="field-block" id="installer-output-block">
      <label class="field-label" for="installer-output">Installer output</label>
      <div class="input-row">
        <input id="installer-output" class="text-input" type="text" spellcheck="false" autocomplete="off" data-installer-field="output" placeholder="Choose where to save the installer" value="${esc(defaultOutput)}">
        <button class="pill pill-sm" type="button" data-action="installer-pick-output">Choose location</button>
      </div>
    </div>
    <div class="summary-line" data-installer-summary>
      <span><strong>${tierEst ? tierEst.label : "—"}</strong> tier · ≈ ${estBytes ? formatBytes(estBytes) : "—"} (${totalBytes > 0 ? (ratio * 100).toFixed(1) : 0}%)</span>
      <span><strong>${Math.round(((tierEst && tierEst.compress_ram_mb) || 0))} MB</strong> peak pack RAM</span>
      <span><strong>${Math.round(((tierEst && tierEst.extract_ram_mb) || 0))} MB</strong> peak unpack RAM</span>
    </div>
    <div class="form-actions">
      <button class="pill pill-primary" type="button" id="installer-start" data-action="installer-start">${block ? "Fix the blockers above" : "Build signed installer"}</button>
      <span class="field-hint" id="installer-blocker">${esc(block)}</span>
    </div>
  </div>`;
}

function joinSuggestedOutput() {
  const s = state.installer;
  const stem = s.productName ? stripInstallerName(s.productName) : "installer";
  const parent = s.items.length ? dirname(s.items[0].path) : (state.browser.path || null);
  return joinPath(parent, `${stem}.kratinst`);
}

function stripInstallerName(name) {
  return String(name || "")
    .replace(/[^a-z0-9]+/gi, "_")
    .replace(/_+/g, "_")
    .replace(/^_|_$/g, "")
    .slice(0, 60) || "installer";
}

function joinPath(dir, name) {
  if (!dir) return name;
  if (dir === "/") return `/${name}`;
  return `${dir.replace(/\/+$/, "")}/${name}`;
}

function standaloneExportExt() {
  if (state.caps.platform === "macos") return "dmg";
  if (state.caps.platform === "windows") return "exe";
  return null;
}

function standaloneExportButtonHtml() {
  const ext = standaloneExportExt();
  if (!ext) return "";
  const exporting = Boolean(state.installer.exporting);
  return `<button class="pill" type="button" data-action="installer-export"${exporting ? " disabled" : ""}>${exporting ? "Exporting…" : `Export standalone .${ext}`}</button>`;
}

function resultHtml(report) {
  const verification = report && report.verification || {};
  const scan = report && report.scan || {};
  const trusted = Boolean(verification.trusted);
  const total = Number(report && report.payloadTotalBytes) || 0;
  const payload = Number(report && report.payloadSize) || 0;
  const ratio = total > 0 ? payload / total : 0;
  return `<div class="result-panel">
    <p class="result-kicker">Installer ${report && report.tier ? `${report.tier} · ` : ""}built</p>
    <p class="result-big">${trusted ? "Signed" : "Unsigned"}</p>
    <p class="result-line">${esc((verification && verification.signer) || "Krat Archiver")} · key ${esc(verification && verification.keyId || "—")} · ${trusted ? "verified and trusted" : "signature could not be verified"}</p>
    <p class="result-line result-dest">${esc(report && report.output || "")}</p>
    ${resultStats([
      { value: `${formatBytes(report && report.packageSize || 0)}`, label: "installer package" },
      { value: `${formatBytes(payload)} → ${formatBytes(total)}`, label: "payload ratio" },
      { value: `${(ratio * 100).toFixed(1)}%`, label: "compressed share" },
      { value: formatMs(report && report.elapsedMs), label: "elapsed" },
    ])}
    <div class="installer-scan">
      <span class="field-label">Cloud scan</span>
      <span>${scan && scan.provider ? esc(scan.provider) : "—"}</span>
      <span>${scan && scan.filesScanned != null ? String(scan.filesScanned) : "—"} scanned</span>
      <span>${scan && scan.clean != null ? String(scan.clean) : "—"} clean</span>
      <span>${scan && scan.unknown != null ? String(scan.unknown) : "—"} unknown</span>
      <span>${scan && scan.malicious != null ? String(scan.malicious) : "—"} malicious</span>
      <span>${scan && scan.suspicious != null ? String(scan.suspicious) : "—"} suspicious</span>
      <span>${scan && scan.uploaded != null ? String(scan.uploaded) : "—"} uploaded</span>
    </div>
    ${warningNotes(Array.isArray(scan && scan.warnings) ? scan.warnings : [])}
    ${warningNotes(Array.isArray(report && report.warnings) ? report.warnings : [])}
    ${state.installer.exported ? `<p class="result-line result-dest">Standalone ${esc(String(state.installer.exported.format || "").toUpperCase())} exported: ${esc(state.installer.exported.output || "")}${state.installer.exported.signed ? ` · signed (${esc(state.installer.exported.signer || "OS")})` : " · unsigned/ad-hoc"}</p>${warningNotes(Array.isArray(state.installer.exported.warnings) ? state.installer.exported.warnings : [])}` : ""}
    <div class="result-actions">
      <button class="pill pill-primary" type="button" data-action="installer-reveal">Reveal installer</button>
      ${standaloneExportButtonHtml()}
      <button class="pill" type="button" data-action="installer-reset">Create another</button>
      <button class="pill" type="button" data-action="installer-done">Done</button>
    </div>
  </div>`;
}

export function renderDrawer() {
  if (state.drawer.type !== "installer") return;
  const s = state.installer;
  app.updateDrawerHeader({ eyebrow: "{ Installer }", title: "Installer Builder" });
  const host = $("#drawer-body");
  if (!host) return;
  if (s.status === "running") {
    host.innerHTML = progressPanelHtml({
      mode: "installer",
      kicker: "Building installer",
      progress: s.lastProgress,
      cancelAction: "installer-cancel",
      hint: "The package is signed and written atomically; a partial installer is removed on cancel.",
    });
    if (s.lastProgress) updateProgressUI("installer", s.lastProgress);
    return;
  }
  if (s.status === "done" && s.report) {
    host.innerHTML = resultHtml(s.report);
    return;
  }
  if (s.status === "cancelled") {
    host.innerHTML = errorPanelHtml({
      label: "Cancelled",
      title: "Build cancelled.",
      message: "Krat stopped the job and removed any partial installer. Your settings are still here.",
      actions: [
        { action: "installer-start", label: "Build again", primary: true },
        { action: "installer-reset", label: "Back to setup" },
      ],
    });
    return;
  }
  if (s.status === "error") {
    host.innerHTML = errorPanelHtml({
      label: "Build failed",
      title: "The installer was not written.",
      message: s.error || "Unknown error",
      actions: [
        { action: "installer-start", label: "Try again", primary: true },
        { action: "installer-reset", label: "Back to setup" },
      ],
    });
    return;
  }
  host.innerHTML = formHtml();
  updateInstallerFormDom();
}

function updateInstallerFormDom() {
  const s = state.installer;
  const start = $("#installer-start");
  const block = blocker();
  if (start) {
    start.disabled = Boolean(block) || s.estimateLoading;
    start.textContent = block ? "Fix the blockers above" : "Build signed installer";
  }
  const blockerEl = $("#installer-blocker");
  if (blockerEl) blockerEl.textContent = block || "";
  const output = $("#installer-output");
  if (output && output.value !== s.output) output.value = s.output;
  const summary = document.querySelector("[data-installer-summary]");
  if (summary) {
    const est = s.estimate;
    const totalBytes = Number(est && est.total_bytes) || 0;
    const tierEst = estimateFor(s.tier);
    const estBytes = Number(tierEst && tierEst.estimated_bytes) || 0;
    const ratio = totalBytes > 0 ? estBytes / totalBytes : 0;
    summary.innerHTML = `<span><strong>${tierEst ? tierEst.label : "—"}</strong> tier · ≈ ${estBytes ? formatBytes(estBytes) : "—"} (${totalBytes > 0 ? (ratio * 100).toFixed(1) : 0}%)</span><span><strong>${Math.round(((tierEst && tierEst.compress_ram_mb) || 0))} MB</strong> peak pack RAM</span><span><strong>${Math.round(((tierEst && tierEst.extract_ram_mb) || 0))} MB</strong> peak unpack RAM</span>`;
  }
  for (const label of document.querySelectorAll(".tier-option")) {
    const input = label.querySelector("input");
    if (!input) continue;
    const selected = input.value === s.tier;
    label.classList.toggle("selected", selected);
    if (input) input.checked = selected;
  }
  const clearImage = document.querySelector('[data-action="installer-clear-image"]');
  if (clearImage) clearImage.hidden = !s.sideImage;
  const preview = document.querySelector(".image-preview");
  if (preview) preview.hidden = !s.sideImage;
}

export function onFieldInput(field, target) {
  const s = state.installer;
  const value = target.value;
  switch (field) {
    case "product-name":
      s.productName = value;
      if (!installDirUserEdited) s.installDirName = installDirFromProductName(value);
      break;
    case "product-version": s.productVersion = value; break;
    case "publisher": s.publisher = value; break;
    case "install-dir":
      s.installDirName = value;
      installDirUserEdited = true;
      break;
    case "welcome-title": s.welcomeTitle = value; break;
    case "welcome-body": s.welcomeBody = value; break;
    case "terms-title": s.termsTitle = value; break;
    case "terms-body": s.termsBody = value; break;
    case "terms-label": s.termsCheckboxLabel = value; break;
    case "api-key": s.apiKey = value; break;
    case "output": s.output = value; break;
    default: return;
  }
  if (state.drawer.type === "installer") {
    updateInstallerFormDom();
    if (field === "product-name") refreshEstimate();
  }
}

export function onFieldChange(target) {
  const field = target.dataset.installerField;
  if (!field) return;
  const s = state.installer;
  if (target.type === "checkbox") {
    switch (field) {
      case "require-accept": s.requireAccept = target.checked; break;
      case "upload-unknown": s.uploadUnknown = target.checked; break;
      case "skip-cloud-scan": s.skipCloudScan = target.checked; break;
      default: return;
    }
  } else if (target.type === "radio") {
    if (field === "tier") {
      s.tier = target.value;
      s.ramForecast = (estimateFor(s.tier) || {}).compress_ram_mb || null;
    }
  } else {
    return;
  }
  if (state.drawer.type === "installer") updateInstallerFormDom();
}

async function loadIdentity() {
  const s = state.installer;
  if (s.identity || s.identityLoading) return;
  s.identityLoading = true;
  try {
    s.identity = await installerIdentity();
  } catch {
    s.identity = { signer: "Krat Archiver", keyId: "unavailable", algorithm: "—", keyPath: "" };
  } finally {
    s.identityLoading = false;
  }
  if (state.drawer.type === "installer" && s.status === "idle") renderDrawer();
}

export async function prefillFromSelection() {
  const s = state.installer;
  cancelModeJob("installer");
  const items = browser.selectedItems();
  s.items = uniqueItems([], items);
  s.status = "idle";
  s.report = null;
  s.error = null;
  s.jobId = null;
  s.lastProgress = null;
  s.estimate = null;
  s.estimateLoading = false;
  s.ramForecast = null;
  installDirUserEdited = false;
  if (!s.installDirName || s.installDirName === installDirFromProductName(s.productName || "")) {
    s.installDirName = installDirFromProductName(s.productName || "Krat Installer");
  }
  app.openDrawer("installer");
  loadIdentity();
  refreshEstimate();
}

function inferKind(path) {
  const s = String(path);
  if (/[\\/]$/.test(s)) return "folder";
  return /\.[A-Za-z0-9]{1,8}$/.test(basename(s)) ? "file" : "folder";
}

export async function startBuild() {
  const s = state.installer;
  if (installerBusy()) return;
  const block = blocker();
  if (block) {
    if (state.drawer.type !== "installer") app.openDrawer("installer");
    renderDrawer();
    return;
  }
  cancelModeJob("installer");
  const jobId = newJobId("installer");
  s.status = "running";
  s.error = null;
  s.report = null;
  s.jobId = jobId;
  s.lastProgress = null;
  const tierEst = estimateFor(s.tier);
  s.ramForecast = tierEst && tierEst.compress_ram_mb ? tierEst.compress_ram_mb : null;
  state.jobModes.set(jobId, "installer");
  startRamPolling();
  if (state.drawer.type !== "installer") app.openDrawer("installer");
  else renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
  const sideImage = s.sideImage || null;
  const request = {
    sources: s.items.map((item) => item.path),
    output: s.output.trim(),
    productName: s.productName,
    productVersion: s.productVersion,
    publisher: s.publisher,
    installDirName: s.installDirName,
    tier: s.tier,
    welcomeTitle: s.welcomeTitle,
    welcomeBody: s.welcomeBody,
    termsTitle: s.termsTitle,
    termsBody: s.termsBody,
    termsCheckboxLabel: s.termsCheckboxLabel,
    requireAccept: s.requireAccept,
    sideImageBase64: sideImage ? sideImage.base64 : null,
    sideImageMime: sideImage ? sideImage.mime : null,
    apiKey: s.apiKey || null,
    uploadUnknown: s.uploadUnknown,
    skipCloudScan: s.skipCloudScan,
  };
  try {
    const report = await buildInstaller(request, jobId);
    if (s.jobId !== jobId) return;
    s.report = report;
    s.status = "done";
    if (report && report.output) s.output = report.output;
  } catch (err) {
    if (s.jobId !== jobId) return;
    const msg = errorMessage(err);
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
    }
    if (state.drawer.type === "installer") renderDrawer();
    app.refreshDrawerBusy();
    app.updateChrome();
  }
}

export function cancelBuild() {
  const s = state.installer;
  if (s.status !== "running") return;
  cancelModeJob("installer");
  s.status = "cancelled";
  s.error = null;
  if (state.drawer.type === "installer") renderDrawer();
  app.refreshDrawerBusy();
  app.updateChrome();
}

export function resetInstaller() {
  const s = state.installer;
  if (installerBusy()) return;
  s.identity = null;
  s.identityLoading = false;
  s.items = [];
  s.productName = "";
  s.productVersion = "1.0.0";
  s.publisher = "";
  s.installDirName = "";
  s.tier = "fastest";
  s.welcomeTitle = "Welcome";
  s.welcomeBody = "Thank you for choosing this application. Click Next to continue.";
  s.termsTitle = "Terms and Conditions";
  s.termsBody = "Please review and accept these terms before installing.";
  s.termsCheckboxLabel = "I accept the Terms and Conditions";
  s.requireAccept = true;
  s.sideImage = null;
  s.apiKey = "";
  s.uploadUnknown = false;
  s.skipCloudScan = false;
  s.output = "";
  s.estimate = null;
  s.estimateLoading = false;
  s.estimateRequest = 0;
  s.status = "idle";
  s.jobId = null;
  s.lastProgress = null;
  s.ramForecast = null;
  s.report = null;
  s.error = null;
  s.exported = null;
  s.exporting = false;
  installDirUserEdited = false;
  loadIdentity();
  if (state.drawer.type === "installer") {
    renderDrawer();
    refreshEstimate();
  }
  app.refreshDrawerBusy();
  app.updateChrome();
}

export async function importImage() {
  const s = state.installer;
  if (installerBusy()) return;
  const path = await installerPickImage();
  if (!path) return;
  try {
    const image = await installerReadImage(path);
    if (!image || !image.dataUrl) {
      showToastLocal("Could not read that image.");
      return;
    }
    s.sideImage = {
      mime: image.mime || null,
      base64: image.base64 || null,
      dataUrl: image.dataUrl || null,
      name: image.name || basename(path),
      size: Number(image.size) || 0,
    };
    if (state.drawer.type === "installer") {
      renderDrawer();
    }
  } catch (err) {
    showToastLocal(errorMessage(err));
  }
}

export function clearImage() {
  const s = state.installer;
  if (installerBusy()) return;
  s.sideImage = null;
  if (state.drawer.type === "installer") renderDrawer();
}

export async function pickOutput() {
  const s = state.installer;
  if (installerBusy()) return;
  const suggestion = s.output || joinSuggestedOutput();
  const defaultName = suggestion ? basename(suggestion) : "Krat Installer.kratinst";
  const startDir = suggestion ? dirname(suggestion) : (state.browser.path || null);
  const path = await pickSave(defaultName, "kratinst", startDir);
  if (path) {
    s.output = path;
    if (state.drawer.type === "installer") {
      renderDrawer();
    }
  }
}

export function revealInstaller() {
  const report = state.installer.report;
  if (report && report.output) revealPath(report.output);
}

export function doneInstaller() {
  const s = state.installer;
  if (s.status === "running") return;
  app.closeDrawer();
}

export const actions = {
  "installer-create": prefillFromSelection,
  "installer-add-files": async () => {
    const startDir = state.installer.items.length ? dirname(state.installer.items[0].path) : (state.browser.path || null);
    const paths = await pickFiles(startDir);
    if (paths && paths.length) {
      const s = state.installer;
      s.items = uniqueItems(s.items, paths.map((path) => ({ path, kind: "file" })));
      if (state.drawer.type === "installer") renderDrawer();
      refreshEstimate();
    }
  },
  "installer-add-folder": async () => {
    const startDir = state.installer.items.length ? dirname(state.installer.items[0].path) : (state.browser.path || null);
    const path = await pickFolder(startDir);
    if (path) {
      const s = state.installer;
      s.items = uniqueItems(s.items, [{ path, kind: "folder" }]);
      if (state.drawer.type === "installer") renderDrawer();
      refreshEstimate();
    }
  },
  "installer-clear": () => {
    const s = state.installer;
    if (installerBusy()) return;
    s.items = [];
    if (!state.installer.output) s.output = "";
    if (["done", "error", "cancelled"].includes(s.status)) {
      s.status = "idle";
      s.report = null;
      s.error = null;
    }
    if (state.drawer.type === "installer") renderDrawer();
    refreshEstimate();
  },
  "installer-remove-item": (el) => {
    const s = state.installer;
    if (installerBusy()) return;
    const index = Number(el.dataset.index);
    if (Number.isInteger(index) && index >= 0) s.items.splice(index, 1);
    if (state.drawer.type === "installer") renderDrawer();
    refreshEstimate();
  },
  "installer-pick-output": pickOutput,
  "installer-import-image": importImage,
  "installer-clear-image": clearImage,
  "installer-start": startBuild,
  "installer-cancel": cancelBuild,
  "installer-reset": resetInstaller,
  "installer-reveal": revealInstaller,
  "installer-done": doneInstaller,

  "installer-open": async () => {
    const path = await pickInstaller();
    if (path) await openPackage(path);
  },
  "installer-export": async () => {
    const s = state.installer;
    if (s.status !== "done" || !s.report || s.exporting) return;
    const ext = standaloneExportExt();
    if (!ext) return;
    const base = (s.report.output || "Krat_Installer").replace(/\.kratinst$/i, "");
    const output = await pickSave(`${base}_Installer.${ext}`, ext, dirname(s.report.output || state.browser.path || ""));
    if (!output) return;
    s.exporting = true;
    s.exported = null;
    if (state.drawer.type === "installer") renderDrawer();
    try {
      const result = await exportInstaller(s.report.output, output);
      s.exported = result;
      showToastLocal(`Standalone .${ext} exported${result && result.signed ? " and signed" : " (unsigned/ad-hoc)"}.`);
    } catch (err) {
      showToastLocal(errorMessage(err));
    } finally {
      s.exporting = false;
      if (state.drawer.type === "installer") renderDrawer();
    }
  },
  "installer-open-dialog": async () => {
    await actions["installer-open"]();
  },

  "installer-run-next": () => runNext(),
  "installer-run-back": () => runBack(),
  "installer-run-pick-dest": () => runPickDest(),
  "installer-run-install": () => runInstall(),
  "installer-run-cancel": () => runCancel(),
  "installer-run-reveal": () => runReveal(),
  "installer-run-done": () => runDone(),
  "installer-run-retry": () => runRetry(),
  "installer-run-close": () => {
    if (state.installerRun.step !== "installing") closeRunModal();
  },
};

function showToastLocal(message) {
  const toast = $("#toast");
  if (!toast) return;
  toast.textContent = message;
  toast.hidden = false;
  clearTimeout(state.toastTimer);
  state.toastTimer = setTimeout(() => { toast.hidden = true; }, 3800);
}

// ---------- Runtime installer modal ----------

let runRestoreFocus = null;
let runRenderTimer = null;

function manifestOf(info) {
  return (info && info.package && info.package.manifest) || {};
}

function normalizeOpenInfo(raw) {
  const pkg = (raw && raw.package) || {};
  const manifest = pkg.manifest || {};
  const verification = pkg.verification || (raw && raw.verification) || manifest.verification || {};
  const sideImageDataUrl =
    pkg.sideImageDataUrl || pkg.side_image_data_url || (raw && (raw.sideImageDataUrl || raw.side_image_data_url)) || null;
  const defaultDestination =
    (raw && (raw.defaultDestination || raw.default_destination)) || "";
  return {
    ...(raw || {}),
    defaultDestination,
    verification,
    sideImageDataUrl,
    package: {
      ...pkg,
      packagePath: pkg.packagePath || pkg.package_path || "",
      packageSize: pkg.packageSize ?? pkg.package_size ?? 0,
      manifest,
      verification,
      sideImageDataUrl,
    },
  };
}

function runBlocker() {
  const run = state.installerRun;
  if (!run.info) return "Reading the package…";
  return "";
}

function runSignatureBadge(run) {
  const info = run.info;
  const verification = (info && info.verification) || {};
  const trusted = Boolean(verification.trusted);
  const verified = Boolean(verification.verified);
  if (verified && trusted) {
    return `<span class="run-badge run-badge-ok"><span class="run-badge-mark" aria-hidden="true">✓</span>Signed by ${esc(verification.signer || "Krat Archiver")} · verified</span>`;
  }
  if (verified && !trusted) {
    return `<span class="run-badge run-badge-warn"><span class="run-badge-mark" aria-hidden="true">!</span>Signed but not trusted: ${esc(verification.trustDetail || "")}</span>`;
  }
  return `<span class="run-badge run-badge-warn"><span class="run-badge-mark" aria-hidden="true">!</span>Unverified signature</span>`;
}

function runSidebarHtml(run) {
  const info = run.info;
  const sideImage = (info && (info.sideImageDataUrl || info.side_image_data_url)) || null;
  if (sideImage) {
    return `<div class="run-sidebar"><img class="run-side-image" src="${esc(sideImage)}" alt=""></div>`;
  }
  return `<div class="run-sidebar run-sidebar-placeholder"><div class="run-sidebar-mark">{</div><div class="run-sidebar-text">Krat Installer</div></div>`;
}

function runWelcomeHtml(run) {
  const info = run.info;
  const manifest = manifestOf(info);
  const welcome = (manifest && manifest.welcome) || {};
  const verification = (info && info.verification) || (manifest && manifest.signing) || {};
  const verified = Boolean(verification.verified);
  const product = `${esc(manifest.productName || "")}${esc(manifest.productVersion) ? ` v${esc(manifest.productVersion)}` : ""}`;
  const publisher = esc(manifest.publisher || "");
  return `
    <button class="icon-btn run-close" type="button" data-action="installer-run-close" aria-label="Close installer">×</button>
    <p class="eyebrow run-eyebrow">{ Welcome }</p>
    <h2 class="run-title">${esc(welcome.title || "Welcome")}</h2>
    <div class="run-product-line">
      <span class="run-product-name">${product || "Product"}</span>
      ${publisher ? `<span class="run-divider">·</span><span class="run-publisher">${publisher}</span>` : ""}
    </div>
    <div class="run-welcome-body">${esc(welcome.body || "")}</div>
    <div class="run-meta">
      <span class="run-meta-item">${runSignatureBadge(run)}</span>
      <span class="run-meta-item"><strong>Package</strong> ${esc(formatBytes((info && info.package && info.package.packageSize) || 0))}</span>
    </div>
    <div class="run-actions">
      <button class="pill pill-primary" type="button" data-action="installer-run-next"${!verified ? " disabled" : ""}>Next</button>
    </div>
`;
}

function runTermsHtml(run) {
  const info = run.info;
  const manifest = manifestOf(info);
  const terms = (manifest && manifest.terms) || {};
  const requireAccept = Boolean(terms.requireAccept);
  return `
    <button class="icon-btn run-close" type="button" data-action="installer-run-back" aria-label="Back">‹</button>
    <p class="eyebrow run-eyebrow">{ Terms }</p>
    <h2 class="run-title">${esc(terms.title || "Terms and Conditions")}</h2>
    <div class="run-terms-scroll">${esc(terms.body || "")}</div>
    <div class="check-row">
      <input type="checkbox" id="installer-run-accept"${run.accepted ? " checked" : ""}${requireAccept ? "" : " hidden"}>
      <label for="installer-run-accept">${esc(terms.checkboxLabel || "I accept the terms and conditions")}</label>
    </div>
    ${requireAccept ? `<p class="field-hint">Accept the terms to continue.</p>` : ""}
    <div class="run-actions">
      <button class="pill" type="button" data-action="installer-run-back">Back</button>
      <button class="pill pill-primary" type="button" data-action="installer-run-next"${(requireAccept && !run.accepted) ? " disabled" : ""}>Next</button>
    </div>
  `;
}

function runDestinationHtml(run) {
  return `
    <button class="icon-btn run-close" type="button" data-action="installer-run-back" aria-label="Back">‹</button>
    <p class="eyebrow run-eyebrow">{ Destination }</p>
    <h2 class="run-title">Install ${esc((manifestOf(run.info).productName) || "product")}</h2>
    <div class="field-block">
      <label class="field-label" for="installer-run-destination">Install to</label>
      <div class="input-row">
        <input id="installer-run-destination" class="text-input" type="text" spellcheck="false" autocomplete="off" value="${esc(run.destination || "")}" placeholder="Choose a destination folder">
        <button class="pill pill-sm" type="button" data-action="installer-run-pick-dest">Browse</button>
      </div>
    </div>
    <p class="field-hint">Files are extracted into the chosen folder. The installer will not write anywhere else.</p>
    <div class="run-actions">
      <button class="pill" type="button" data-action="installer-run-back">Back</button>
      <button class="pill pill-primary" type="button" data-action="installer-run-install"${(!run.destination || !run.destination.trim()) ? " disabled" : ""}>Install</button>
    </div>
  `;
}

function runInstallingHtml(run) {
  return `
    <button class="icon-btn run-close" type="button" data-action="installer-run-cancel" aria-label="Cancel installation">×</button>
    <p class="eyebrow run-eyebrow">{ Installing }</p>
    <h2 class="run-title">Installing ${esc((manifestOf(run.info).productName) || "product")}</h2>
    ${progressPanelHtml({
      mode: "installer-run",
      kicker: "Extracting files",
      progress: run.lastProgress,
      cancelAction: "installer-run-cancel",
      hint: "Cancel stops the installation and removes any partially written files.",
    })}
  `;
}

function runDoneHtml(run) {
  const report = run.report || {};
  return `
    <button class="icon-btn run-close" type="button" data-action="installer-run-close" aria-label="Close">×</button>
    <p class="eyebrow run-eyebrow">{ Installed }</p>
    <h2 class="run-title">Installation complete</h2>
    <p class="result-line">${esc(report.productName || "")} v${esc(report.productVersion || "")} by ${esc(report.publisher || "")}</p>
    <p class="result-line result-dest">${esc(report.destination || run.destination || "")}</p>
    ${resultStats([
      { value: `${report.filesExtracted != null ? report.filesExtracted : "—"}`, label: "files extracted" },
      { value: `${formatBytes(report.bytesWritten || 0)}`, label: "bytes written" },
      { value: formatMs(report.elapsedMs), label: "elapsed" },
    ])}
    ${warningNotes(Array.isArray(report.warnings) ? report.warnings : [])}
    <div class="run-actions">
      <button class="pill pill-primary" type="button" data-action="installer-run-reveal">Reveal folder</button>
      <button class="pill" type="button" data-action="installer-run-done">Done</button>
    </div>
  `;
}

function runErrorHtml(run) {
  return `
    <button class="icon-btn run-close" type="button" data-action="installer-run-close" aria-label="Close">×</button>
    <p class="eyebrow run-eyebrow">{ Error }</p>
    <h2 class="run-title">${run.step === "cancelled" ? "Cancelled" : "Installation failed"}</h2>
    <p class="error-text">${esc(run.error || "Unknown error")}</p>
    <div class="run-actions">
      ${run.step === "installing" || run.step === "error" ? '<button class="pill" type="button" data-action="installer-run-retry">Try again</button>' : ""}
      <button class="pill" type="button" data-action="installer-run-back">Back</button>
      <button class="pill pill-primary" type="button" data-action="installer-run-close">Close</button>
    </div>
  `;
}

function renderRunModal() {
  const run = state.installerRun;
  const modal = $("#installer-modal");
  const body = $("#installer-modal-body");
  if (!modal || !body) return;
  const installing = run.step === "installing";
  let content = "";
  switch (run.step) {
    case "loading":
      content = `<div class="run-wrap"><div class="run-content">${loadingPanelHtml("Opening installer", "Reading the signed package…", "Verifying the signature and manifest.")}</div></div>`;
      break;
    case "welcome":
      content = `<div class="run-wrap">${runSidebarHtml(run)}<div class="run-content">${runWelcomeHtml(run)}</div></div>`;
      break;
    case "terms":
      content = `<div class="run-wrap">${runSidebarHtml(run)}<div class="run-content">${runTermsHtml(run)}</div></div>`;
      break;
    case "destination":
      content = `<div class="run-wrap">${runSidebarHtml(run)}<div class="run-content">${runDestinationHtml(run)}</div></div>`;
      break;
    case "installing":
      content = `<div class="run-wrap"><div class="run-content">${runInstallingHtml(run)}</div></div>`;
      break;
    case "done":
      content = `<div class="run-wrap">${runSidebarHtml(run)}<div class="run-content">${runDoneHtml(run)}</div></div>`;
      break;
    default:
      content = `<div class="run-wrap"><div class="run-content">${runErrorHtml(run)}</div></div>`;
  }
  body.innerHTML = content;
  if (!installing) {
    const closeBtn = body.querySelector(".run-close");
    if (closeBtn) setTimeout(() => closeBtn.focus(), 0);
  }
  bindRunModalListeners(body);
  app.updateChrome();
}

function bindRunModalListeners(body) {
  const run = state.installerRun;
  const installBtn = body.querySelector('[data-action="installer-run-install"]');
  const destInput = body.querySelector("#installer-run-destination");
  const acceptInput = body.querySelector("#installer-run-accept");
  if (destInput) {
    destInput.value = run.destination || "";
    destInput.addEventListener("input", () => {
      run.destination = destInput.value;
      if (installBtn) installBtn.disabled = !destInput.value.trim();
    });
  }
  if (acceptInput) {
    acceptInput.checked = run.accepted;
    acceptInput.addEventListener("change", () => {
      run.accepted = acceptInput.checked;
      renderRunModal();
    });
  }
}

export async function openPackage(path) {
  const run = state.installerRun;
  runRestoreFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  run.modalOpen = true;
  run.path = path || "";
  run.step = "loading";
  run.info = null;
  run.error = null;
  run.accepted = false;
  run.destination = "";
  run.jobId = null;
  run.lastProgress = null;
  run.ramForecast = null;
  run.report = null;
  const modal = $("#installer-modal");
  if (modal) modal.hidden = false;
  app.updateChrome();
  try {
    const rawInfo = await openInstaller(path);
    if (run.path !== path) return;
    const info = normalizeOpenInfo(rawInfo);
    run.info = info;
    run.destination = info.defaultDestination || "";
    run.step = "welcome";
  } catch (err) {
    run.step = "error";
    run.error = errorMessage(err);
  }
  renderRunModal();
  app.updateChrome();
}

export function closeRunModal() {
  const modal = $("#installer-modal");
  if (!modal || modal.hidden) return;
  modal.hidden = true;
  state.installerRun.modalOpen = false;
  if (runRestoreFocus && document.contains(runRestoreFocus)) {
    setTimeout(() => { if (document.contains(runRestoreFocus)) runRestoreFocus.focus(); }, 0);
  }
  runRestoreFocus = null;
  app.updateChrome();
}

export async function runNext() {
  const run = state.installerRun;
  if (run.step === "loading") return;
  if (run.step === "welcome") {
    run.step = "terms";
  } else if (run.step === "terms") {
    const terms = (manifestOf(run.info) || {}).terms || {};
    if (Boolean(terms.requireAccept) && !run.accepted) return;
    run.step = "destination";
  } else if (run.step === "destination") {
    if (!run.destination || !run.destination.trim()) return;
    await runInstall();
    return;
  }
  renderRunModal();
}

export function runBack() {
  const run = state.installerRun;
  if (run.step === "installing") return;
  if (run.step === "terms") run.step = "welcome";
  else if (run.step === "destination") run.step = "terms";
  else if (run.step === "done" || run.step === "error") run.step = "destination";
  renderRunModal();
}

export async function runPickDest() {
  const run = state.installerRun;
  const path = await pickFolder((run.destination && dirname(run.destination)) || (state.browser.path || null));
  if (path) {
    const productName = manifestOf(run.info).productName;
    const name = productName ? basename(stripInstallerName(productName)) : "installation";
    run.destination = joinPath(path, name);
    renderRunModal();
  }
}

export async function runInstall() {
  const run = state.installerRun;
  const path = run.path;
  if (!path) return;
  cancelModeJob("installer-run");
  const jobId = newJobId("installer-run");
  run.jobId = jobId;
  run.step = "installing";
  run.error = null;
  run.report = null;
  run.lastProgress = null;
  const tierEst = state.installer.estimate ? (state.installer.estimate.tiers || []).find((t) => t && t.id === state.installer.tier) : null;
  run.ramForecast = tierEst && tierEst.compress_ram_mb ? tierEst.compress_ram_mb : null;
  state.jobModes.set(jobId, "installer-run");
  startRamPolling();
  renderRunModal();
  app.updateChrome();
  try {
    const manifest = manifestOf(run.info);
    const requireAccept = Boolean(manifest && manifest.terms && manifest.terms.requireAccept);
    const acceptTerms = !requireAccept || Boolean(run.accepted);
    const rawReport = await installInstaller(path, run.destination || "", acceptTerms, jobId);
    if (run.jobId !== jobId) return;
    run.report = normalizeInstallReport(rawReport, manifest, run.destination);
    run.step = "done";
  } catch (err) {
    if (run.jobId !== jobId) return;
    const msg = errorMessage(err);
    if (isCancelledMessage(msg)) {
      run.step = "error";
      run.error = "Installation cancelled.";
    } else {
      run.step = "error";
      run.error = msg;
    }
  } finally {
    if (run.jobId === jobId) {
      run.jobId = null;
      state.jobModes.delete(jobId);
      maybeStopRamPolling();
    }
    renderRunModal();
    app.updateChrome();
  }
}

export function runCancel() {
  const run = state.installerRun;
  if (run.step !== "installing") return;
  cancelModeJob("installer-run");
  run.step = "error";
  run.error = "Installation cancelled.";
  renderRunModal();
  app.updateChrome();
}

export function runReveal() {
  const run = state.installerRun;
  const dest = (run.report && run.report.destination) || run.destination || "";
  if (dest) revealPath(dest);
}

export function runDone() {
  const run = state.installerRun;
  if (run.step === "installing") return;
  closeRunModal();
  const archive = state.archive.path;
  if (!archive) {
    browser.refreshBrowser().catch(() => {});
  }
}

export function runRetry() {
  const run = state.installerRun;
  run.step = "destination";
  run.error = null;
  renderRunModal();
}

export function handleOpenRequest(request) {
  if (!request || request.action !== "installer") return;
  const paths = request.paths || [];
  if (paths.length) openPackage(paths[0]);
}
