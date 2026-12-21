import { cleanDisplayPath } from "../../shared/format";
import type { AsarSummary } from "../../shared/ipc";
import { maskUrlOrPathField } from "../../shared/privacy";
import { CheckIcon, CopyIcon } from "../../ui/Icons";
import type { ClientKey } from "./clientMetadata";

interface ClientPathGridProps {
  client: ClientKey;
  installRoot: string | null;
  asarPath: string | null;
  privacyMode: boolean;
  copiedKey: "root" | "asar" | null;
  onCopy: (key: "root" | "asar", value: string) => Promise<boolean>;
  rootLabel?: string;
  asarLabel?: string;
}

export function ClientPathGrid({
  client,
  installRoot,
  asarPath,
  privacyMode,
  copiedKey,
  onCopy,
  rootLabel = "安装目录",
  asarLabel,
}: ClientPathGridProps) {
  const maskedRoot = maskUrlOrPathField(cleanDisplayPath(installRoot), privacyMode);
  const maskedAsar = maskUrlOrPathField(cleanDisplayPath(asarPath), privacyMode);
  const resolvedAsarLabel = asarLabel ?? (client === "claude" ? "核心前端包" : "ASAR 路径");

  return (
    <div className="path-grid">
      <div className="path-item">
        <div className="path-item-text">
          <div className="path-label">{rootLabel}</div>
          <div className="mono-path" title={maskedRoot}>
            {maskedRoot}
          </div>
        </div>
        {installRoot && (
          <button
            type="button"
            className="btn btn-ghost btn-sm btn-icon"
            disabled={privacyMode}
            title={
              privacyMode
                ? "隐私模式下已禁用复制路径"
                : copiedKey === "root"
                  ? "已复制安装路径"
                  : "复制安装路径"
            }
            aria-label={copiedKey === "root" ? "已复制安装路径" : "复制安装路径"}
            onClick={() => {
              if (!privacyMode) void onCopy("root", installRoot);
            }}
          >
            {copiedKey === "root" ? <CheckIcon size={13} className="text-ok" /> : <CopyIcon size={13} />}
          </button>
        )}
      </div>

      <div className="path-item">
        <div className="path-item-text">
          <div className="path-label">{resolvedAsarLabel}</div>
          <div className="mono-path" title={maskedAsar}>
            {maskedAsar}
          </div>
        </div>
        {asarPath && (
          <button
            type="button"
            className="btn btn-ghost btn-sm btn-icon"
            disabled={privacyMode}
            title={
              privacyMode
                ? "隐私模式下已禁用复制路径"
                : copiedKey === "asar"
                  ? "已复制 ASAR 路径"
                  : "复制 ASAR 路径"
            }
            aria-label={copiedKey === "asar" ? "已复制 ASAR 路径" : "复制 ASAR 路径"}
            onClick={() => {
              if (!privacyMode) void onCopy("asar", asarPath);
            }}
          >
            {copiedKey === "asar" ? <CheckIcon size={13} className="text-ok" /> : <CopyIcon size={13} />}
          </button>
        )}
      </div>
    </div>
  );
}

export function AsarKpiGrid({
  preview,
  className = "",
}: {
  preview: AsarSummary;
  className?: string;
}) {
  return (
    <div className={`asar-kpi-grid ${className}`.trim()} aria-label="ASAR 文件信息">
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
  );
}
