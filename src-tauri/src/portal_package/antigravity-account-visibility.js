// SPDX-License-Identifier: AGPL-3.0-only

export function watchAntigravityBalanceVisibility(clearBalance, view = window) {
  const doc = view.document;
  const hidden = () => {
    if (doc.hidden) clearBalance();
  };
  const observer = new view.IntersectionObserver(entries => {
    if (entries.some(entry => !entry.isIntersecting)) clearBalance();
  });
  observer.observe(doc.documentElement);
  view.addEventListener("blur", clearBalance);
  view.addEventListener("pagehide", clearBalance);
  doc.addEventListener("visibilitychange", hidden);
  return () => {
    observer.disconnect();
    view.removeEventListener("blur", clearBalance);
    view.removeEventListener("pagehide", clearBalance);
    doc.removeEventListener("visibilitychange", hidden);
  };
}
