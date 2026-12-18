// SPDX-License-Identifier: AGPL-3.0-only
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const widgetSrc = fs.readFileSync(path.join(__dirname, "../crates/adapters/shared/portal-widget.js"), "utf8");

// Inject IPC and capture the mount here, without exposing test hooks in the app.
function runPortalPreload(source, sandbox) {
  const { ipcRenderer, createCcaUnifiedPortalWidget: mock } = sandbox;
  if (ipcRenderer) {
    sandbox.require = name => {
      if (name !== "electron") throw new Error("Unexpected preload dependency: " + name);
      return { ipcRenderer };
    };
  }
  const context = vm.createContext(sandbox);
  vm.runInContext(widgetSrc, context);
  const mount = context.createCcaUnifiedPortalWidget;
  let widget;
  context.createCcaUnifiedPortalWidget = mock || (adapter => (widget = mount(adapter)));
  vm.runInContext(source, context);
  return () => widget.getInstance().positionLayout();
}

module.exports = { runPortalPreload, widgetSrc };
