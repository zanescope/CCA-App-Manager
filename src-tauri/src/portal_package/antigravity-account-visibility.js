// SPDX-License-Identifier: AGPL-3.0-only

export function watchAntigravityBalanceVisibility(clearBalance, view = window) {
  const doc = view.document;
  const hidden = () => {
    if (doc.hidden) clearBalance();
  };
  const collapsed = () => {
    if (view.innerWidth === 0 || view.innerHeight === 0) clearBalance();
  };
  // An iframe can be clipped to an edge while its document remains visible.
  // Cross a positive threshold when the last visible area disappears.
  const observer = new view.IntersectionObserver(entries => {
    if (entries.some(entry => !entry.isIntersecting || entry.intersectionRatio === 0)) {
      clearBalance();
    }
  }, { threshold: Number.EPSILON });
  observer.observe(doc.documentElement);
  view.addEventListener("blur", clearBalance);
  view.addEventListener("pagehide", clearBalance);
  view.addEventListener("resize", collapsed);
  doc.addEventListener("visibilitychange", hidden);
  return () => {
    observer.disconnect();
    view.removeEventListener("blur", clearBalance);
    view.removeEventListener("pagehide", clearBalance);
    view.removeEventListener("resize", collapsed);
    doc.removeEventListener("visibilitychange", hidden);
  };
}
