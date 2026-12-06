import { createRoot } from "react-dom/client";
import { LocalPortal } from "./LocalPortal";
import "./portal.css";

createRoot(document.getElementById("root")!).render(<LocalPortal />);
