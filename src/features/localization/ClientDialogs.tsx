import type { AllAppsScanReport } from "../../shared/ipc";
import { detectCurrentPlatform } from "../lifecycle/catalogSources";
import { catalogVersions, isCurrentHostPlatform, selectClientCatalogEntry } from "../lifecycle/clientUpdates";
import type { LifecycleController } from "../lifecycle/useLifecycle";
import { ClaudeRuntimeDialog } from "./ClaudeRuntimeDialog";
import { formatClientInstallKind, isClientLocalized, installedClientVersion, type ClientKey } from "./clientMetadata";
import { PackUpdaterDialog } from "./PackUpdaterDialog";
import type { LocalizationController } from "./useLocalization";

export function ClientDialogs({ client, scan, privacyMode, actions, lifecycle, packOpen, closePack }: {
  client: ClientKey;
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  lifecycle?: LifecycleController;
  packOpen: boolean;
  closePack: () => void;
}) {
  const platform = detectCurrentPlatform(scan);
  const desktop = isCurrentHostPlatform(scan, platform)
    ? selectClientCatalogEntry("claude", lifecycle?.fetchedCatalog ?? null, platform)
    : null;
  return <>
    <PackUpdaterDialog open={packOpen} client={client} isLocalized={isClientLocalized(client, scan)}
      privacyMode={privacyMode} activeSource={lifecycle?.activeDownloadSource} autoRoute={lifecycle?.autoRoute}
      allSources={lifecycle?.allDownloadSources} actions={actions} onClose={closePack} />
    {lifecycle && <ClaudeRuntimeDialog open={Boolean(lifecycle.claudeRuntimeDialogOpen)}
      busy={Boolean(lifecycle.busyByClient?.claude ?? lifecycle.busyAction)}
      activeCopyLabel={formatClientInstallKind("claude", scan)}
      activeVersion={installedClientVersion("claude", scan)}
      privacyMode={privacyMode}
      catalogDesktopVersion={desktop ? catalogVersions(desktop).appVersion : null}
      lastNotice={lifecycle.claudeRuntimeNotice}
      onRun={mode => lifecycle.handleClaudeRuntime(mode)}
      onClose={() => lifecycle.closeClaudeRuntimeDialog?.()} />}
  </>;
}
