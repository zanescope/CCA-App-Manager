import { BusyButton } from "../../shared/BusyButton";
import { AuditRecord } from "../../shared/ipc";
import { maskSensitive, maskSensitiveJson, maskUrlOrPathField } from "../../shared/privacy";

interface AuditLogPanelProps {
  auditLogs: AuditRecord[];
  privacyMode: boolean;
  exportPreview?: { label: string; content: string } | null;
  onExportAuditLogs?: (privacyMode: boolean) => Promise<void>;
  onCollectDiagnostics?: () => Promise<void>;
}

export function AuditLogPanel({
  auditLogs,
  privacyMode,
  exportPreview,
  onExportAuditLogs,
  onCollectDiagnostics,
}: AuditLogPanelProps) {
  return (
    <section className="card">
      <div className="card-header">
        <h2 className="card-title">本地操作审计日志（SHA-256 留痕）</h2>
        <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
          {onExportAuditLogs && (
            <BusyButton busyKey="ExportAuditLogs" className="btn" onAction={() => onExportAuditLogs(privacyMode)}>
              {privacyMode ? "导出脱敏审计 JSON" : "导出审计日志 JSON"}
            </BusyButton>
          )}
          {onCollectDiagnostics && (
            <BusyButton busyKey="CollectDiagnostics" className="btn btn-primary" onAction={() => onCollectDiagnostics()}>
              复制脱敏诊断包
            </BusyButton>
          )}
        </div>
      </div>

      {exportPreview && (
        <details open style={{ marginTop: 10, marginBottom: 10 }}>
          <summary style={{ cursor: "pointer", fontSize: 13 }}>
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
              background: "rgba(128,128,128,0.08)",
              borderRadius: 6,
            }}
          >
            {maskSensitiveJson(exportPreview.content, privacyMode)}
          </pre>
        </details>
      )}

      {auditLogs.length === 0 ? (
        <p className="brand-sub" style={{ marginTop: 8 }}>
          暂无操作记录。执行手动扫描、备份、汉化、还原或模型核验后，这里会实时显示每次操作的文件摘要与结果。
        </p>
      ) : (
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
            {auditLogs.map((rec, idx) => (
              <tr key={idx}>
                <td className="mono">{rec.timestamp.slice(11, 19)}</td>
                <td>{rec.app}</td>
                <td className="mono">{rec.action}</td>
                <td className="mono">{maskUrlOrPathField(rec.targetPath, privacyMode)}</td>
                <td>
                  {maskSensitive(rec.note, privacyMode)}
                  {rec.files?.length ? (
                    <details>
                      <summary>查看 {rec.files.length} 个文件的 SHA-256</summary>
                      {rec.files.map((file) => (
                        <div key={file.targetPath} className="mono">
                          <div>{maskUrlOrPathField(file.targetPath, privacyMode)}</div>
                          <div>变更前：{file.beforeSha256 ?? "不存在"}</div>
                          <div>变更后：{file.afterSha256 ?? "不存在"}</div>
                        </div>
                      ))}
                    </details>
                  ) : (
                    <>
                      {rec.beforeSha256 && <div className="mono">变更前：{rec.beforeSha256}</div>}
                      {rec.afterSha256 && <div className="mono">变更后：{rec.afterSha256}</div>}
                    </>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
