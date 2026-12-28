import { ProbeStatus } from "./ProbeStatus";
import { useEffect, useState } from "react";
import { ClientLanguageAction, languageMenu } from "./ClientActions";
import { useBusyAction } from "../../shared/BusyButton";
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
  const switching = useBusyAction(`${client}:TrackProtocol`).pending;
  const language = localizationAction(client, scan, actions, compatibility);
  const { detected, hasBackup, autoPortable, localizationHint } = language;
  const primary = <ClientLanguageAction client={client} actions={actions} switching={switching}
    language={language} done={stepState === "done"} />;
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

  const moreItems = [...languageMenu(language, switching), ...packMenuItem];
  if (stepState === "done") {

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
            <ProbeStatus result={compatibility} restore={{ client, language, busy: switching }} />
            <span className="step-summary">{backupPending ? "校验中…" : client === "codex" ? "已应用汉化补丁" : "已完成汉化"}</span>
            {localizationHint ? <span className="inline-tip text-warn">{localizationHint}</span> : targetLocale}
          </div>
          <div className="step-inline-actions">
            {primary}
            {moreItems.length > 0 && (
              <StepMoreMenu
                ariaLabel="更多汉化操作"
                onOpenChange={setMenuOpen}
                items={moreItems}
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
            <ProbeStatus result={compatibility} restore={{ client, language, busy: switching }} />
          {localizationHint ? <span className="inline-tip text-warn">{localizationHint}</span> : targetLocale ?? (!detected ? (
            <span className="step-summary">完成第 1 步后可用</span>
          ) : backupPending ? (
            <span className="step-summary">校验备份中…</span>
          ) : hasBackup && language.canRestore ? (
            <span className="step-summary">已安装配置插件，已保留原版备份</span>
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
            {primary}
            {moreItems.length > 0 && (
              <StepMoreMenu
                ariaLabel="更多汉化操作"
                onOpenChange={setMenuOpen}
                items={moreItems}
              />
            )}
          </div>
        )}
      </div>
    </section>
  );
}
