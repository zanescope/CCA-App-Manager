import React from "react";
import ReactDOM from "react-dom/client";
import { BusyProvider } from "./shared/BusyButton";
import App from "./app/App";
import "./app/styles.css";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <BusyProvider><App /></BusyProvider>
  </React.StrictMode>,
);
