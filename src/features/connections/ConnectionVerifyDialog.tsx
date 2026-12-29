import { useId, useRef } from "react";
import type { AuthEvidence } from "../../shared/ipc";
import { maskSensitive } from "../../shared/privacy";
import { ModalDialog } from "../../ui/ModalDialog";

export interface ConnectionVerifyWarning {
  commitMode: "save" | "switch";
  clientName: string;
  syncedClientName: string | null;
  providerHost: string | null;
  reason: string;
  statusCode: number | null;
  authEvidence: AuthEvidence | null;
  syncWarning: string | null;
  saving: boolean;
}

interface ConnectionVerifyDialogProps {
  warning: ConnectionVerifyWarning | null;
  privacyMode: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ConnectionVerifyDialog({
  warning,
  privacyMode,
  onConfirm,
  onCancel,
}: ConnectionVerifyDialogProps) {
  const descId = useId();
  const cancelBtnRef = useRef<HTMLButtonElement>(null);

  if (!warning) return null;

  const { clientName, syncedClientName, providerHost, reason, statusCode, authEvidence, syncWarning, saving } = warning;
  const targetLabel = syncedClientName ? `${clientName} 和 ${syncedClientName}` : clientName;
  const action = warning.commitMode === "save" ? "保存" : "应用";
  const displayReason =
    privacyMode && authEvidence === "redirect-blocked"
      ? `接口返回 HTTP ${statusCode ?? 302} 重定向（隐私模式已隐藏目标地址），已拦截跳转以防 API 密钥泄露。`
      : maskSensitive(reason, privacyMode);
  const mayLackModelsEndpoint =
    statusCode === 404 || authEvidence === "invalid-payload" || authEvidence === "empty-model-list";
  const tip = mayLackModelsEndpoint
    ? `部分中转站未开放 /models 列表接口。确认接口地址、模型和 API 密钥无误后，可点击「仍然${action}」。`
    : `建议先点击「返回修改」核对接口地址、协议和 API 密钥。确认配置无误后，可点击「仍然${action}」。`;

  return (
    <ModalDialog
      title={`接口验证未通过，是否仍要${action}？`}
      descriptionId={descId}
      role="alertdialog"
      closable={!saving}
      initialFocusRef={cancelBtnRef}
      onClose={onCancel}
      actions={
        <>
          <button
            ref={cancelBtnRef}
            type="button"
            className="btn"
            disabled={saving}
            onClick={onCancel}
          >
            返回修改
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={saving}
            aria-busy={saving}
            onClick={onConfirm}
          >
            {saving ? `正在${action}…` : `仍然${action}`}
          </button>
        </>
      }
    >
      <p className="modal-lead" id={descId}>
        未能确认当前接口和 API 密钥是否有效。{warning.commitMode === "save"
          ? "保存不会改变当前线路，但以后应用此配置时，"
          : "如果继续保存并应用此配置，"}{targetLabel} 可能无法正常对话。
      </p>

      <div className="modal-process-box">
        <span className="modal-process-label">验证结果</span>
        <span>{displayReason}</span>
      </div>

      {providerHost && (
        <p className="inline-tip m-0">
          目标主机　{privacyMode ? "已隐藏" : providerHost}
        </p>
      )}

      {syncWarning && (
        <p className="inline-tip m-0">
          {maskSensitive(syncedClientName ? `${syncedClientName} 预检未通过（${syncWarning}），本次仅为 ${clientName} ${action}配置。` : syncWarning, privacyMode)}
        </p>
      )}

      <p className="inline-tip m-0">{tip}</p>
    </ModalDialog>
  );
}
