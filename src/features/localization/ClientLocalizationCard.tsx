import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import { CheckIcon } from "../../ui/Icons";
import {
  CLIENT_DISPLAY_NAMES,
  isClientLocalized,
  needsPortableCopy,
  type ClientKey,
} from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

export interface ClientLocalizationCardProps {
  client: ClientKey;
  scan: AllAppsScanReport | null;
  actions: LocalizationController;
  stepState: "active" | "done" | "waiting";
}

export function ClientLocalizationCard({
  client,
  scan,
  actions,
  stepState,
}: ClientLocalizationCardProps) {
  const {
    handleLocalizeCodex,
    handleOneClickLocalizeMsixCodex,
    handleLocalizeClaude,
    handleOneClickLocalizeMsixClaude,
    handleLocalizeAntigravity,
    handleRestore,
    handleLaunchApp,
  } = actions;

  const isCodex = client === "codex";
  const isClaude = client === "claude";
  const clientName = CLIENT_DISPLAY_NAMES[client];

  const detected = isCodex
    ? Boolean(scan?.codex.detected)
    : isClaude
      ? Boolean(scan?.claude.detected)
      : Boolean(scan?.antigravity.detected);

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

  const hasBackup = isCodex
    ? Boolean(scan?.codex.hasBackup)
    : isClaude
      ? Boolean(scan?.claude.hasBackup)
      : Boolean(scan?.antigravity.hasBackup);
  const isLocalized = isClientLocalized(client, scan);

  const backupPending = Boolean(scan?.backupCheckPending && detected);
  const autoPortable = needsPortableCopy(client, scan);

  async function runLocalize() {
    if (isCodex) {
      if (autoPortable) {
        await handleOneClickLocalizeMsixCodex?.(installRoot);
      } else {
        await handleLocalizeCodex(asarPath, installRoot);
      }
      return;
    }
    if (isClaude) {
      if (autoPortable) {
        await handleOneClickLocalizeMsixClaude?.(installRoot);
      } else {
        await handleLocalizeClaude(asarPath, installRoot);
      }
      return;
    }
    await handleLocalizeAntigravity(asarPath, installRoot);
  }

  const canLocalize = detected && (autoPortable ? Boolean(installRoot) : Boolean(asarPath));
  const busyKey = isCodex
    ? autoPortable
      ? "codex:CodexPortableClone"
      : "codex:LocalizeCodex"
    : isClaude
      ? autoPortable
        ? "claude:ClaudePortableClone"
        : "claude:LocalizeClaude"
      : "antigravity:LocalizeAntigravity";

  const canRestore =
    detected &&
    hasBackup &&
    isLocalized &&
    Boolean(asarPath) &&
    !(isClaude && scan?.claude.installKind === "msix-store");
  const canLaunch = detected && Boolean(installRoot) && !autoPortable && Boolean(handleLaunchApp);

  if (stepState === "done") {
    return (
      <section className="step-card step-card--row step-card--done" aria-label="第 2 步：汉化增强">
        <div className="step-header">
          <div className="step-title-group">
            <span className="step-index step-index--done" aria-hidden="true">
              <CheckIcon size={14} />
            </span>
            <h3 className="step-heading">汉化增强</h3>
            <span className="step-summary">{backupPending ? "校验中…" : "已完成汉化"}</span>
          </div>
          <div className="step-inline-actions">
            {canLaunch && (
              <BusyButton
                busyKey={`${client}:LaunchApp`}
                className="btn step-inline-btn"
                title={`打开 ${clientName}`}
                onAction={() => handleLaunchApp(client, installRoot)}
              >
                打开应用
              </BusyButton>
            )}
            <BusyButton
              busyKey={busyKey}
              className="btn step-inline-btn"
              disabled={!canLocalize}
              onAction={runLocalize}
            >
              重新汉化
            </BusyButton>
            {canRestore && (
              <BusyButton
                busyKey={`${client}:Restore`}
                className="btn step-inline-btn"
                onAction={() => handleRestore(client, asarPath, installRoot)}
              >
                一键还原
              </BusyButton>
            )}
          </div>
        </div>
      </section>
    );
  }

  const isActive = stepState === "active";

  return (
    <section
      className={`step-card step-card--row ${isActive ? "step-card--active" : !detected ? "step-card--waiting" : ""}`}
      aria-label="第 2 步：汉化增强"
    >
      <div className="step-header">
        <div className="step-title-group">
          <span className={`step-index ${isActive ? "step-index--active" : ""}`} aria-hidden="true">
            2
          </span>
          <h3 className="step-heading">汉化增强</h3>
          {!detected ? (
            <span className="step-summary">完成第 1 步后可用</span>
          ) : backupPending ? (
            <span className="step-summary">校验备份中…</span>
          ) : hasBackup ? (
            <span className="step-summary">当前为原版，已保留备份</span>
          ) : (
            <span className="step-summary">如正在运行将自动提示关闭</span>
          )}
        </div>

        {detected && (
          <div className="step-inline-actions">
            {canRestore && (
              <BusyButton
                busyKey={`${client}:Restore`}
                className="btn step-inline-btn"
                onAction={() => handleRestore(client, asarPath, installRoot)}
              >
                一键还原
              </BusyButton>
            )}
            <BusyButton
              busyKey={busyKey}
              className="btn btn-primary step-cta-btn"
              disabled={!canLocalize}
              onAction={runLocalize}
            >
              一键汉化
            </BusyButton>
          </div>
        )}
      </div>
    </section>
  );
}
