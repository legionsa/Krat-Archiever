import { $, $$, errorMessage, isPasswordMessage } from "./util.js";

let modalResolver = null;
let modalRestoreFocus = null;

export function askPassword({
  title,
  message,
  error = null,
  eyebrow = "{ Locked }",
  label = "Password",
  confirm = "Unlock archive",
}) {
  return new Promise((resolve) => {
    const root = $("#modal-root");
    const input = $("#modal-input");
    const errorEl = $("#modal-error");
    modalRestoreFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    modalResolver = resolve;
    $("#modal-eyebrow").textContent = eyebrow;
    $("#modal-title").textContent = title;
    $("#modal-message").textContent = message;
    $("#modal-label").textContent = label;
    const submit = $("#modal-form").querySelector('button[type="submit"]');
    submit.textContent = confirm;
    errorEl.hidden = !error;
    errorEl.textContent = error || "";
    input.value = "";
    root.hidden = false;
    setTimeout(() => input.focus(), 0);
  });
}

export function closeModal(value) {
  const root = $("#modal-root");
  if (!root || root.hidden) return;
  root.hidden = true;
  $("#modal-input").value = "";
  const resolve = modalResolver;
  modalResolver = null;
  if (modalRestoreFocus && document.contains(modalRestoreFocus)) {
    modalRestoreFocus.focus();
  }
  modalRestoreFocus = null;
  if (resolve) resolve(value);
}

export function submitModal() {
  const input = $("#modal-input");
  const value = input.value;
  if (!value) {
    const errorEl = $("#modal-error");
    errorEl.textContent = "Enter the password to continue.";
    errorEl.hidden = false;
    input.focus();
    return;
  }
  closeModal(value);
}

export function trapFocus(event, container) {
  if (event.key !== "Tab" || !container) return;
  const focusables = $$(
    'a[href], input:not([disabled]):not([hidden]), select:not([disabled]):not([hidden]), textarea:not([disabled]):not([hidden]), button:not([disabled]):not([hidden]), [tabindex]:not([tabindex="-1"])',
    container
  ).filter((el) => el.offsetParent !== null || el === document.activeElement);
  if (!focusables.length) return;
  const first = focusables[0];
  const last = focusables[focusables.length - 1];
  if (!container.contains(document.activeElement)) {
    event.preventDefault();
    first.focus();
    return;
  }
  if (event.shiftKey && document.activeElement === first) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first.focus();
  }
}

export function trapModalFocus(event) {
  trapFocus(event, $("#modal-root .modal"));
}

export async function withPasswordPrompt(effect, { get, set, title, message }) {
  for (let attempt = 0; attempt < 4; attempt += 1) {
    try {
      return await effect(get());
    } catch (err) {
      const msg = errorMessage(err);
      if (isPasswordMessage(msg)) {
        const pw = await askPassword({
          title,
          message,
          error: /required/i.test(msg) ? null : msg,
        });
        if (pw === null) throw new Error("prompt cancelled");
        set(pw);
        continue;
      }
      throw new Error(msg);
    }
  }
  throw new Error("Too many password attempts");
}

export function isPromptCancel(err) {
  return errorMessage(err) === "prompt cancelled";
}
