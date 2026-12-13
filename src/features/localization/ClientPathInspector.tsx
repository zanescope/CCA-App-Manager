import { useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import { maskUrlOrPathField } from "../../shared/privacy";
import { useCopyFeedback } from "../../shared/useCopyFeedback";
import { CheckIcon, CopyIcon } from "../../ui/Icons";
import {
  CLIENT_DISPLAY_NAMES,
  CLIENT_ORDER,
  formatInstallKind,
  installedClientVersion,
  needsPortableCopy,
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

function cleanDisplayPath(raw: string | null): string | null {
  if (!raw) return null;
  if (raw.startsWith("\\\\?\\UNC\\")) return `\\\\${raw.slice(8)}`;
  if (raw.startsWith("\\\\?\\")) return raw.slice(4);
  return raw;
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

  const detected = isCodex
    ? Boolean(scan?.codex.detected)
    : isClaude
      ? Boolean(scan?.claude.detected)
      : Boolean(scan?.antigravity.detected);

  const installKind = isCodex
    ? scan?.codex.installKind
    : isClaude
      ? scan?.claude.installKind
      : scan?.antigravity.installKind;

  const installRoot = isCodex
    ? (scan?.codex.installRoot ?? null)
    : isClaude
      ? (scan?.claude.installRoot ?? null)
      : (scan?.antigravity.installRoot ?? null);

  const asarPath = isCodex
    ? (scan?.codex.asarPath ?? null)
    : isClaude
      ? (scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null)
      : (scan?.antigravity.asarPath ?? null);

  const version = installedClientVersion(client, scan);

  const hasBackup = isCodex
    ? Boolean(scan?.codex.hasBackup)
    : isClaude
      ? Boolean(scan?.claude.hasBackup)
      : Boolean(scan?.antigravity.hasBackup);

  const maskedRoot = maskUrlOrPathField(cleanDisplayPath(installRoot), privacyMode);
  const maskedAsar = maskUrlOrPathField(cleanDisplayPath(asarPath), privacyMode);
  const preview =
    actions.asarPreview && asarPath && actions.asarPreview.path === asarPath ? actions.asarPreview : null;
  const showPortableClone = needsPortableCopy(client, scan);

  return (
    <section className="card card-compact" aria-label="路径与 ASAR 详情">
      <div className="card-header">
        <div className="row-wrap">
          <h3 className="card-title">安装路径与 ASAR 详情</h3>
          <span className={`status-badge ${detected ? "status-ok" : "status-missing"}`}>
            {detected ? formatInstallKind(installKind) : "未安装"}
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

      <div className="path-grid">
        <div className="path-item">
          <div className="path-item-text">
            <div className="path-label">安装目录</div>
            <div className="mono-path" title={maskedRoot}>
              {maskedRoot}
            </div>
          </div>
          {installRoot && (
            <button
              type="button"
              className="btn btn-ghost btn-sm btn-icon"
              disabled={privacyMode}
              aria-label="复制安装路径"
              title={privacyMode ? "隐私模式下已禁用复制" : "复制安装路径"}
              onClick={() => {
                if (!privacyMode) void copy("root", installRoot);
              }}
            >
              {copiedKey === "root" ? <CheckIcon size={13} className="text-ok" /> : <CopyIcon size={13} />}
            </button>
          )}
        </div>

        <div className="path-item">
          <div className="path-item-text">
            <div className="path-label">{isClaude ? "核心前端包" : "ASAR 路径"}</div>
            <div className="mono-path" title={maskedAsar}>
              {maskedAsar}
            </div>
          </div>
          {asarPath && (
            <button
              type="button"
              className="btn btn-ghost btn-sm btn-icon"
              disabled={privacyMode}
              aria-label="复制 ASAR 路径"
              title={privacyMode ? "隐私模式下已禁用复制" : "复制 ASAR 路径"}
              onClick={() => {
                if (!privacyMode) void copy("asar", asarPath);
              }}
            >
              {copiedKey === "asar" ? <CheckIcon size={13} className="text-ok" /> : <CopyIcon size={13} />}
            </button>
          )}
        </div>
      </div>

      <div className="card-actions">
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
          disabled={!asarPath || (isClaude && scan?.claude.installKind === "msix-store")}
          onAction={() => actions.handleBackup(client, asarPath)}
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

      {preview && (
        <div className="asar-kpi-grid mt-sm" aria-label="ASAR 文件信息">
          <div className="kpi-cell">
            <span className="kpi-label">内嵌文件</span>
            <span className="kpi-value">{preview.fileCount}</span>
          </div>
          <div className="kpi-cell">
            <span className="kpi-label">独立资源</span>
            <span className="kpi-value">{preview.unpackedCount}</span>
          </div>
          <div className="kpi-cell">
            <span className="kpi-label">符号链接</span>
            <span className="kpi-value">{preview.symlinkCount}</span>
          </div>
          <div className="kpi-cell">
            <span className="kpi-label">文件头 SHA-256</span>
            <span className="mono-path kpi-hash" title={preview.headerSha256}>
              {preview.headerSha256}
            </span>
          </div>
        </div>
      )}
    </section>
  );
}
