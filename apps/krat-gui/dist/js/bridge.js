import { IS_TAURI, state, mockListeners, showToast, basename } from "./util.js";
import { mockInvoke } from "./mock.js";

export async function invoke(cmd, args = {}) {
  if (IS_TAURI) return window.__TAURI__.core.invoke(cmd, args);
  return mockInvoke(cmd, args);
}

export async function listen(name, cb) {
  if (IS_TAURI) return window.__TAURI__.event.listen(name, cb);
  const list = mockListeners.get(name) || [];
  list.push(cb);
  mockListeners.set(name, list);
  return () => {};
}

export async function getResource(format, level) {
  const key = `${format}:${level}`;
  if (state.resourceCache.has(key)) return state.resourceCache.get(key);
  const res = await invoke("resource_estimate", { format, level });
  state.resourceCache.set(key, res);
  return res;
}

export async function setupNativeDrop(handler) {
  if (!IS_TAURI) return;
  const tauri = window.__TAURI__;
  try {
    const webview =
      (tauri.webview && typeof tauri.webview.getCurrentWebview === "function"
        ? tauri.webview.getCurrentWebview()
        : null) ||
      (tauri.webviewWindow && typeof tauri.webviewWindow.getCurrentWebview === "function"
        ? tauri.webviewWindow.getCurrentWebview()
        : null);
    if (webview && typeof webview.onDragDropEvent === "function") {
      await webview.onDragDropEvent((event) => {
        const payload = event && event.payload ? event.payload : event;
        if (!payload || !payload.type) return;
        if (payload.type === "enter" || payload.type === "over") {
          handler({ phase: "over", paths: payload.paths || [] });
        } else if (payload.type === "drop") {
          handler({ phase: "drop", paths: payload.paths || [] });
        } else if (payload.type === "leave") {
          handler({ phase: "leave", paths: [] });
        }
      });
      return;
    }
  } catch (err) {
    console.warn("Krat: native drag-drop listener unavailable", err);
  }
  try {
    await tauri.event.listen("tauri://drag-enter", () => handler({ phase: "over", paths: [] }));
    await tauri.event.listen("tauri://drag-over", () => handler({ phase: "over", paths: [] }));
    await tauri.event.listen("tauri://drag-drop", (event) =>
      handler({ phase: "drop", paths: (event.payload && event.payload.paths) || [] })
    );
    await tauri.event.listen("tauri://drag-leave", () => handler({ phase: "leave", paths: [] }));
  } catch (err) {
    console.warn("Krat: fallback drag-drop listener unavailable", err);
  }
}

export async function revealPath(path) {
  if (!IS_TAURI) {
    showToast(`Preview: the desktop app would reveal ${basename(path)} in your file manager.`);
    return;
  }
  try {
    await invoke("reveal_path", { path });
  } catch (err) {
    showToast(String(err));
  }
}
