import type { AllAppsScanReport } from "../../shared/ipc";
import { CLIENT_DISPLAY_NAMES, CLIENT_ORDER, currentCompatibility } from "../localization/clientMetadata";
import type { CompatibilityController } from "./useClientCompatibility";

export function CompatibilityExpiryBanner({ controller, scan }: {
  controller?: CompatibilityController;
  scan: AllAppsScanReport | null;
}) {
  const report = controller?.report;
  if (!controller || !report?.expired) return null;
  const pending = CLIENT_ORDER.filter(app => {
    const client = currentCompatibility(app, scan, report);
    return client?.localization === "deferred" || client?.plugin === "deferred";
  });
  const canRecover = report.autoRestore && pending.length > 0;
  return (
    <div className="banner row-between" data-level="warning" role="alert">
      <span>
        兼容规则已过期，自动恢复已暂停。禁用规则仍然有效。
        {report.pendingAssets && canRecover && "新词库尚未就绪，本次将使用上次验证的词库。"}
        {canRecover && `可为 ${pending.map(app => CLIENT_DISPLAY_NAMES[app]).join("、")} 恢复之前启用的功能。`}
        {controller.manualError || controller.error}
      </span>
      <div className="row-wrap">
        {canRecover && (
          <button className="btn btn-sm" type="button" disabled={controller.disabled}
            onClick={() => void controller.check({ confirmExpiredRevision: report.revision })}>
            仅本次确认恢复
          </button>
        )}
        <button className="btn btn-sm" type="button" disabled={controller.disabled}
          onClick={() => void controller.check({ forceSync: true })}>重新同步兼容规则</button>
      </div>
    </div>
  );
}
