import { useEffect, useState } from "react";
import { ChineseReference } from "./ChineseReference";
import { BusyButton, useBusyAction } from "../../shared/BusyButton";
import type { AllAppsScanReport, ClientCompatibility } from "../../shared/ipc";
import { CheckIcon } from "../../ui/Icons";
import { StepMoreMenu, type StepMoreMenuItem } from "../../ui/StepMoreMenu";
import {
  isBackupPending,
  localizationAction,
  type ClientKey,
} from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

export interface ClientLocalizationCardProps {
  client: ClientKey;
  scan: AllAppsScanReport | null;
  compatibility?: ClientCompatibility;
  actions: LocalizationController;
  stepState: "active" | "done" | "waiting";
  onOpenPackUpdater?: () => void;
}

export function ClientLocalizationCard({
  client,
  scan,
  compatibility,
  actions,
  stepState,
  onOpenPackUpdater,
}: ClientLocalizationCardProps) {
  const [menuOpen, setMenuOpen] = useState(false);

  useEffect(() => {
    setMenuOpen(false);
  }, [client]);
  const { handleRestore } = actions;
  const switching = useBusyAction(`${client}:TrackProtocol`).pending;
  const {
    detected, installRoot, asarPath, hasBackup, autoPortable, switchToPortable, canLocalize, canRestore, referenceClient, localizationHint, busyKey, runLocalize,
  } = localizationAction(client, scan, actions, compatibility);
  const backupPending = isBackupPending(client, scan);
  const locale = actions.packLocales?.[client];
  const targetLocale = locale && locale !== "zh-CN"
    ? <span className="step-summary">下次使用 {locale}</span>
    : null;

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
            description: localizationHint,
            disabled: switching || !canLocalize,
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
            <span className="step-summary">{backupPending ? "校验中…" : client === "codex" ? "已应用汉化补丁" : "已完成汉化"}</span>
            {localizationHint ? <span className="inline-tip text-warn">{localizationHint}</span> : targetLocale}
          </div>
          <div className="step-inline-actions">
            {canRestore ? (
              <BusyButton
                busyKey={`${client}:Restore`}
                className="btn step-inline-btn"
                disabled={switching}
                onAction={() => handleRestore(client, asarPath, installRoot)}
              >
                一键还原
              </BusyButton>
            ) : (
              <BusyButton
                busyKey={busyKey}
                className="btn step-inline-btn"
                disabled={switching || !canLocalize}
                title={localizationHint}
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
          {localizationHint ? <span className="inline-tip text-warn">{localizationHint}</span> : targetLocale ?? (!detected ? (
            <span className="step-summary">完成第 1 步后可用</span>
          ) : backupPending ? (
            <span className="step-summary">校验备份中…</span>
          ) : hasBackup ? (
            <span className="step-summary">当前为原版，已保留备份</span>
          ) : autoPortable ? (
            <span className="step-summary">将创建便携副本，不影响原版</span>
          ) : (
            <span className="step-summary">当前为原版，支持一键还原</span>
          ))}
        </div>

        {detected && (
          <div className="step-inline-actions">
            {referenceClient ? (
              <ChineseReference key={referenceClient} client={referenceClient} locale={locale} className="btn btn-primary step-cta-btn" />
            ) : (
              <BusyButton
                busyKey={busyKey}
                className="btn btn-primary step-cta-btn"
                disabled={switching || !canLocalize}
                title={localizationHint}
                onAction={runLocalize}
              >
                {switchToPortable ? "切换到便携版" : "一键汉化"}
              </BusyButton>
            )}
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
