import { AuditRecord } from "../../shared/ipc";
import { maskSensitive } from "../../shared/privacy";

interface AuditLogPanelProps {
  auditLogs: AuditRecord[];
  privacyMode: boolean;
}

export function AuditLogPanel({ auditLogs, privacyMode }: AuditLogPanelProps) {
  return (
    <section className="card">
      <h2 className="card-title">本地操作审计日志（SHA-256 留痕）</h2>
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
                <td className="mono">{maskSensitive(rec.targetPath, privacyMode)}</td>
                <td>
                  {maskSensitive(rec.note, privacyMode)}
                  {rec.files?.length ? (
                    <details>
                      <summary>查看 {rec.files.length} 个文件的 SHA-256</summary>
                      {rec.files.map((file) => (
                        <div key={file.targetPath} className="mono">
                          <div>{maskSensitive(file.targetPath, privacyMode)}</div>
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
