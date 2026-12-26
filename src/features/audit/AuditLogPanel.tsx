import { memo, useEffect, useMemo, useRef, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { AuditRecord } from "../../shared/ipc";
import { cleanDisplayPath } from "../../shared/format";
import { maskSensitive, maskSensitiveJson, maskUrlOrPathField } from "../../shared/privacy";
import { useCopyFeedback } from "../../shared/useCopyFeedback";
import { CheckIcon, CopyIcon } from "../../ui/Icons";

interface AuditLogPanelProps {
  auditLogs: AuditRecord[];
  privacyMode: boolean;
  exportPreview?: { label: string; content: string } | null;
  onExportAuditLogs?: (privacyMode: boolean) => Promise<void>;
  onCollectDiagnostics?: () => Promise<void>;
  onClearAuditLogs?: () => Promise<void>;
  onSaveScanSummary?: () => Promise<void>;
}

const APP_FILTERS = ["all", "claude", "codex", "antigravity"] as const;
type AppFilter = (typeof APP_FILTERS)[number];

const APP_FILTER_LABELS: Record<AppFilter, string> = {
  all: "全部",
  claude: "Claude",
  codex: "Codex",
  antigravity: "Antigravity",
};

const ACTION_LABELS: Record<string, string> = {
  scan_all_apps: "环境扫描",
  scan: "环境扫描",
  localize_codex: "汉化 Codex",
  localize_claude: "汉化 Claude",
  localize_antigravity: "汉化 Antigravity",
  backup_asar: "版本备份",
  restore_asar: "还原备份",
  connection_switch: "应用接口配置",
  connection_recover: "恢复接口配置",
  verify_models: "接口核验",
  verify_evidence: "深度核验",
  deep_clean: "残留清理",
  managed_uninstall: "便携副本卸载",
  codex_portable_clone: "准备 Codex 运行目录",
  claude_portable_clone: "准备 Claude 运行目录",
  codex_archive_install: "导入 Codex 离线包",
  i18n_pack_sync: "同步远程词库",
  i18n_pack_clear: "清除手动词库覆盖",
  manager_update_download: "下载管理器安装包",
  launch_manager_installer: "启动管理器安装程序",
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
  onClearAuditLogs,
  onSaveScanSummary,
}: AuditLogPanelProps) {
  const [filter, setFilter] = useState<AppFilter>("all");
  const [query, setQuery] = useState("");
  const [visibleLimit, setVisibleLimit] = useState(PAGE_SIZE);
  const [confirmingClear, setConfirmingClear] = useState(false);
  const recordsRef = useRef<HTMLDivElement>(null);
  const { copiedKey: copiedHash, copy: handleCopySha } = useCopyFeedback();

  useEffect(() => {
    if (auditLogs.length === 0) setConfirmingClear(false);
  }, [auditLogs.length]);

  function resetResults() {
    setVisibleLimit(PAGE_SIZE);
    if (recordsRef.current) recordsRef.current.scrollTop = 0;
  }

  const preparedRows = useMemo(
    () =>
      auditLogs.map((rec) => ({
        rec,
        maskedTarget: maskUrlOrPathField(cleanDisplayPath(rec.targetPath), privacyMode),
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
    <section className="card card-compact audit-panel">
      <div className="card-header">
        <div className="row-wrap">
          <h2 className="card-title">操作审计日志</h2>
          {auditLogs.length > 0 && (
            <span className="status-badge status-missing">
              {visibleRows.length === auditLogs.length
                ? `${auditLogs.length} 条`
                : `${visibleRows.length} / ${auditLogs.length} 条`}
            </span>
          )}
        </div>
        <div className="row-wrap">
          {onSaveScanSummary && (
            <BusyButton busyKey="SaveScanSummary" className="btn btn-sm" onAction={onSaveScanSummary}
              title="将最近一次扫描的检测结果写入审计日志，并保存可复用的扫描缓存">
              记录最近扫描
            </BusyButton>
          )}
          {onExportAuditLogs && (
            <BusyButton busyKey="ExportAuditLogs" className="btn btn-sm" onAction={() => onExportAuditLogs(privacyMode)}>
              {privacyMode ? "导出脱敏日志 JSON" : "导出审计日志 JSON"}
            </BusyButton>
          )}
          {onCollectDiagnostics && (
            <BusyButton busyKey="CollectDiagnostics" className="btn btn-sm" onAction={() => onCollectDiagnostics()}>
              复制脱敏诊断包
            </BusyButton>
          )}
          {onClearAuditLogs && (
            confirmingClear ? (
              <>
                <BusyButton
                  busyKey="ClearAuditLogs"
                  className="btn btn-danger btn-sm"
                  disabled={auditLogs.length === 0}
                  onAction={async () => {
                    await onClearAuditLogs();
                    setConfirmingClear(false);
                    setFilter("all");
                    setQuery("");
                    resetResults();
                  }}
                >
                  确认清理
                </BusyButton>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => setConfirmingClear(false)}
                >
                  取消
                </button>
              </>
            ) : (
              <button
                type="button"
                className="btn btn-sm"
                disabled={auditLogs.length === 0}
                onClick={() => setConfirmingClear(true)}
              >
                清理记录
              </button>
            )
          )}
        </div>
      </div>

      {auditLogs.length > 0 && (
        <div className="audit-filter-bar">
          <div className="seg" role="group" aria-label="按应用筛选审计日志">
            {APP_FILTERS.map((key) => (
              <button
                key={key}
                type="button"
                className={filter === key ? "active" : ""}
                onClick={() => {
                  setFilter(key);
                  resetResults();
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
              resetResults();
            }}
          />
        </div>
      )}

      {exportPreview && (
        <details open className="details-box mb-sm">
          <summary>
            {exportPreview.label}（{exportPreview.content.length} 字符）
          </summary>
          <pre
            className="mono"
            style={{
              marginTop: 6,
              padding: 10,
              maxHeight: "min(220px, 12vh)",
              marginBottom: 0,
              overflow: "auto",
              background: "var(--bg-surface)",
              border: "1px solid var(--border)",
              borderRadius: 8,
            }}
          >
            {maskSensitiveJson(exportPreview.content, privacyMode)}
          </pre>
        </details>
      )}

      {auditLogs.length === 0 ? (
        <p className="inline-tip mt-xs mb-0">暂无操作记录。</p>
      ) : (
        <>
          <div className="table-wrap audit-records" ref={recordsRef} role="region" aria-label="操作记录列表" tabIndex={0}>
            <table className="audit-table">
              <thead>
                <tr>
                  <th scope="col">时间</th>
                  <th scope="col">应用</th>
                  <th scope="col">操作</th>
                  <th scope="col">目标路径或接口</th>
                  <th scope="col">说明与校验</th>
                </tr>
              </thead>
              <tbody>
                {visibleRows.length === 0 && (
                  <tr><td colSpan={5} className="inline-tip">当前筛选条件下无匹配记录。</td></tr>
                )}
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
                      </td>
                      <td className="mono">
                        {maskedTarget}
                      </td>
                      <td>
                        <div>{maskedNote}</div>
                        {rec.files?.length ? (
                          <details className="mt-xxs">
                            <summary style={{ cursor: "pointer" }}>查看 {rec.files.length} 个文件校验值</summary>
                            {rec.files.map((file) => (
                              <div key={file.targetPath} className="mono mt-xxs">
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
                                <span className="sha-chip mono" title={`变更前 SHA-256：${rec.beforeSha256}`}>
                                  <span>前 {rec.beforeSha256.slice(0, 12)}…</span>
                                  <button
                                    type="button"
                                    className="btn btn-ghost btn-sm btn-icon"
                                    style={{ width: 20, minHeight: 20 }}
                                    aria-label="复制变更前 SHA-256"
                                    onClick={() => {
                                      void handleCopySha(`${rowKey}:before`, rec.beforeSha256!);
                                    }}
                                  >
                                    {copiedHash === `${rowKey}:before` ? (
                                      <CheckIcon size={11} className="text-ok" />
                                    ) : (
                                      <CopyIcon size={11} />
                                    )}
                                  </button>
                                </span>
                              )}
                              {rec.afterSha256 && (
                                <span className="sha-chip mono" title={`变更后 SHA-256：${rec.afterSha256}`}>
                                  <span>后 {rec.afterSha256.slice(0, 12)}…</span>
                                  <button
                                    type="button"
                                    className="btn btn-ghost btn-sm btn-icon"
                                    style={{ width: 20, minHeight: 20 }}
                                    aria-label="复制变更后 SHA-256"
                                    onClick={() => {
                                      void handleCopySha(`${rowKey}:after`, rec.afterSha256!);
                                    }}
                                  >
                                    {copiedHash === `${rowKey}:after` ? (
                                      <CheckIcon size={11} className="text-ok" />
                                    ) : (
                                      <CopyIcon size={11} />
                                    )}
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
            <div className="card-actions row-between">
              <span className="inline-tip">
                已显示 {pagedRows.length} / {visibleRows.length} 条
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
    </section>
  );
});
