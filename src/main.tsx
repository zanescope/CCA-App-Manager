import React from "react";
import ReactDOM from "react-dom/client";
import { BusyProvider } from "./shared/BusyButton";
import { FlavorContext, communityFlavor } from "./app/FlavorContext";
import App from "./app/App";
import "./app/styles.css";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <FlavorContext.Provider value={communityFlavor}>
      <BusyProvider><App /></BusyProvider>
    </FlavorContext.Provider>
  </React.StrictMode>,
);
