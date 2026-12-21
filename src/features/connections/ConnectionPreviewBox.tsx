import { BusyButton } from "../../shared/BusyButton";
import type { previewConnectionSwitch } from "../../shared/ipc";
import { CONNECTION_CLIENT_NAMES } from "./clientIdentity";
import { ConnectionPreviewDetails } from "./ConnectionPreviewDetails";
import type { Client } from "./ProviderFields";

export type ConnectionPreview = Awaited<ReturnType<typeof previewConnectionSwitch>>;

export type ConnectionPreviewBundle = {
  primary: ConnectionPreview;
  synced?: { client: Client; preview: ConnectionPreview };
  syncWarning?: string;
};

interface ConnectionPreviewBoxProps {
  client: Client;
  syncTarget?: Client;
  preview: ConnectionPreviewBundle;
  pendingImport: boolean;
  privacyMode: boolean;
  busyKey: string;
  onConfirm: () => Promise<void>;
  onCancel: () => void;
}

export function ConnectionPreviewBox({
  client,
  syncTarget,
  preview,
  pendingImport,
  privacyMode,
  busyKey,
  onConfirm,
  onCancel,
}: ConnectionPreviewBoxProps) {
  return (
    <div className="connection-diff banner connection-preview-box" aria-label="变更预览">
      <h3>变更预览</h3>
      <ConnectionPreviewDetails
        clientName={CONNECTION_CLIENT_NAMES[client]}
        preview={preview.primary}
        useOriginalConfigLabel={!pendingImport}
        privacyMode={privacyMode}
        hideExitTip={Boolean(preview.synced)}
      />
      {preview.synced && (
        <div className="connection-sync-preview-section">
          <ConnectionPreviewDetails
            clientName={CONNECTION_CLIENT_NAMES[preview.synced.client]}
            preview={preview.synced.preview}
            privacyMode={privacyMode}
          />
        </div>
      )}
      {preview.syncWarning && syncTarget && (
        <p className="inline-tip m-0" role="status">
          {CONNECTION_CLIENT_NAMES[syncTarget]} 预检未通过（{preview.syncWarning}），本次仅向{" "}
          {CONNECTION_CLIENT_NAMES[client]} 应用配置。 可稍后在「{CONNECTION_CLIENT_NAMES[syncTarget]}」标签单独处理。
        </p>
      )}
      <div className="card-actions">
        <BusyButton busyKey={busyKey} className="btn btn-primary step-cta-btn" onAction={onConfirm}>
          {pendingImport ? "确认切换" : preview.primary.to === "Official" ? "确认还原" : "确认应用"}
        </BusyButton>
        <button type="button" className="btn step-inline-btn" onClick={onCancel}>
          取消预览
        </button>
      </div>
    </div>
  );
}
