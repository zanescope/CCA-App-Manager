import { createRoot } from "react-dom/client";
import { applyThemeToDocument, readStoredThemeMode, THEME_STORAGE_KEY } from "../ui/usePreferences";
import { LocalPortal } from "./LocalPortal";
import "./portal.css";

function syncPortalTheme() {
  applyThemeToDocument(readStoredThemeMode());
}

syncPortalTheme();
window.addEventListener("storage", (event) => {
  if (event.key === THEME_STORAGE_KEY) syncPortalTheme();
});

createRoot(document.getElementById("root")!).render(<LocalPortal />);
