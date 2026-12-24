import { esc } from "./util.js";

export const icons = {
  folder:
    '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3.5 7.5A1.5 1.5 0 0 1 5 6h4l2 2h8a1.5 1.5 0 0 1 1.5 1.5v7A1.5 1.5 0 0 1 19 18H5a1.5 1.5 0 0 1-1.5-1.5z"/></svg>',
  file:
    '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 3.5h6.5L18.5 8v12.5H7z"/><path d="M13.5 3.5V8h5"/></svg>',
  archive:
    '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 8.5 12 4l8 4.5v7L12 20l-8-4.5z"/><path d="M4 8.5 12 13l8-4.5M12 13v7"/><path d="M9.2 10.2v2"/></svg>',
  app: '<svg viewBox="0 0 24 24" aria-hidden="true"><rect x="4" y="4.5" width="16" height="15" rx="2.5"/><path d="M4 9h16M7.5 6.7h.01M10 6.7h.01"/></svg>',
  link: '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10 14a4 4 0 0 0 5.7 0l2.8-2.8a4 4 0 0 0-5.7-5.7L11.5 6.8"/><path d="M14 10a4 4 0 0 0-5.7 0l-2.8 2.8a4 4 0 0 0 5.7 5.7l1.3-1.3"/></svg>',
};

export function rowIconSvg({ isDir, isSymlink, isArchive, isApp, name }) {
  if (isDir) {
    const app = isApp || /\.app$/i.test(name || "");
    return `<span class="row-icon ${app ? "is-app" : "is-folder"}" aria-hidden="true">${app ? icons.app : icons.folder}</span>`;
  }
  if (isArchive) {
    return `<span class="row-icon is-archive" aria-hidden="true">${icons.archive}</span>`;
  }
  if (isSymlink) {
    return `<span class="row-icon" aria-hidden="true">${icons.link}</span>`;
  }
  return `<span class="row-icon" aria-hidden="true">${icons.file}</span>`;
}

export function actionButtons(actions) {
  return actions
    .map((a) => {
      const classes = ["pill"];
      if (a.primary) classes.push("pill-primary");
      if (a.small) classes.push("pill-sm");
      const attrs = a.attrs ? ` ${a.attrs}` : "";
      return `<button class="${classes.join(" ")}" type="button" data-action="${esc(a.action)}"${attrs}>${esc(a.label)}</button>`;
    })
    .join("");
}

export function errorPanelHtml({ label = "Something went wrong", title, message, actions = [] }) {
  return `<div class="error-panel" role="alert">
    <p class="error-label">${esc(label)}</p>
    <h2 class="error-title">${esc(title)}</h2>
    <p class="error-text">${esc(message)}</p>
    ${actions.length ? `<div class="result-actions">${actionButtons(actions)}</div>` : ""}
  </div>`;
}

export function emptyStateHtml({ eyebrow, title, text, actions = [] }) {
  return `<div class="empty-state">
    <p class="eyebrow">${esc(eyebrow)}</p>
    <h2 class="empty-title">${esc(title)}</h2>
    <p class="empty-text">${esc(text)}</p>
    ${actions.length ? `<div class="report-actions">${actionButtons(actions)}</div>` : ""}
  </div>`;
}

export function warningNotes(warnings) {
  if (!warnings || !warnings.length) return "";
  return `<div class="notes">${warnings
    .map((w) => `<p class="note"><span class="note-mark">!</span><span>${esc(w)}</span></p>`)
    .join("")}</div>`;
}

export function resultStats(items) {
  return `<div class="result-stats">${items
    .map((item) => `<div class="result-stat"><strong>${esc(item.value)}</strong><span>${esc(item.label)}</span></div>`)
    .join("")}</div>`;
}

export function loadingPanelHtml(label, text, hint = "") {
  return `<div class="loading-panel" role="status">
    <p class="progress-kicker">${esc(label)}</p>
    <p class="progress-stage">${esc(text)}</p>
    <div class="bar indeterminate"><span></span></div>
    ${hint ? `<p class="field-hint">${esc(hint)}</p>` : ""}
  </div>`;
}
