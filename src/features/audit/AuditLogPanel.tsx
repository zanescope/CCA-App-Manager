import { memo, useMemo, useState } from "react";
import { useFlavor } from "../../app/FlavorContext";
import { BusyButton } from "../../shared/BusyButton";
import { AuditRecord } from "../../shared/ipc";
import { maskSensitive, maskSensitiveJson, maskUrlOrPathField } from "../../shared/privacy";
import { useCopyFeedback } from "../../shared/useCopyFeedback";
import { CheckIcon, CopyIcon, FileTextIcon } from "../../ui/Icons";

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

const ACTION_LABELS: Record<string, string> = {
  scan_all_apps: "环境扫描",
  localize_codex: "汉化 Codex",
  localize_claude: "汉化 Claude",
  localize_antigravity: "汉化 Antigravity",
  backup_asar: "版本备份",
  restore_asar: "还原备份",
  connection_switch: "切换接口配置",
  connection_recover: "恢复接口配置",
  verify_models: "基础接口核验",
  verify_evidence: "深度协议核验",
  deep_clean: "残留清理",
  managed_uninstall: "分级卸载",
  codex_portable_clone: "创建 Codex 便携版",
  claude_portable_clone: "创建 Claude 便携版",
  codex_archive_install: "导入 Codex 离线包",
  i18n_pack_sync: "同步远程词库",
  i18n_pack_clear: "恢复内置词库",
};

const PAGE_SIZE = 100;

function formatActionLabel(action: string): string {
  return ACTION_LABELS[action] ?? action;
}

function formatAuditTime(timestamp: string): string {
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) {
    return timestamp.slice(11, 19) || timestamp;
  }
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

