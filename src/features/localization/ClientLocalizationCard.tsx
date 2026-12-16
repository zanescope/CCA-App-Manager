import { useEffect, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport } from "../../shared/ipc";
import { CheckIcon } from "../../ui/Icons";
import { StepMoreMenu, type StepMoreMenuItem } from "../../ui/StepMoreMenu";
import {
  isBackupPending,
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
  onOpenPackUpdater?: () => void;
}

export function ClientLocalizationCard({
  client,
  scan,
  actions,
  stepState,
  onOpenPackUpdater,
}: ClientLocalizationCardProps) {
  const [menuOpen, setMenuOpen] = useState(false);

  useEffect(() => {
    setMenuOpen(false);
  }, [client]);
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

  const backupPending = Boolean(isBackupPending(client, scan));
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

  const packMenuItem: StepMoreMenuItem[] = onOpenPackUpdater
    ? [
        {
          id: "update-packs",
          label: "更新词库",
          onSelect: onOpenPackUpdater,
        },
      ]
    : [];

  if (stepState === "done") {
    const doneMoreItems: StepMoreMenuItem[] = canRestore
      ? [
          {
            id: "relocalize",
            label: "重新汉化",
            disabled: !canLocalize,
            onSelect: runLocalize,
          },
          ...packMenuItem,
        ]
      : packMenuItem;

    return (
      <section
        className={`step-card step-card--row step-card--done ${menuOpen ? "step-card--menu-open" : ""}`}
        aria-label="第 2 步：汉化增强"
      >
        <div className="step-header">
          <div className="step-title-group">
            <span className="step-index step-index--done" aria-hidden="true">
              <CheckIcon size={14} />
            </span>
            <h3 className="step-heading">汉化增强</h3>
            <span className="step-summary">{backupPending ? "校验中…" : "已完成汉化"}</span>
          </div>
          <div className="step-inline-actions">
            {canRestore ? (
              <BusyButton
                busyKey={`${client}:Restore`}
                className="btn step-inline-btn"
                onAction={() => handleRestore(client, asarPath, installRoot)}
              >
                一键还原
              </BusyButton>
            ) : (
              <BusyButton
                busyKey={busyKey}
                className="btn step-inline-btn"
                disabled={!canLocalize}
                onAction={runLocalize}
              >
                重新汉化
              </BusyButton>
            )}
            {doneMoreItems.length > 0 && (
              <StepMoreMenu
                ariaLabel="更多汉化操作"
                onOpenChange={setMenuOpen}
                items={doneMoreItems}
              />
            )}
          </div>
        </div>
      </section>
    );
  }

  const isActive = stepState === "active";

  return (
    <section
      className={`step-card step-card--row ${isActive ? "step-card--active" : !detected ? "step-card--waiting" : ""} ${menuOpen ? "step-card--menu-open" : ""}`}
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
          ) : autoPortable ? (
            <span className="step-summary">将创建便携副本，不影响原版</span>
          ) : (
            <span className="step-summary">当前为原版，支持一键还原</span>
          )}
        </div>

        {detected && (
          <div className="step-inline-actions">
            <BusyButton
              busyKey={busyKey}
              className="btn btn-primary step-cta-btn"
              disabled={!canLocalize}
              onAction={runLocalize}
            >
              一键汉化
            </BusyButton>
            {packMenuItem.length > 0 && (
              <StepMoreMenu
                ariaLabel="更多汉化操作"
                onOpenChange={setMenuOpen}
                items={packMenuItem}
              />
            )}
          </div>
        )}
      </div>
    </section>
  );
}
