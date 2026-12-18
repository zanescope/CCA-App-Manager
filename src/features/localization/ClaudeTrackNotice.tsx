import { useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import type { AllAppsScanReport, ClaudeInstallTrack } from "../../shared/ipc";
import type { ClientKey } from "./clientMetadata";
import type { LocalizationController } from "./useLocalization";

interface ClaudeTrackNoticeProps {
  client?: ClientKey;
  scan: AllAppsScanReport | null;
  actions: Pick<LocalizationController, "handleConfigureClaudeProtocol"> &
    Partial<Pick<LocalizationController, "handleSyncClientProtocol">>;
}

const PROGID_BY_CLIENT: Record<ClientKey, { scheme: string; progid: string }> = {
  claude: { scheme: "claude", progid: "CCA.ClaudeDesktop" },
  codex: { scheme: "codex", progid: "CCA.CodexDesktop" },
  antigravity: { scheme: "antigravity", progid: "CCA.AntigravityDesktop" },
};

function toChannelTrack(raw: string | undefined, installKind: string): ClaudeInstallTrack {
  if (raw === "official") return "official";
  if (raw === "store") return "store";
  return installKind === "official-installer" ? "official" : "store";
}

export function ClaudeTrackNotice({
  client = "claude",
  scan,
  actions,
}: ClaudeTrackNoticeProps) {
  const [dismissedByClient, setDismissedByClient] = useState<Partial<Record<ClientKey, boolean>>>({});

  if (!scan || scan.os !== "windows") {
    return null;
  }

  const detected =
    client === "claude"
      ? Boolean(scan.claude.detected)
      : client === "codex"
        ? Boolean(scan.codex.detected)
        : Boolean(scan.antigravity.detected);
  if (!detected) {
    return null;
  }

  // Strictly 2-channel switcher (官网安装版 / 微软商店版) shown ONLY when Claude has both official & store.
  const options = client === "claude" ? (scan.claudeInstallOptions ?? []) : [];
  const hasMultipleChannels = client === "claude" && options.length > 1;

  const activeOption = options.find((item) => item.active);
  const claudeActiveTrack = toChannelTrack(activeOption?.track, scan.claude.installKind);

  const installKind =
    client === "claude"
      ? scan.claude.installKind
      : client === "codex"
        ? scan.codex.installKind
        : scan.antigravity.installKind;

  const protoMeta = PROGID_BY_CLIENT[client];
  const proto =
    client === "claude"
      ? (scan.claudeProtocolStatus ?? null)
      : client === "codex"
        ? (scan.codexProtocolStatus ?? null)
        : (scan.antigravityProtocolStatus ?? null);

  const isStoreRaw = installKind === "msix-store";
  const hasWin32ProtocolConflict = Boolean(
    !isStoreRaw &&
      proto?.msixProtocolPresent &&
      proto.userChoiceProgid !== protoMeta.progid,
  );
  const hasStoreRevertNotice = Boolean(
    isStoreRaw && proto?.userChoiceProgid === protoMeta.progid,
  );
  const showProtocolAction =
    !dismissedByClient[client] && (hasWin32ProtocolConflict || hasStoreRevertNotice);

  if (!hasMultipleChannels && !showProtocolAction) {
    return null;
  }

  const distinctVersions = new Set(
    options
      .map((item) => item.appVersion?.trim())
      .filter((v): v is string => Boolean(v)),
  );
  const showVersionOnPills = distinctVersions.size > 1;

  async function runProtocolConfirm() {
    if (client === "claude") {
      await actions.handleConfigureClaudeProtocol(claudeActiveTrack, true);
    } else if (actions.handleSyncClientProtocol) {
      await actions.handleSyncClientProtocol(client, null, true);
    }
  }

  const protocolTooltip = hasStoreRevertNotice
    ? `当前系统 ${protoMeta.scheme}:// 仍指向便携副本/桌面版，点击打开「默认应用」切回微软商店版`
    : `首次需在系统「默认应用」确认一次 ${protoMeta.scheme}:// 回调，确认后切换版本或更新便携副本都会自动跟随，无需卸载微软商店版`;

  return (
    <div className="claude-track-floating-anchor">
      <div className="claude-track-floating-track">
        <aside
          className="claude-track-floating"
          aria-label={
            client === "claude" ? "Claude 版本选择与登录回调设置" : `${protoMeta.scheme} 协议回调设置`
          }
          role="region"
        >
          {hasMultipleChannels && (
            <div
              className="segmented-well claude-track-pills"
              role="group"
              aria-label="选择 Claude 版本"
              title="检测到多个 Claude 版本，不会删除任一版本或历史记录，切换时自动同步桌面快捷方式与登录回调"
            >
              {options.map((opt) => {
                const track = toChannelTrack(opt.track, opt.installKind);
                const versionText = opt.appVersion ? ` v${opt.appVersion}` : "";
                const backingHint = opt.installKind === "portable" ? "（便携副本承载）" : "";
                const pillTitle = `${opt.label}${backingHint}${versionText} · ${opt.installRoot}`;
                return (
                  <BusyButton
                    key={opt.track}
                    busyKey="claude:TrackProtocol"
                    className={`seg-tab claude-track-pill${opt.active ? " active" : ""}`}
                    aria-pressed={opt.active}
                    disabled={opt.active}
                    title={pillTitle}
                    onAction={() => {
                      setDismissedByClient((prev) => ({ ...prev, claude: false }));
                      return actions.handleConfigureClaudeProtocol(track, false);
                    }}
                  >
                    {opt.label}
                    {showVersionOnPills ? versionText : ""}
                  </BusyButton>
                );
              })}
            </div>
          )}

          {hasMultipleChannels && showProtocolAction && (
            <span className="claude-track-sep" aria-hidden="true" />
          )}

          {showProtocolAction && (
            <div className="claude-track-actions">
              <BusyButton
                busyKey={`${client}:TrackProtocol`}
                className="claude-track-proto-btn"
                title={protocolTooltip}
                onAction={runProtocolConfirm}
              >
                <span className="claude-track-dot" aria-hidden="true" />
                <span>
                  {hasStoreRevertNotice
                    ? `切回 ${protoMeta.scheme}:// 原版回调`
                    : `确认 ${protoMeta.scheme}:// 回调`}
                </span>
              </BusyButton>
              <button
                type="button"
                className="claude-track-dismiss"
                aria-label="暂时收起回调提示"
                title="暂时收起"
                onClick={() =>
                  setDismissedByClient((prev) => ({ ...prev, [client]: true }))
                }
              >
                ×
              </button>
            </div>
          )}
        </aside>
      </div>
    </div>
  );
}
