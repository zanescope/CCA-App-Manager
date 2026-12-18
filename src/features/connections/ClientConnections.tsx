import { useState, type ReactNode, type RefObject } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { BusyButton } from "../../shared/BusyButton";
import { clientPortalForBuild } from "../../shared/buildFlavor";
import { installAntigravityAppPlugin, type AntigravityAppPluginInstallResult } from "../../shared/ipc";
import { currentCompatibility, type ClientKey } from "../localization/clientMetadata";
import type { LocalizationPageProps } from "../localization/LocalizationPage";
import { ConnectionsPage } from "./ConnectionsPage";
import { resolveConfigPluginOption } from "./configPlugin";

type Props = Pick<LocalizationPageProps,
  "scan" | "actions" | "lifecycle" | "privacyMode" | "pendingImport" | "onBeginImportConfirm" |
  "onDismissImport" | "onAuditUpdated" | "onConnectionNotice"
> & {
  client: ClientKey;
  codexPluginControl: RefObject<HTMLSpanElement | null>;
  heading?: ReactNode;
  prominent?: boolean;
};

// Share client targeting and plugin support, leaving the surrounding layout to each page.
export function ClientConnections({
  scan, actions, lifecycle, client, codexPluginControl, privacyMode, pendingImport,
  onBeginImportConfirm, onDismissImport, onAuditUpdated, onConnectionNotice, heading, prominent = true,
}: Props) {
  const { flavor } = useFlavor();
  const portal = clientPortalForBuild(flavor);
  const showAppPlugin = client === "antigravity" && portal?.clients?.antigravity &&
    portal.antigravityAppMcpUrl && (scan?.os === "windows" || scan?.os === "linux");
  const desktop = Boolean(scan?.claude.detected);
  const code = Boolean(scan?.claude.cliDetected);
  const lockedClient = client !== "claude" ? client
    : desktop === code ? undefined : desktop ? "claude-desktop" : "claude-code";
  const target = pendingImport?.client;
  const matches = !target || pendingImport?.kind === "rejected" || target === client ||
    (client === "claude" && (target === "claude-code" || target === "claude-desktop"));
  const compatibility = currentCompatibility(client, scan, lifecycle?.compatibility?.report);

  return (
    <ConnectionsPage
      os={scan?.os}
      embedded
      prominent={prominent}
      privacyMode={privacyMode}
      headerPrefix={heading}
      headerActions={showAppPlugin && (
        <AntigravityPluginAction prominent={prominent} onAuditUpdated={onAuditUpdated} />
      )}
      resolvePlugin={id => {
        const plugin = resolveConfigPluginOption(id, scan, flavor, actions, codexPluginControl);
        return plugin && { ...plugin, status: compatibility?.plugin };
      }}
      lockedClient={lockedClient}
      allowedClients={lockedClient ? undefined : ["claude-desktop", "claude-code"]}
      syncTarget={client === "claude" && desktop && code ? "claude-code" : undefined}
      pendingImport={matches ? pendingImport : null}
      onBeginImportConfirm={onBeginImportConfirm}
      onDismissImport={onDismissImport}
      onApplied={onAuditUpdated}
      onNotify={onConnectionNotice}
    />
  );
}

function AntigravityPluginAction({ prominent, onAuditUpdated }: Pick<Props, "prominent" | "onAuditUpdated">) {
  const [result, setResult] = useState<AntigravityAppPluginInstallResult | null>(null);
  return (
    <>
      {result && <span role="status" className="step-summary">
        {result === "installed" ? "插件已安装，请在「自定义 → 已安装」中查看" : "插件已存在，请在「自定义 → 已安装」中核对"}
      </span>}
      <BusyButton
        busyKey="step3:InstallAgAppPlugin"
        className={prominent ? "btn btn-primary step-cta-btn" : "btn step-cta-btn"}
        onAction={async () => {
          setResult(await installAntigravityAppPlugin());
          onAuditUpdated?.();
        }}
      >
        安装 Antigravity 插件
      </BusyButton>
    </>
  );
}