export const AuditLogPanel = memo(function AuditLogPanel({
  auditLogs,
  privacyMode,
  exportPreview,
  onExportAuditLogs,
  onCollectDiagnostics,
}: AuditLogPanelProps) {
  const branding = useFlavor().flavor?.branding;
  const auditFooterNote = `${branding?.badgeText ?? "AGPL-3.0-only · 开源可审计"} · ${
    branding?.subtitle ??
    "Codex、Claude 与 Antigravity 桌面端统一管理工具（无数据上报，每次文件改动均保留 SHA-256 记录）"
  }`;
  const [filter, setFilter] = useState<AppFilter>("all");
  const [query, setQuery] = useState("");
  const [visibleLimit, setVisibleLimit] = useState(PAGE_SIZE);
  const { copiedKey: copiedHash, copy: handleCopySha } = useCopyFeedback();

  const preparedRows = useMemo(
    () =>
      auditLogs.map((rec) => ({
        rec,
        maskedTarget: maskUrlOrPathField(rec.targetPath, privacyMode),
        maskedNote: maskSensitive(rec.note, privacyMode),
        actionLabel: formatActionLabel(rec.action),
      })),
    [auditLogs, privacyMode],
  );

  const visibleRows = useMemo(() => {
    const q = query.trim().toLowerCase();
    return preparedRows.filter(({ rec, maskedTarget, maskedNote, actionLabel }) => {
      if (filter !== "all" && !rec.app.toLowerCase().includes(filter)) {
        return false;
      }
      if (!q) return true;
      return (
        rec.app.toLowerCase().includes(q) ||
        rec.action.toLowerCase().includes(q) ||
        actionLabel.toLowerCase().includes(q) ||
        maskedTarget.toLowerCase().includes(q) ||
        maskedNote.toLowerCase().includes(q)
      );
    });
  }, [preparedRows, filter, query]);

  const pagedRows = visibleRows.slice(0, visibleLimit);

  return (
    <section className="card">
      <div className="card-header">
        <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 10 }}>
          <h2 className="card-title">
            <FileTextIcon size={15} />
            <span>本地操作审计日志（含 SHA-256 校验值）</span>
          </h2>
          {auditLogs.length > 0 && (
            <>
              <div className="seg" role="group" aria-label="按应用筛选审计日志">
                {APP_FILTERS.map((key) => (
                  <button
                    key={key}
                    type="button"
                    className={filter === key ? "active" : ""}
                    onClick={() => {
                      setFilter(key);
                      setVisibleLimit(PAGE_SIZE);
                    }}
                  >
                    {APP_FILTER_LABELS[key]}
                  </button>
                ))}
              </div>
              <input
                type="search"
                className="audit-search-input"
                aria-label="筛选操作或说明"
                placeholder="筛选操作、路径或说明…"
                value={query}
                onChange={(e) => {
                  setQuery(e.target.value);
                  setVisibleLimit(PAGE_SIZE);
                }}
              />
            </>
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
        <>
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
                {pagedRows.map(({ rec, maskedTarget, maskedNote, actionLabel }, idx) => {
                  const rowKey = `${rec.timestamp}-${rec.app}-${rec.action}-${idx}`;
                  return (
                    <tr key={rowKey}>
                      <td className="mono" style={{ whiteSpace: "nowrap" }} title={rec.timestamp}>
                        {formatAuditTime(rec.timestamp)}
                      </td>
                      <td>
                        <span className="status-badge status-missing">{rec.app}</span>
                      </td>
                      <td title={rec.action}>
                        <div style={{ fontWeight: 600 }}>{actionLabel}</div>
                        {actionLabel !== rec.action && (
                          <div className="mono" style={{ fontSize: 10.5, color: "var(--muted)" }}>
                            {rec.action}
                          </div>
                        )}
                      </td>
                      <td className="mono" style={{ maxWidth: 260, overflowWrap: "anywhere" }}>
                        {maskedTarget}
                      </td>
                      <td>
                        <div>{maskedNote}</div>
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
                          (rec.beforeSha256 || rec.afterSha256) && (
                            <div className="sha-inline">
                              {rec.beforeSha256 && (
                                <span className="sha-chip" title={`变更前 SHA-256：${rec.beforeSha256}`}>
                                  <span>前 {rec.beforeSha256.slice(0, 12)}…</span>
                                  <button
                                    type="button"
                                    className="status-icon-btn"
                                    style={{ width: 20, height: 20 }}
                                    aria-label="复制变更前 SHA-256"
                                    title="复制完整变更前 SHA-256"
                                    onClick={() => { void handleCopySha(`${rowKey}:before`, rec.beforeSha256!); }}
                                  >
                                    {copiedHash === `${rowKey}:before`
                                      ? <CheckIcon size={11} style={{ color: "var(--ok-text)" }} />
                                      : <CopyIcon size={11} />}
                                  </button>
                                </span>
                              )}
                              {rec.afterSha256 && (
                                <span className="sha-chip" title={`变更后 SHA-256：${rec.afterSha256}`}>
                                  <span>后 {rec.afterSha256.slice(0, 12)}…</span>
                                  <button
                                    type="button"
                                    className="status-icon-btn"
                                    style={{ width: 20, height: 20 }}
                                    aria-label="复制变更后 SHA-256"
                                    title="复制完整变更后 SHA-256"
                                    onClick={() => { void handleCopySha(`${rowKey}:after`, rec.afterSha256!); }}
                                  >
                                    {copiedHash === `${rowKey}:after`
                                      ? <CheckIcon size={11} style={{ color: "var(--ok-text)" }} />
                                      : <CopyIcon size={11} />}
                                  </button>
                                </span>
                              )}
                            </div>
                          )
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
          {visibleRows.length > visibleLimit && (
            <div className="card-actions" style={{ justifyContent: "space-between" }}>
              <span style={{ fontSize: 12, color: "var(--muted)" }}>
                已显示 {pagedRows.length} / {visibleRows.length} 条记录
              </span>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => setVisibleLimit((prev) => prev + PAGE_SIZE)}
              >
                加载更多（+{Math.min(PAGE_SIZE, visibleRows.length - visibleLimit)} 条）
              </button>
            </div>
          )}
        </>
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
});
