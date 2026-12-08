import { memo } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { ConfigHealthReport } from "../../shared/ipc";
import { maskSensitive, maskUrlOrPathField } from "../../shared/privacy";

interface ConfigHealthBannerProps {
  health: ConfigHealthReport | null;
  privacyMode: boolean;
  onRecoverPending: (app: string, installRoot: string, txId: string) => Promise<void>;
  onResolveBlocked: (installRoot: string, txId: string) => Promise<void>;
}

export const ConfigHealthBanner = memo(function ConfigHealthBanner({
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
      <div className="section-heading-sm">
        {isDegraded
          ? `检测到 ${health.issueCount} 项配置/备份健康异常（已保留当前状态，未自动覆盖）`
          : health.pendingTransactionCount > 0
            ? `检测到 ${health.pendingTransactionCount} 项未完成的操作（共 ${health.issueCount} 项状态提示）`
            : `检测到 ${health.issueCount} 项待收尾的发布/恢复提示`}
      </div>
      {health.issues.map((issue, idx) => (
        <div key={`${issue.code}-${idx}`} className="mt-xs">
          <strong>[{issue.component}]</strong> {maskSensitive(issue.summary, privacyMode)}
          <div className="brand-sub mt-xxs">
            {maskSensitive(issue.guidance, privacyMode)}
          </div>
        </div>
      ))}
      {health.pendingTransactions.length > 0 && (
        <div className="stack-xs mt-sm">
          {health.pendingTransactions.map((tx) => (
            <div key={`${tx.app}-${tx.txId}`} className="row-between divider-top-tight">
              <div>
                <span className="mono">
                  {tx.app} / {tx.txId} ({tx.state})
                </span>{" "}
                — {maskUrlOrPathField(tx.installRoot, privacyMode)}
              </div>
              <div className="row-wrap">
                {!tx.blockedExternalChange ? (
                  <BusyButton
                    busyKey={"RecoverPending:" + tx.txId}
                    className="btn btn-primary btn-sm"
                    onAction={() => onRecoverPending(tx.app, tx.installRoot, tx.txId)}
                  >
                    继续完成恢复
                  </BusyButton>
                ) : (
                  <BusyButton
                    busyKey={"ResolveBlocked:" + tx.txId}
                    className="btn btn-sm"
                    onAction={() => onResolveBlocked(tx.installRoot, tx.txId)}
                  >
                    标记已手动处理
                  </BusyButton>
                )}
              </div>
            </div>
          ))}
        </div>
      )}
    </section>
  );
});
