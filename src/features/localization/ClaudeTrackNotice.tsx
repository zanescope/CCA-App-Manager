import { useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { cleanDisplayPath } from "../../shared/format";
import type { AllAppsScanReport, ClientInstallTrack } from "../../shared/ipc";
import { CLIENT_DISPLAY_NAMES, type ClientKey } from "./clientMetadata";
import { clientVersionEvidence, isPortableTrack } from "../lifecycle/activeInstallation";
import type { LocalizationController } from "./useLocalization";

interface ClaudeTrackNoticeProps {
  client?: ClientKey;
  inline?: boolean;
  disabled?: boolean;
  privacyMode?: boolean;
  scan: AllAppsScanReport | null;
  actions: Pick<LocalizationController, "handleConfigureClaudeProtocol"> &
    Partial<Pick<LocalizationController, "handleSyncClientProtocol" | "handleConfirmMacosInstallation">>;
}

const PROGID_BY_CLIENT: Record<ClientKey, { scheme: string; progid: string }> = {
  claude: { scheme: "claude", progid: "CCA.ClaudeDesktop" },
  codex: { scheme: "codex", progid: "CCA.CodexDesktop" },
  antigravity: { scheme: "antigravity", progid: "CCA.AntigravityDesktop" },
};

function toChannelTrack(track: string, kind: string): ClientInstallTrack | null {
  if (kind === "portable" && isPortableTrack(track)) return track;
  if (kind === "linux-appimage" && /^linux-appimage-[0-9a-f]{64}$/.test(track)) {
    return track as ClientInstallTrack;
  }
  switch (track) {
    case "official": case "store": case "msix": case "portable":
    case "system": case "windows-user": case "windows-user-alt": case "windows-system":
    case "linux-appimage": case "linux-opt": case "linux-system": case "linux-user-opt": case "linux-user":
    case "macos-system": case "macos-user": case "macos-system-codex": case "macos-user-codex":
      return track;
    default:
      return kind === "official-installer" ? "official" : null;
  }
}

export function ClaudeTrackNotice({
  client = "claude",
  inline = false,
  disabled = false,
  privacyMode = false,
  scan,
  actions,
}: ClaudeTrackNoticeProps) {
  const [dismissedByClient, setDismissedByClient] = useState<Partial<Record<ClientKey, boolean>>>({});

  if (!scan || (!["windows", "macos"].includes(scan.os) && !(scan.os === "linux" && client === "antigravity"))) {
    return null;
  }

  const clientInfo = scan[client];
  if (!clientInfo?.detected) {
    return null;
  }

  const name = CLIENT_DISPLAY_NAMES[client];
  const mac = scan.os === "macos";
  const options = scan[`${client}InstallOptions`] ?? [];
  const hasMultipleChannels = options.length > 1;
  const activeMacCopy = mac && scan.macosPendingHandoffs?.includes(client)
    ? options.find((option) => option.active)
    : undefined;
  const releaseFor = (track: string, fallback?: string | null) => {
    if (!scan.clientVersions?.some(row => row.app === client)) return fallback;
    const version = clientVersionEvidence(scan, client, track);
    return version?.evidence === "known" ? version.appVersion : null;
  };
  const showVersions = new Set(options.map(item => releaseFor(item.track, item.appVersion))).size > 1;

  async function switchTrack(track: ClientInstallTrack | null, settings = false) {
    setDismissedByClient(prev => ({ ...prev, [client]: false }));
    if (client === "claude" && !mac) {
      if (track === null || track === "official" || track === "store" || track === "portable" || track === "msix") {
        await actions.handleConfigureClaudeProtocol(track, settings);
      }
    } else {
      await actions.handleSyncClientProtocol?.(client, track, settings);
    }
  }

  const installKind = clientInfo.installKind;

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
    scan.os === "windows" && !dismissedByClient[client] && (hasWin32ProtocolConflict || hasStoreRevertNotice);

  if (!hasMultipleChannels && !showProtocolAction && !activeMacCopy) {
    return null;
  }

  async function runProtocolConfirm() {
    const active = options.find(item => item.active);
    await switchTrack(client === "claude" && active ? toChannelTrack(active.track, active.installKind) : null, true);
  }

  const protocolTooltip = hasStoreRevertNotice
    ? `当前系统 ${protoMeta.scheme}:// 仍指向便携副本/桌面版，点击打开「默认应用」切回微软商店版`
    : `首次需在系统「默认应用」确认一次 ${protoMeta.scheme}:// 回调，确认后切换版本或更新便携副本都会自动跟随，无需卸载微软商店版`;

  const notice = (
    <aside
      className={inline ? "claude-track-inline" : "claude-track-floating"}
      aria-label={
        mac ? name + " 安装位置与确认" : scan.os === "linux" ? name + " 安装位置" :
          hasMultipleChannels ? `${name} 版本选择与登录回调设置` : `${protoMeta.scheme} 协议回调设置`
      }
      role="region"
    >
      {hasMultipleChannels && (
        <div
          className="segmented-well claude-track-pills"
          role="group"
          aria-label={`选择 ${name} 版本`}
          title="打开应用、汉化、检查更新和应用内插件跟随当前版本。共享配置会单独提示。"
        >
          {options.map((opt) => {
            const track = toChannelTrack(opt.track, opt.installKind);
            const version = releaseFor(opt.track, opt.appVersion);
            const versionText = version ? ` v${version}` : " · 版本待核实";
            const safeRoot = privacyMode || !opt.installRoot ? "" : cleanDisplayPath(opt.installRoot);
            const label = opt.label;
            const pillTitle = `${label}${versionText}${safeRoot ? " · " + safeRoot : ""}`;
            return (
              <BusyButton
                key={opt.track}
                busyKey={`${client}:TrackProtocol`}
                className={`seg-tab claude-track-pill${opt.active ? " active" : ""}`}
                aria-pressed={opt.active}
                disabled={disabled || (!mac && opt.active) || !track ||
                  ((client !== "claude" || mac) && !actions.handleSyncClientProtocol)}
                title={pillTitle}
                onAction={() => switchTrack(track)}
              >
                {label}{showVersions && versionText}
              </BusyButton>
            );
          })}
        </div>
      )}

      {!inline && hasMultipleChannels && showProtocolAction && (
        <span className="claude-track-sep" aria-hidden="true" />
      )}

      {activeMacCopy && (
        <BusyButton busyKey={client + ":TrackProtocol"} className="btn btn-sm"
          title={"核对并登记" + activeMacCopy.label + "中的应用包和版本"}
          disabled={disabled || !actions.handleConfirmMacosInstallation}
          onAction={async () => { await actions.handleConfirmMacosInstallation?.(client, activeMacCopy.track); }}>
          确认安装
        </BusyButton>
      )}

      {showProtocolAction && (
        <div className="claude-track-actions">
          <BusyButton
            busyKey={`${client}:TrackProtocol`}
            className="claude-track-proto-btn"
            disabled={disabled}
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
  );

  if (inline) return notice;
  return (
    <div className="claude-track-floating-anchor">
      <div className="claude-track-floating-track">{notice}</div>
    </div>
  );
}
