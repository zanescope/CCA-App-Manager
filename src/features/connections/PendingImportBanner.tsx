import { useLayoutEffect, useRef, useState } from "react";
import { savePendingConnectionProfile, type PendingConnectionImport } from "../../shared/ipc";
import { CONNECTION_CLIENT_NAMES } from "./clientIdentity";

export type SwitchImport = PendingConnectionImport & {
  kind: Exclude<PendingConnectionImport["kind"], "portalStatus">;
};

export type ConnectionNotice = { text: string; error?: boolean };

export const IMPORT_TARGET_LABELS = {
  official: "官方订阅",
  savedProvider: "已保存的 API 线路",
  provider: "服务商 API",
} as const;

const MAX_PROFILE_NAME_LENGTH = 120;
const HOST_SEPARATOR_LENGTH = 3; // " · "

// The native draft owns the secret. The optional label only names a new row.
export function PendingProfileImport({
  request,
  privacyMode,
  onBegin,
  onSaved,
  finish,
}: {
  request: SwitchImport;
  privacyMode: boolean;
  onBegin?: (id: string) => void;
  onSaved: (id: string) => void;
  finish: (result?: ConnectionNotice) => void;
}) {
  const [saving, setSaving] = useState(false);
  const keyName = useRef<HTMLInputElement>(null);
  const submitted = useRef(false);
  const active = useRef(false);
  useLayoutEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);

  async function confirm() {
    if (!active.current || submitted.current) return;
    submitted.current = true;
    setSaving(true);
    onBegin?.(request.id);
    let savedId: string;
    try {
      const label = keyName.current?.value.trim();
      savedId = label
        ? await savePendingConnectionProfile(request.id, label)
        : await savePendingConnectionProfile(request.id);
    } catch {
      if (active.current) {
        finish({ text: "未能保存配置和密钥。请检查系统凭据库，重新打开导入链接后重试。", error: true });
      }
      return;
    }
    if (!active.current) return;
    onSaved(savedId);
    finish({ text: "已导入配置和密钥，当前连接保持不变。可从已保存的配置列表中选择使用。" });
  }

  return (
    <div className="connection-diff banner" data-level="warning" aria-label="外部连接请求" aria-busy={saving}>
      <strong>外部连接请求</strong>
      <span>{CONNECTION_CLIENT_NAMES[request.client!]} · 服务商 API</span>
      {request.providerHost && <span>目标主机　{privacyMode ? "已隐藏" : request.providerHost}</span>}
      <p className="m-0">
        链接中包含 API 密钥。请只导入可信来源的配置。密钥将保存到系统凭据库，当前连接保持不变。
      </p>
      {!privacyMode && (
        <label className="stack-xs">
          <span>配置名称（可选）</span>
          <span className="row-wrap">
            <span>{request.providerHost || "接口域名"} ·</span>
            <input
              ref={keyName}
              className="input flex-1-min"
              aria-label="密钥名称"
              autoComplete="off"
              disabled={saving}
              maxLength={Math.max(
                0,
                MAX_PROFILE_NAME_LENGTH - HOST_SEPARATOR_LENGTH - (request.providerHost?.length ?? 0),
              )}
              placeholder="密钥名称（留空使用链接中的密钥名称或模型名）"
            />
          </span>
        </label>
      )}
      <div className="card-actions">
        <button type="button" className="btn btn-sm" disabled={saving} onClick={() => finish()}>
          取消
        </button>
        <button
          type="button"
          className="btn btn-primary step-cta-btn"
          disabled={saving}
          onClick={() => void confirm()}
        >
          {saving ? "正在导入…" : "导入配置和密钥"}
        </button>
      </div>
    </div>
  );
}
