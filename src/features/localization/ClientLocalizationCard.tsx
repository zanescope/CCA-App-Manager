import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import { CheckIcon } from "../../ui/Icons";
import { CLIENT_DISPLAY_NAMES, needsPortableCopy, type ClientKey } from "./clientMetadata";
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

  const backupPending = Boolean(scan?.backupCheckPending && detected);
  const autoPortable = needsPortableCopy(client, scan);

  async function runLocalize() {
    if (isCodex) {
      if (autoPortable) {
        await handleOneClickLocalizeMsixCodex?.(installRoot);
      } else {
        await handleLocalizeCodex(asarPath);
      }
      return;
    }
    if (isClaude) {
      if (autoPortable) {
        await handleOneClickLocalizeMsixClaude?.(installRoot);
      } else {
        await handleLocalizeClaude(asarPath);
      }
      return;
    }
    await handleLocalizeAntigravity(asarPath);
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

  const canRestore = detected && hasBackup && Boolean(asarPath) && !(isClaude && scan?.claude.installKind === "msix-store");

  if (stepState === "done") {
    return (
      <section className="step-card step-card--done" aria-label="第 2 步：界面汉化">
        <div className="step-header">
          <div className="step-title-group">
            <span className="step-index step-index--done" aria-hidden="true">
              <CheckIcon size={14} />
            </span>
            <h3 className="step-heading">界面汉化</h3>
            <span className="step-summary">{backupPending ? "校验中…" : "已存在原版备份"}</span>
          </div>
          <div className="step-inline-actions">
            <BusyButton
              busyKey={busyKey}
              className="btn btn-text"
              disabled={!canLocalize}
              onAction={runLocalize}
            >
              重新汉化
            </BusyButton>
            {canRestore && (
              <BusyButton
                busyKey={`${client}:Restore`}
                className="btn btn-text"
                onAction={() => handleRestore(client, asarPath)}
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
      className={`step-card ${isActive ? "step-card--active" : "step-card--waiting"}`}
      aria-label="第 2 步：界面汉化"
    >
      <div className="step-header">
        <div className="step-title-group">
          <span className={`step-index ${isActive ? "step-index--active" : ""}`} aria-hidden="true">
            2
          </span>
          <h3 className="step-heading">界面汉化</h3>
          {!detected && <span className="step-summary">完成第 1 步后可用</span>}
          {backupPending && <span className="step-summary">校验备份中…</span>}
        </div>
      </div>

      {detected && (
        <div className="step-body">
          <div className="step-action-row">
            <BusyButton
              busyKey={busyKey}
              className={isActive ? "btn btn-primary" : "btn"}
              disabled={!canLocalize}
              onAction={runLocalize}
            >
              一键汉化
            </BusyButton>
            {canRestore && (
              <BusyButton
                busyKey={`${client}:Restore`}
                className="btn btn-text"
                onAction={() => handleRestore(client, asarPath)}
              >
                一键还原
              </BusyButton>
            )}
          </div>
          <p className="inline-tip m-0">汉化前请先退出 {clientName}。</p>
        </div>
      )}
    </section>
  );
}
