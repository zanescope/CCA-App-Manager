import { activeInstallation } from "./activeInstallation";
import type { ClientKey } from "../localization/clientMetadata";
import type { LifecycleController } from "./useLifecycle";

// Update checks always describe the latest release. The action and its label
// must both describe the exact package the user confirmed, even if it vanished.
export function clientInstallView(lifecycle: LifecycleController | undefined, client: ClientKey) {
  const target = lifecycle?.catalogTargets?.[client];
  const updateInfo = target === undefined ? lifecycle?.clientUpdates?.byClient?.[client] : target?.info;
  const active = activeInstallation(lifecycle?.scan ?? null, client);
  const mismatch = updateInfo?.status === "version-mismatch";
  const decision = updateInfo?.decision;
  const restricted = decision && (["package-revision", "repack", "conflict", "mismatch"].includes(decision.kind)
    || (decision.kind === "unknown" && (!decision.targetAppVersion || updateInfo?.status === "unknown-local-version")));
  const canInstall = !restricted && !mismatch && !active?.ambiguousInstaller && active?.channel !== "store" && (target === undefined || (Boolean(target && !target.invalid && !target.pending) &&
    (updateInfo?.status === "not-installed" || updateInfo?.status === "update-available")));
  const cached = target
    ? lifecycle?.isCatalogArtifactCached?.(updateInfo?.remoteEntry)
    : lifecycle?.cachedUpdatesByClient?.[client];
  const targetVersion = decision?.targetAppVersion ?? (!decision ? target?.version : null);
  const targetText = targetVersion ? "目标 v" + targetVersion : "目标应用版本待核实";
  const targetLabel = mismatch ? updateInfo.versionNote : target === null ? "目标版本记录异常，请重新选择" : target
    ? targetText + (target.pending ? " 待核对，请刷新版本"
      : target.invalid ? " 已失效，请重新选择"
      : restricted && decision?.note ? " · " + decision.note
      : updateInfo?.status === "ahead" ? " 低于当前版本，请重新选择"
      : updateInfo?.status === "up-to-date" ? " 已安装"
      : !canInstall ? " 不可安装，请重新选择"
      : target.installMode === "portable" ? " · 便携" : "")
    : active?.ambiguousInstaller || (client === "claude" && active && active.channel !== "system" && updateInfo?.status === "not-in-catalog")
      ? updateInfo?.versionNote : null;
  return { active, target, targetLabel, updateInfo, cached, canInstall };
}
