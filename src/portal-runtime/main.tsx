import { createRoot } from "react-dom/client";
import { LocalPortal } from "./LocalPortal";
import "./portal.css";

function syncPortalTheme() {
  try {
    const saved = window.localStorage?.getItem("cca.ui.theme");
    document.documentElement.dataset.theme = saved === "light" ? "light" : "dark";
  } catch {
    document.documentElement.dataset.theme = "dark";
  }
}

syncPortalTheme();
window.addEventListener("storage", (event) => {
  if (event.key === "cca.ui.theme") syncPortalTheme();
});

createRoot(document.getElementById("root")!).render(<LocalPortal />);
