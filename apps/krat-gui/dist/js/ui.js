import { esc } from "./util.js";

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
