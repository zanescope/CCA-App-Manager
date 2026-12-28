import { CodexLocaleRecovery } from "./CodexLocaleRecovery";
import { useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import { useCopyFeedback } from "../../shared/useCopyFeedback";
import { AsarKpiGrid, ClientPathGrid } from "./ClientPathAndAsarView";
import {
  CLIENT_DISPLAY_NAMES,
  CLIENT_ORDER,
  formatClientInstallKind,
  formatClientInstallKindTooltip,
  installedClientVersion,
  localizationTarget,
  type ClientKey,
} from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

interface ClientPathInspectorProps {
  scan: AllAppsScanReport | null;
  privacyMode: boolean;
  actions: LocalizationController;
  onCodexPortableClone?: (sourceRoot: string | null) => Promise<void>;
  onClaudePortableClone?: (sourceRoot: string | null) => Promise<void>;
}

export function ClientPathInspector({
  scan,
  privacyMode,
  actions,
  onCodexPortableClone,
  onClaudePortableClone,
}: ClientPathInspectorProps) {
  const [client, setClient] = useState<ClientKey>("claude");
  const { copiedKey, copy, clear } = useCopyFeedback<"root" | "asar">();

  const isCodex = client === "codex";
  const isClaude = client === "claude";

  const {
    detected, installRoot, asarPath, hasBackup, autoPortable: showPortableClone, canBackup,
  } = localizationTarget(client, scan);
  const version = installedClientVersion(client, scan);

  const preview =
    actions.asarPreview && asarPath && actions.asarPreview.path === asarPath ? actions.asarPreview : null;

  return (
    <section className="card card-compact" aria-label="路径与 ASAR 详情">
      <div className="card-header">
        <div className="row-wrap">
          <h3 className="card-title">安装路径与 ASAR 详情</h3>
          <span
            className={`status-badge ${detected ? "status-ok" : "status-missing"}`}
            title={formatClientInstallKindTooltip(client, scan)}
          >
            {detected ? formatClientInstallKind(client, scan) : "未安装"}
          </span>
          {version && <span className="status-badge status-missing">v{version}</span>}
          <span className="status-badge status-missing">{hasBackup ? "已有原版备份" : "暂无备份"}</span>
        </div>
        <div className="seg" role="group" aria-label="选择要查看的客户端">
          {CLIENT_ORDER.map((id) => (
            <button
              key={id}
              type="button"
              className={client === id ? "active" : ""}
              onClick={() => {
                setClient(id);
                clear();
              }}
            >
              {CLIENT_DISPLAY_NAMES[id]}
            </button>
          ))}
        </div>
      </div>

      <ClientPathGrid
        client={client}
        installRoot={installRoot}
        asarPath={asarPath}
        privacyMode={privacyMode}
        copiedKey={copiedKey}
        onCopy={copy}
      />

      <div className="card-actions">
        {isCodex && detected && <CodexLocaleRecovery installRoot={installRoot}
          privacyMode={privacyMode} resolve={actions.handleLocaleConflict} />}
        <BusyButton
          busyKey={`${client}:InspectAsar`}
          className="btn btn-sm"
          disabled={!asarPath}
          onAction={() => actions.handleInspectAsar(asarPath)}
        >
          检查 ASAR 信息
        </BusyButton>
        <BusyButton
          busyKey={`${client}:Backup`}
          className="btn btn-sm"
          disabled={!canBackup}
          onAction={() => actions.handleBackup(client, asarPath, installRoot)}
        >
          手动备份原版
        </BusyButton>
        {showPortableClone && isCodex && onCodexPortableClone && (
          <BusyButton
            busyKey="codex:CodexPortableClone"
            className="btn btn-sm"
            disabled={!installRoot}
            onAction={() => onCodexPortableClone(installRoot)}
          >
            创建便携副本
          </BusyButton>
        )}
        {showPortableClone && isClaude && onClaudePortableClone && (
          <BusyButton
            busyKey="claude:ClaudePortableClone"
            className="btn btn-sm"
            disabled={!installRoot}
            onAction={() => onClaudePortableClone(installRoot)}
          >
            创建便携副本
          </BusyButton>
        )}
      </div>

      {preview && <AsarKpiGrid preview={preview} className="mt-sm" />}
    </section>
  );
}
