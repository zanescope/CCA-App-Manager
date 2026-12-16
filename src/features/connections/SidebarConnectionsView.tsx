import { useId, useState, type KeyboardEvent } from "react";
import { useFlavor } from "../../app/FlavorContext";
import type { AllAppsScanReport, PendingConnectionImport } from "../../shared/ipc";
import { ClientBrandLogo } from "../../ui/Icons";
import {
  CLIENT_DISPLAY_NAMES,
  CLIENT_ORDER,
  firstDetectedClient,
  type ClientKey,
} from "../localization/clientMetadata";
import type { LocalizationController } from "../localization/useLocalization";
import { ConnectionsPage } from "./ConnectionsPage";
import { resolveConfigPluginOption } from "./configPlugin";
import type { Client } from "./ProviderFields";

export interface SidebarConnectionsViewProps {
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  selectedClient?: ClientKey | null;
  onSelectClient?: (client: ClientKey) => void;
  pendingImport?: PendingConnectionImport | null;
  onBeginImportConfirm?: (id: string) => void;
  onDismissImport?: (id: string) => void;
  onApplied?: () => void;
  onNotify?: (notice: { text: string; error?: boolean; client: Client }) => void;
}

function handleTabListKeyDown(
  event: KeyboardEvent<HTMLElement>,
  current: ClientKey,
  onSelect: (next: ClientKey) => void,
) {
  const idx = CLIENT_ORDER.indexOf(current);
  if (idx < 0) return;
  let nextIdx: number | null = null;
  if (event.key === "ArrowRight") nextIdx = (idx + 1) % CLIENT_ORDER.length;
  else if (event.key === "ArrowLeft") nextIdx = (idx - 1 + CLIENT_ORDER.length) % CLIENT_ORDER.length;
  else if (event.key === "Home") nextIdx = 0;
  else if (event.key === "End") nextIdx = CLIENT_ORDER.length - 1;
  if (nextIdx === null) return;
  event.preventDefault();
  onSelect(CLIENT_ORDER[nextIdx]);
}

function clientGroupForImport(req?: PendingConnectionImport | null): ClientKey | null {
  if (!req || req.kind === "rejected" || !req.client) return null;
  if (req.client === "codex") return "codex";
  if (req.client === "antigravity") return "antigravity";
  return "claude";
}

export function SidebarConnectionsView({
  scan,
  privacyMode,
  actions,
  selectedClient,
  onSelectClient,
  pendingImport,
  onBeginImportConfirm,
  onDismissImport,
  onApplied,
  onNotify,
}: SidebarConnectionsViewProps) {
  const uid = useId();
  const { flavor } = useFlavor();
  const [localSelected, setLocalSelected] = useState<ClientKey | null>(null);

  const importClient = clientGroupForImport(pendingImport);
  const focusedClient: ClientKey =
    importClient ?? selectedClient ?? localSelected ?? firstDetectedClient(scan);

  const selectClient = (next: ClientKey) => {
    setLocalSelected(next);
    onSelectClient?.(next);
  };

  const detectedByClient: Record<ClientKey, boolean> = {
    claude: Boolean(scan?.claude.detected || scan?.claude.cliDetected),
    codex: Boolean(scan?.codex.detected || scan?.codex.cliDetected),
    antigravity: Boolean(scan?.antigravity.detected),
  };

  const desktopInstalled = Boolean(scan?.claude.detected);
  const codeInstalled = Boolean(scan?.claude.cliDetected);
  const claudeOnlyDesktop = Boolean(scan && desktopInstalled && !codeInstalled);
  const claudeOnlyCode = Boolean(scan && !desktopInstalled && codeInstalled);

  const scopedImport =
    pendingImport &&
    (pendingImport.kind === "rejected" ||
      !pendingImport.client ||
      (focusedClient === "claude"
        ? pendingImport.client === "claude-desktop" || pendingImport.client === "claude-code"
        : pendingImport.client === focusedClient))
      ? pendingImport
      : null;

  const headerPrefix = <h2 className="card-title">接口配置</h2>;

  return (
    <div className="stack-md">
      <div className="client-well-wrap">
        <div
          className="segmented-well client-well"
          role="tablist"
          aria-label="选择客户端"
          onKeyDown={(e) => handleTabListKeyDown(e, focusedClient, selectClient)}
        >
          {CLIENT_ORDER.map((id) => {
            const active = id === focusedClient;
            const isInstalled = detectedByClient[id];
            return (
              <button
                key={id}
                id={`${uid}-sidebar-conn-tab-${id}`}
                type="button"
                role="tab"
                aria-selected={active}
                aria-controls={`${uid}-sidebar-conn-panel`}
                tabIndex={active ? 0 : -1}
                data-client-switch={id}
                className={`seg-tab ${active ? "active" : ""}`}
                onClick={() => selectClient(id)}
              >
                <span className="client-logo-glyph" aria-hidden="true">
                  <ClientBrandLogo client={id} size={15} />
                </span>
                <span>{CLIENT_DISPLAY_NAMES[id]}</span>
                <span
                  className={`status-dot ${isInstalled ? "detected" : "missing"}`}
                  aria-label={isInstalled ? "已安装" : "未安装"}
                />
              </button>
            );
          })}
        </div>
      </div>

      <section
        id={`${uid}-sidebar-conn-panel`}
        role="tabpanel"
        aria-labelledby={`${uid}-sidebar-conn-tab-${focusedClient}`}
        className="card card-compact"
      >
        {focusedClient === "claude" ? (
          <ConnectionsPage
            embedded
            privacyMode={privacyMode}
            headerPrefix={headerPrefix}
            resolvePlugin={(clientId) =>
              resolveConfigPluginOption(clientId, scan, flavor, actions)
            }
            lockedClient={
              claudeOnlyDesktop
                ? "claude-desktop"
                : claudeOnlyCode
                  ? "claude-code"
                  : undefined
            }
            allowedClients={
              claudeOnlyDesktop || claudeOnlyCode
                ? undefined
                : ["claude-desktop", "claude-code"]
            }
            syncTarget={desktopInstalled && codeInstalled ? "claude-code" : undefined}
            pendingImport={scopedImport}
            onBeginImportConfirm={onBeginImportConfirm}
            onDismissImport={onDismissImport}
            onApplied={onApplied}
            onNotify={onNotify}
          />
        ) : (
          <ConnectionsPage
            embedded
            privacyMode={privacyMode}
            headerPrefix={headerPrefix}
            resolvePlugin={(clientId) =>
              resolveConfigPluginOption(clientId, scan, flavor, actions)
            }
            lockedClient={focusedClient}
            pendingImport={scopedImport}
            onBeginImportConfirm={onBeginImportConfirm}
            onDismissImport={onDismissImport}
            onApplied={onApplied}
            onNotify={onNotify}
          />
        )}
      </section>
    </div>
  );
}
