import { balanceWindowActive } from "../../shared/ipc";

// WebView2 can retain document focus after its top-level window loses foreground.
// Never use a DOM focus event as permission to reveal a desktop balance.
export function watchBalanceVisibility(node: HTMLElement | null, onChange: (visible: boolean) => void) {
  const desktop = "__TAURI_INTERNALS__" in window;
  let focused = document.hasFocus();
  let previous: boolean | undefined;
  let disposed = false;
  let generation = 0;
  let checking = false;
  let timer: number | undefined;
  const listeners: (() => void)[] = [];

  function publish(visible: boolean) {
    if (disposed || previous === visible) return;
    previous = visible;
    onChange(visible);
  }

  function conceal() {
    generation++;
    checking = false;
    publish(false);
  }

  function hidden() {
    return document.hidden || document.visibilityState === "hidden" || Boolean(node?.closest("[hidden]"));
  }

  function check() {
    if (disposed) return;
    if (hidden()) return conceal();
    if (!desktop) return publish(focused);
    const request = ++generation;
    checking = true;
    void balanceWindowActive().catch(() => false).then(active => {
      if (disposed || request !== generation) return;
      checking = false;
      publish(active === true && !hidden());
    });
  }

  const focus = () => { focused = true; check(); };
  const blur = () => { focused = false; conceal(); };
  window.addEventListener("focus", focus);
  window.addEventListener("blur", blur);
  document.addEventListener("visibilitychange", check);
  const observer = new MutationObserver(check);
  for (let element = node; element; element = element.parentElement) {
    observer.observe(element, { attributes: true, attributeFilter: ["hidden"] });
  }

  if (desktop) {
    function subscribe(promise: Promise<() => void>) {
      void promise.then(stop => {
        if (disposed) stop();
        else listeners.push(stop);
      }).catch(() => { /* Native polling remains available without event subscriptions. */ });
    }
    void import("@tauri-apps/api/window").then(({ getCurrentWindow }) => {
      if (disposed) return;
      const appWindow = getCurrentWindow();
      subscribe(appWindow.onFocusChanged(({ payload }) => payload ? check() : conceal()));
      subscribe(appWindow.onResized(check));
    }).catch(() => { /* The local foreground check also works without the event module. */ });
    // Recheck the local window, never the balance endpoint, if a focus event was missed.
    timer = window.setInterval(() => { if (!checking) check(); }, 500);
  }
  check();
  return () => {
    disposed = true;
    window.clearInterval(timer);
    window.removeEventListener("focus", focus);
    window.removeEventListener("blur", blur);
    document.removeEventListener("visibilitychange", check);
    observer.disconnect();
    for (const stop of listeners) stop();
  };
}
