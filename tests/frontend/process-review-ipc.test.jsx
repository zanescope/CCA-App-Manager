import { expect, test, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  acceptUnverifiedVersion,
  confirmConnectionSwitch,
  recoverConnectionSwitch,
  createAsarBackup,
  executeUninstallPlan,
  executeDeepClean,
  launchVerifiedInstaller,
  localizeAntigravity,
  restoreAntigravityLocalization,
} from "../../src/shared/ipc";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

test("only the requested retry carries a top-level process review in the native payload", async () => {
  const root = "/home/user/.local/share/Antigravity";
  const asar = root + "/resources/app.asar";
  const client = "antigravity";
  const calls = [
    ["create_asar_backup", id => createAsarBackup(client, asar, id)],
    ["accept_unverified_version", id => acceptUnverifiedVersion(client, asar, id)],
    ["localize_antigravity", id => localizeAntigravity(asar, { processReview: id })],
    ["restore_antigravity_localization", id => restoreAntigravityLocalization(asar, false, id)],
    ["execute_deep_clean", id => executeDeepClean(client, "a".repeat(64), {}, id)],
    ["execute_uninstall_plan", id => executeUninstallPlan("copy", { installRoot: root }, {}, id)],
    ["launch_verified_installer", id => launchVerifiedInstaller(client, "app.deb", "hash", root, id)],
    ["confirm_connection_switch", id => confirmConnectionSwitch(client, "preview", id)],
    ["recover_connection_switch", id => recoverConnectionSwitch(client, id)],
  ];
  for (const [command, call] of calls) {
    invoke.mockClear();
    const receipt = "review-" + command;
    await call(receipt);
    await call();
    expect(invoke.mock.calls).toHaveLength(2);
    const [[name, reviewed], [next, ordinary]] = invoke.mock.calls;
    expect(name).toBe(command);
    expect(next).toBe(command);
    expect(ordinary).not.toHaveProperty("processReview");
    expect(reviewed).toEqual({ ...ordinary, processReview: receipt });
  }
});
