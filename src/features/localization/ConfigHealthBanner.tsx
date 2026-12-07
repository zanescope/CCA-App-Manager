import { BusyButton } from "../../shared/BusyButton";
import { ConfigHealthReport } from "../../shared/ipc";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";

interface ConfigHealthBannerProps {
  health: ConfigHealthReport | null;
  privacyMode: boolean;
  onRecoverPending: (app: string, installRoot: string, txId: string) => Promise<void>;
  onResolveBlocked: (installRoot: string, txId: string) => Promise<void>;
}

export function ConfigHealthBanner({
  health,
  privacyMode,
  onRecoverPending,
  onResolveBlocked,
}: ConfigHealthBannerProps) {
  if (!health || health.status === "healthy") {
    return null;
  }

  const isDegraded = health.status === "degraded";
  return (
    <section
      className="banner"
      data-level={isDegraded ? "error" : "warning"}
    >
      <div style={{ fontWeight: 700 }}>
        {isDegraded
          ? `检测到 ${health.issueCount} 项配置/备份健康异常（已保留现场未自动覆盖）`
          : health.pendingTransactionCount > 0
            ? `检测到 ${health.pendingTransactionCount} 项待恢复事务（共 ${health.issueCount} 项状态提示）`
            : `检测到 ${health.issueCount} 项待收尾的发布/恢复提示`}
      </div>
      {health.issues.map((issue, idx) => (
        <div key={`${issue.code}-${idx}`} style={{ marginTop: 6, fontSize: 12.5 }}>
          <strong>[{issue.component}]</strong> {maskSensitive(issue.summary, privacyMode)}
          <div className="brand-sub" style={{ marginTop: 2 }}>
            {maskSensitive(issue.guidance, privacyMode)}
          </div>
        </div>
      ))}
      {health.pendingTransactions.length > 0 && (
        <div style={{ marginTop: 10, display: "grid", gap: 8 }}>
          {health.pendingTransactions.map((tx) => (
            <div
              key={`${tx.app}-${tx.txId}`}
              style={{
                display: "flex",
                flexWrap: "wrap",
                gap: 8,
                alignItems: "center",
                justifyContent: "space-between",
                paddingTop: 8,
                borderTop: "1px solid var(--border)",
              }}
            >
              <div style={{ fontSize: 12 }}>
                <span className="mono">
                  {tx.app} / {tx.txId} ({tx.state})
                </span>{" "}
                — {maskUrlOrPathField(tx.installRoot, privacyMode)}
              </div>
              <div style={{ display: "flex", gap: 8 }}>
                {!tx.blockedExternalChange ? (
                  <BusyButton
                    busyKey={"RecoverPending:" + tx.txId}
                    className="btn btn-primary btn-sm"
                    onAction={() => onRecoverPending(tx.app, tx.installRoot, tx.txId)}
                  >
                    继续受控恢复
                  </BusyButton>
                ) : (
                  <BusyButton
                    busyKey={"ResolveBlocked:" + tx.txId}
                    className="btn btn-sm"
                    onAction={() => onResolveBlocked(tx.installRoot, tx.txId)}
                  >
                    标记已人工处理
                  </BusyButton>
                )}
              </div>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}
