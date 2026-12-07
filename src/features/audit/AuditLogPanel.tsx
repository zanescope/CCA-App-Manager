import { useState } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { BusyButton } from "../../shared/BusyButton";
import { AuditRecord } from "../../shared/ipc";
import { maskSensitive, maskSensitiveJson, maskUrlOrPathField } from "../../shared/privacy";
import { FileTextIcon } from "../../ui/Icons";

interface AuditLogPanelProps {
  auditLogs: AuditRecord[];
  privacyMode: boolean;
  exportPreview?: { label: string; content: string } | null;
  onExportAuditLogs?: (privacyMode: boolean) => Promise<void>;
  onCollectDiagnostics?: () => Promise<void>;
}

const APP_FILTERS = ["all", "codex", "claude", "antigravity"] as const;
type AppFilter = (typeof APP_FILTERS)[number];

const APP_FILTER_LABELS: Record<AppFilter, string> = {
  all: "全部",
  codex: "Codex",
  claude: "Claude",
  antigravity: "Antigravity",
};

function formatAuditTime(timestamp: string): string {
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) {
    return timestamp.slice(11, 19) || timestamp;
  }
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

export function AuditLogPanel({
  auditLogs,
  privacyMode,
  exportPreview,
  onExportAuditLogs,
  onCollectDiagnostics,
}: AuditLogPanelProps) {
  const branding = useFlavor().flavor?.branding;
  const auditFooterNote = `${branding?.badgeText ?? "AGPL-3.0-only · 开源可审计"} · ${
    branding?.subtitle ??
    "Codex、Claude 与 Antigravity 桌面端统一管理工具（无遥测上报，所有文件改动均留存 SHA-256 记录）"
  }`;
  const [filter, setFilter] = useState<AppFilter>("all");
  const visibleRows = filter === "all"
    ? auditLogs
    : auditLogs.filter((rec) => rec.app.toLowerCase().includes(filter));

  return (
    <section className="card">
      <div className="card-header">
        <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 10 }}>
          <h2 className="card-title">
            <FileTextIcon size={15} />
            <span>本地操作审计日志（SHA-256 留痕）</span>
          </h2>
          {auditLogs.length > 0 && (
            <div className="seg" role="group" aria-label="按应用筛选审计日志">
              {APP_FILTERS.map((key) => (
                <button
                  key={key}
                  type="button"
                  className={filter === key ? "active" : ""}
                  onClick={() => setFilter(key)}
                >
                  {APP_FILTER_LABELS[key]}
                </button>
              ))}
            </div>
          )}
        </div>
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          {onExportAuditLogs && (
            <BusyButton busyKey="ExportAuditLogs" className="btn btn-sm" onAction={() => onExportAuditLogs(privacyMode)}>
              {privacyMode ? "导出脱敏审计 JSON" : "导出审计日志 JSON"}
            </BusyButton>
          )}
          {onCollectDiagnostics && (
            <BusyButton busyKey="CollectDiagnostics" className="btn btn-primary btn-sm" onAction={() => onCollectDiagnostics()}>
              复制脱敏诊断包
            </BusyButton>
          )}
        </div>
      </div>

      {exportPreview && (
        <details open className="details-box" style={{ marginBottom: 12 }}>
          <summary>
            {exportPreview.label}（{exportPreview.content.length} 字符）
          </summary>
          <pre
            className="mono"
            style={{
              marginTop: 6,
              padding: 10,
              maxHeight: 220,
              overflow: "auto",
              fontSize: 12,
              background: "var(--bg)",
              border: "1px solid var(--border)",
              borderRadius: 8,
            }}
          >
            {maskSensitiveJson(exportPreview.content, privacyMode)}
          </pre>
        </details>
      )}

      {visibleRows.length === 0 ? (
        <p className="brand-sub" style={{ marginTop: 8 }}>
          {auditLogs.length === 0
            ? "暂无操作记录。执行手动扫描、备份、汉化、还原或模型核验后，这里会实时显示每次操作的文件摘要与结果。"
            : "当前筛选条件下暂无匹配的操作记录。"}
        </p>
      ) : (
        <div className="table-wrap">
          <table className="audit-table">
            <thead>
              <tr>
                <th>时间</th>
                <th>应用</th>
                <th>操作</th>
                <th>目标路径或接口</th>
                <th>说明与 SHA-256</th>
              </tr>
            </thead>
            <tbody>
              {visibleRows.map((rec, idx) => (
                <tr key={`${rec.timestamp}-${rec.app}-${rec.action}-${idx}`}>
                  <td className="mono" title={rec.timestamp}>{formatAuditTime(rec.timestamp)}</td>
                  <td>
                    <span className="status-badge status-missing">{rec.app}</span>
                  </td>
                  <td className="mono">{rec.action}</td>
                  <td className="mono">{maskUrlOrPathField(rec.targetPath, privacyMode)}</td>
                  <td>
                    {maskSensitive(rec.note, privacyMode)}
                    {rec.files?.length ? (
                      <details style={{ marginTop: 4 }}>
                        <summary style={{ cursor: "pointer" }}>查看 {rec.files.length} 个文件的 SHA-256</summary>
                        {rec.files.map((file) => (
                          <div key={file.targetPath} className="mono" style={{ marginTop: 4 }}>
                            <div>{maskUrlOrPathField(file.targetPath, privacyMode)}</div>
                            <div>变更前：{file.beforeSha256 ?? "不存在"}</div>
                            <div>变更后：{file.afterSha256 ?? "不存在"}</div>
                          </div>
                        ))}
                      </details>
                    ) : (
                      <>
                        {rec.beforeSha256 && <div className="mono" style={{ marginTop: 2 }}>变更前：{rec.beforeSha256}</div>}
                        {rec.afterSha256 && <div className="mono">变更后：{rec.afterSha256}</div>}
                      </>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <p
        style={{
          margin: "12px 0 0",
          paddingTop: 10,
          borderTop: "1px solid var(--border)",
          fontSize: 11.5,
          color: "var(--muted)",
          lineHeight: 1.45,
        }}
      >
        {auditFooterNote}
      </p>
    </section>
  );
}
