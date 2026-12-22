import React, { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { prepareClaudeRuntime } from "../../src/shared/ipc";
import { useClaudeRuntime, claudeRuntimeMenu } from "../../src/features/lifecycle/useClaudeRuntime";

vi.mock("../../src/shared/ipc", () => ({ prepareClaudeRuntime: vi.fn() }));

const detected = version => ({
  claude: { detected: true, appVersion: version, appAsarPath: "C:/Claude/resources/app.asar" },
});
let root, runtime, deps;
function Harness({ scan }) {
  runtime = useClaudeRuntime({ scan, ...deps });
  return null;
}
const render = async scan => act(async () => { root.render(<Harness scan={scan} />); });
beforeEach(() => {
  globalThis.IS_REACT_ACT_ENVIRONMENT = true;
  localStorage.clear();
  root = createRoot(document.createElement("div"));
  deps = {
    catalog: {
      fetchedCatalogRef: { current: { rawCatalog: "catalog", manifestSha256: "digest" } },
      activeDownloadSource: { mirrorPrefix: "https://mirror.example/" },
    },
    setStatusMessage: vi.fn(), beginBusy: vi.fn(), endBusy: vi.fn(),
  };
  prepareClaudeRuntime.mockReset().mockResolvedValue({ version: "9.1.2", platform: "win32-x64" });
});
afterEach(async () => {
  await act(async () => root.unmount());
  localStorage.clear();
});

test("an interactive installer waits for the new scan and later upgrades run once", async () => {
  await render(detected("1.0.0"));
  await act(async () => runtime.afterInstall("2.0.0", true));
  await render(detected("1.0.0"));
  expect(prepareClaudeRuntime).not.toHaveBeenCalled();
  await render(detected("2.0.0"));
  await render(detected("2.0.0"));
  expect(prepareClaudeRuntime).toHaveBeenCalledTimes(1);
  expect(prepareClaudeRuntime).toHaveBeenCalledWith(expect.objectContaining({
    asarPath: "C:/Claude/resources/app.asar", offlineOnly: false, export: false,
    catalog: "catalog", manifestSha256: "digest", mirrorPrefix: "https://mirror.example/",
  }));
  await render(detected("2.1.0"));
  expect(prepareClaudeRuntime).toHaveBeenCalledTimes(2);
  expect(deps.endBusy).toHaveBeenCalledTimes(2);
});

test("a failed download leaves the installer successful and offline retry explicit", async () => {
  prepareClaudeRuntime.mockRejectedValueOnce(new Error("offline"));
  await render(detected("1.2.0"));
  await act(async () => runtime.afterInstall("1.2.0"));
  await render(detected("1.2.0"));
  expect(prepareClaudeRuntime).toHaveBeenCalledTimes(1);
  expect(deps.setStatusMessage).toHaveBeenCalledWith(expect.stringContaining("运行组件准备失败"), expect.objectContaining({ level: "warning" }));
  const menu = claudeRuntimeMenu(runtime.handleClaudeRuntime);
  await act(async () => menu.find(item => item.id === "claude-runtime-offline").onSelect());
  expect(prepareClaudeRuntime).toHaveBeenLastCalledWith(expect.objectContaining({ offlineOnly: true, export: false }));
  prepareClaudeRuntime.mockResolvedValueOnce({ exported: true, folder: "Claude-Code-9.1.2-win32-x64" });
  await act(async () => menu.find(item => item.id === "claude-runtime-export").onSelect());
  expect(deps.setStatusMessage).toHaveBeenLastCalledWith(expect.stringContaining("Claude-Code-9.1.2-win32-x64"), expect.anything());
});

test("an untracked existing client never downloads on scan", async () => {
  await render(null);
  await render(detected("1.2.3"));
  await render(detected("4.5.6"));
  expect(prepareClaudeRuntime).not.toHaveBeenCalled();
});
