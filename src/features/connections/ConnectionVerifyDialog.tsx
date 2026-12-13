import { useEffect, useId, useRef } from "react";
import type { AuthEvidence } from "../../shared/ipc";

export interface ConnectionVerifyWarning {
  clientName: string;
  syncedClientName: string | null;
  providerHost: string | null;
  reason: string;
  statusCode: number | null;
  authEvidence: AuthEvidence | null;
  syncWarning: string | null;
  saving: boolean;
}

export interface ConnectionVerifyDialogProps {
  warning: ConnectionVerifyWarning | null;
  privacyMode: boolean;
  onConfirmSave: () => void;
  onCancel: () => void;
}

export function ConnectionVerifyDialog({
  warning,
  privacyMode,
  onConfirmSave,
  onCancel,
}: ConnectionVerifyDialogProps) {
  const titleId = useId();
  const descId = useId();
  const cancelBtnRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!warning) return;
    cancelBtnRef.current?.focus();
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !warning.saving) {
        event.preventDefault();
        onCancel();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [warning, onCancel]);

  if (!warning) return null;

  const { clientName, syncedClientName, providerHost, reason, statusCode, authEvidence, syncWarning, saving } = warning;
  const targetLabel = syncedClientName ? `${clientName}与 ${syncedClientName}` : clientName;
  const displayReason =
    privacyMode && authEvidence === "redirect-blocked"
      ? `接口返回 HTTP ${statusCode ?? 302} 重定向（隐私模式已隐藏目标地址），已拦截跳转以防 API 密钥泄露。`
      : reason;
  const mayLackModelsEndpoint =
    statusCode === 404 || authEvidence === "invalid-payload" || authEvidence === "empty-model-list";
  const tip = mayLackModelsEndpoint
    ? "部分中转站未开放 /models 列表接口；如确认接口地址、模型与 API 密钥无误，可点击「仍然保存」。"
    : "建议先点击「返回修改」核对接口地址、协议与 API 密钥；如确认配置无误，也可点击「仍然保存」。";

  return (
    <div
      className="modal-backdrop"
      onClick={(event) => {
        if (event.target === event.currentTarget && !saving) {
          onCancel();
        }
      }}
    >
      <div
        className="modal-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={descId}
      >
        <div className="modal-header">
          <div className="modal-title-group">
            <h2 id={titleId} className="modal-title">
              接口验证未通过，是否仍要保存？
            </h2>
          </div>
          <button
            type="button"
            className="notice-dismiss"
            disabled={saving}
            onClick={onCancel}
            aria-label="关闭对话框"
          >
            ×
          </button>
        </div>

        <div id={descId} className="modal-body">
          <p className="modal-lead">
            写入配置前未能验证当前接口与 API 密钥有效，直接保存可能导致 {targetLabel} 无法正常对话。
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
              {syncedClientName ? `${syncedClientName} 预检未通过（${syncWarning}），仍然保存时仅写入 ${clientName}。` : syncWarning}
            </p>
          )}

          <p className="inline-tip m-0">{tip}</p>
        </div>

        <div className="modal-actions">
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
            onClick={onConfirmSave}
          >
            {saving ? "正在保存…" : "仍然保存"}
          </button>
        </div>
      </div>
    </div>
  );
}
