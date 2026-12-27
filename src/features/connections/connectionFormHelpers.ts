import { slotNames } from "./ConnectionPreviewDetails";
import { CONNECTION_CLIENT_NAMES, toDesktopProcessTarget } from "./clientIdentity";
import type { ConnectionNotice } from "./PendingImportBanner";
import { isLocalGateway, routeOrigin, unsafePublicField } from "./routeValidation";
import { operationError } from "./operationError";
import {
  checkAppProcesses,
  discardConnectionPreview,
  getConnectionStatus,
  listConnectionProfiles,
} from "../../shared/ipc";
import {
  parseCodexContextWindow,
  type Client,
  type Flavor,
  type RouteFields,
  type Selection,
} from "./ProviderFields";
import type { RunningProcessPrompt } from "../localization/RunningProcessDialog";

export type ConnectionStatus = Awaited<ReturnType<typeof getConnectionStatus>>;
export type SavedConnectionProfile = Awaited<ReturnType<typeof listConnectionProfiles>>[number];
export type ConnectionPreset = Flavor["presets"][number];

export function releaseTicket(ticket: string | null) {
  if (ticket) void discardConnectionPreview(ticket).catch(() => {});
}

export async function runningClient(client: Client): Promise<RunningProcessPrompt | null> {
  const target = toDesktopProcessTarget(client);
  if (!target) return null;
  const report = await checkAppProcesses(target);
  if (!report || (report.blocking && !report.runningProcesses?.length)) {
    throw new Error("无法确认客户端进程状态");
  }
  const running = report.runningProcesses ?? [];
  const processes = running.filter(
    (name) => target !== "claude" || name.toLowerCase() !== "cowork-svc.exe",
  );
  if (!processes.length && (!report.blocking || running.length)) return null;
  return {
    client: target,
    clientName: CONNECTION_CLIENT_NAMES[client],
    installRoot: null,
    processes,
    closing: false,
  };
}

export function companionPayload(payload: Selection): Selection {
  if (payload.kind !== "provider" || !payload.profileId) return payload;
  const { profileId: _, ...copy } = payload;
  return copy;
}

export type ProviderSelectionBuildResult =
  | { kind: "ok"; payload: Selection }
  | { kind: "empty" }
  | { kind: "unsafe" };

export function buildProviderSelection(params: {
  client: Client;
  flavor: Flavor | null;
  preset: ConnectionPreset | undefined;
  activeRoute: RouteFields;
  key: string;
  reuseKey: boolean;
  selected: SavedConnectionProfile | undefined;
  profileName: string;
}): ProviderSelectionBuildResult {
  const { client, flavor, preset, activeRoute, key, reuseKey, selected, profileName } = params;
  if (!flavor || (!preset && !flavor.allowCustomEndpoints)) return { kind: "empty" };
  const effectiveBaseUrl = (preset ? preset.baseUrl : activeRoute.baseUrl)
    .trim().replace(/^https?:/i, (scheme) => scheme.toLowerCase());
  const effectiveModel = activeRoute.model.trim();
  const contextWindow =
    client === "codex" ? parseCodexContextWindow(activeRoute.contextWindow) : null;
  if (
    !effectiveBaseUrl ||
    !effectiveModel ||
    contextWindow === "invalid" ||
    (!key.trim() && !reuseKey)
  ) {
    return { kind: "empty" };
  }
  const publicValues: Record<
    "baseUrl" | "model" | "sonnetModel" | "opusModel" | "haikuModel" | "subagentModel",
    string
  > = {
    baseUrl: effectiveBaseUrl,
    model: activeRoute.model,
    sonnetModel: activeRoute.sonnetModel,
    opusModel: activeRoute.opusModel,
    haikuModel: activeRoute.haikuModel,
    subagentModel: activeRoute.subagentModel,
  };
  if (
    !routeOrigin(effectiveBaseUrl) ||
    (isLocalGateway(effectiveBaseUrl) && (!flavor.allowCustomEndpoints || Boolean(preset))) ||
    unsafePublicField("model", profileName, key) ||
    unsafePublicField("contextWindow", activeRoute.contextWindow, key) ||
    (["baseUrl", "model", "sonnetModel", "opusModel", "haikuModel", "subagentModel"] as const).some(
      (field) => unsafePublicField(field, publicValues[field] || "", key),
    )
  ) {
    return { kind: "unsafe" };
  }
  const wireProtocol =
    client === "antigravity"
      ? preset
        ? (preset.wireProtocol ?? activeRoute.wireProtocol)
        : activeRoute.wireProtocol
      : undefined;
  return {
    kind: "ok",
    payload: {
      kind: "provider",
      baseUrl: effectiveBaseUrl,
      model: effectiveModel,
      apiKey: key,
      ...(selected && { profileId: selected.id }),
      ...(profileName.trim() && { profileName: profileName.trim() }),
      sonnetModel: activeRoute.sonnetModel.trim() || undefined,
      opusModel: activeRoute.opusModel.trim() || undefined,
      haikuModel: activeRoute.haikuModel.trim() || undefined,
      subagentModel: activeRoute.subagentModel.trim() || undefined,
      ...(wireProtocol ? { wireProtocol } : {}),
      ...(contextWindow !== null ? { contextWindow } : {}),
    },
  };
}

export function hasUnsavedProfileChanges(params: {
  selected: SavedConnectionProfile | undefined;
  hasKey: boolean;
  reuseKey: boolean;
  profileName: string;
  activeRoute: RouteFields;
  preset: ConnectionPreset | undefined;
  client: Client;
}): boolean {
  const { selected, hasKey, reuseKey, profileName, activeRoute, preset, client } = params;
  const saved = selected?.profile;
  return (
    !saved ||
    hasKey ||
    !reuseKey ||
    (preset?.baseUrl ?? activeRoute.baseUrl).trim() !== saved.base_url ||
    (profileName.trim() !== "" && profileName.trim() !== selected.name) ||
    activeRoute.model.trim() !== saved.model ||
    (client === "antigravity" &&
      (preset?.wireProtocol ?? activeRoute.wireProtocol) !== (saved.wire_protocol ?? "openai")) ||
    (client === "codex" &&
      parseCodexContextWindow(activeRoute.contextWindow) !== (saved.context_window ?? null)) ||
    activeRoute.sonnetModel.trim() !== (saved.sonnet_model ?? "") ||
    activeRoute.opusModel.trim() !== (saved.opus_model ?? "") ||
    activeRoute.haikuModel.trim() !== (saved.haiku_model ?? "") ||
    activeRoute.subagentModel.trim() !== (saved.subagent_model ?? "")
  );
}

export function getPreviewDisabledHint(params: {
  pendingImportKind: string | null;
  activeFormMode: "provider" | "savedProvider" | null;
  canUseNew: boolean;
  hasEffectiveBaseUrl: boolean;
  hasEffectiveModel: boolean;
  validContextWindow?: boolean;
  hasKey: boolean;
  reuseKey: boolean;
  selected: SavedConnectionProfile | undefined;
  syncEnabled: boolean;
}): string | null {
  const {
    pendingImportKind,
    activeFormMode,
    canUseNew,
    hasEffectiveBaseUrl,
    hasEffectiveModel,
    validContextWindow = true,
    hasKey,
    reuseKey,
    selected,
    syncEnabled,
  } = params;
  if (pendingImportKind) {
    return pendingImportKind === "provider" && !hasKey ? "请输入 API 密钥后预览变更" : null;
  }
  if (activeFormMode !== "provider" || !canUseNew) return null;
  if (!hasEffectiveBaseUrl && !hasEffectiveModel && !hasKey) {
    return "请填写接口地址、默认模型与 API 密钥";
  }
  if (!hasEffectiveBaseUrl) return "请填写有效的接口地址";
  if (!hasEffectiveModel) return "请填写默认模型";
  if (!validContextWindow) {
    return "上下文窗口请填写 4096 – 10000000 之间的整数，或选「保持默认」";
  }
  if (!hasKey && !reuseKey) {
    return selected && syncEnabled ? "同步到其他客户端需重新输入 API 密钥" : "请输入 API 密钥";
  }
  return null;
}

export function getSwitchBlockReason(params: {
  activeFormMode: "provider" | "savedProvider" | null;
  canPreview: boolean;
  gatewayActive: boolean;
  hasStagedProvider: boolean;
  selected: SavedConnectionProfile | undefined;
  privacyMode: boolean;
  isSelectedPending: boolean;
  unsavedChanges: boolean;
  previewDisabledHint: string | null;
}): string | null {
  const {
    activeFormMode,
    canPreview,
    gatewayActive,
    hasStagedProvider,
    selected,
    privacyMode,
    isSelectedPending,
    unsavedChanges,
    previewDisabledHint,
  } = params;
  // Only editions without an editable form can switch via an implicit saved route.
  // An incomplete "新建" form must never resolve to a different, staged profile.
  if (activeFormMode !== "provider") {
    return canPreview && (!gatewayActive || hasStagedProvider) ? null : "没有可应用的网关配置";
  }
  if (selected && privacyMode && (isSelectedPending || unsavedChanges)) {
    return "请关闭隐私模式后再应用配置";
  }
  if (gatewayActive && selected?.isActive && !unsavedChanges) return "当前配置已生效";
  return canPreview ? null : (previewDisabledHint ?? "请先选择或填写完整配置");
}

export function getConnectionStatusBadge(
  status: ConnectionStatus | null,
  pending: boolean,
  statusError: boolean,
): { pillClass: string; label: string; title: string | undefined } {
  const pillClass = pending
    ? "status-warn"
    : statusError
      ? "status-danger"
      : status?.slot === "Official"
        ? "status-ok"
        : status?.slot === "Provider"
          ? "status-accent"
          : "status-missing";
  const label = pending
    ? "上次切换待恢复"
    : statusError
      ? "状态读取失败"
      : status?.slot === "Official"
        ? "原有配置"
        : status?.slot === "Provider"
          ? "网关配置"
          : status
            ? "外部配置未识别"
            : "检测中…";
  const title =
    status?.slot === "Official" && !pending && !statusError
      ? "当前使用客户端原有配置，登录状态以客户端为准"
      : undefined;
  return { pillClass, label, title };
}

export function formatSaveNotice(params: {
  client: Client;
  updated: SavedConnectionProfile | undefined;
  verifiedLatencyMs?: number | null;
  pluginSuffix: string;
  companionSaved: Client | null;
  companionFailure: string | null;
  companionClient: Client | null;
  companionPreviewWarning?: string | null;
  syncTarget?: Client;
}): ConnectionNotice {
  const {
    client,
    updated,
    verifiedLatencyMs,
    pluginSuffix,
    companionSaved,
    companionFailure,
    companionClient,
    companionPreviewWarning,
    syncTarget,
  } = params;
  const verifiedPrefix =
    verifiedLatencyMs != null ? `密钥验证通过（${verifiedLatencyMs} ms），` : "";
  const switchHint = updated?.isActive
    ? "。"
    : updated
      ? "。当前线路未变，点击「应用配置」后生效。"
      : "。当前线路未变，请从列表中选择已保存的配置，再点击「应用配置」。";
  if (companionSaved) {
    return {
      text: `${verifiedPrefix}已保存 ${CONNECTION_CLIENT_NAMES[client]}与 ${CONNECTION_CLIENT_NAMES[companionSaved]} 的网关配置到系统凭据库${pluginSuffix}${switchHint}`,
    };
  }
  if (companionFailure && companionClient) {
    return {
      text: `${verifiedPrefix}已保存 ${CONNECTION_CLIENT_NAMES[client]} 网关配置到系统凭据库${pluginSuffix}，但 ${CONNECTION_CLIENT_NAMES[companionClient]} 保存失败：${companionFailure}`,
      error: true,
    };
  }
  if (companionPreviewWarning && syncTarget) {
    return {
      text: `${verifiedPrefix}已保存 ${CONNECTION_CLIENT_NAMES[client]} 网关配置到系统凭据库${pluginSuffix}，但 ${CONNECTION_CLIENT_NAMES[syncTarget]} 预检未通过（${companionPreviewWarning}）。`,
      error: true,
    };
  }
  return {
    text: `${verifiedPrefix}已保存网关配置到系统凭据库${pluginSuffix}${switchHint}`,
  };
}

export function formatApplyNotice(params: {
  client: Client;
  kind: "confirm" | "recover";
  slot: "Official" | "Provider";
  pendingImport: boolean;
  savedAndApplied: boolean;
  verifiedLatencyMs?: number | null;
  pluginSuffix: string;
  companionApplied: Client | null;
  companionFailure: string | null;
  companionClient: Client | null;
  companionPreviewWarning?: string | null;
  syncTarget?: Client;
}): ConnectionNotice {
  const {
    client,
    kind,
    slot,
    pendingImport,
    savedAndApplied,
    verifiedLatencyMs,
    pluginSuffix,
    companionApplied,
    companionFailure,
    companionClient,
    companionPreviewWarning,
    syncTarget,
  } = params;
  const appliedText = savedAndApplied ? "已保存并应用网关配置" : "已应用网关配置";
  const verifiedPrefix =
    verifiedLatencyMs != null ? `密钥验证通过（${verifiedLatencyMs} ms），` : "";
  if (companionApplied) {
    return {
      text: `${verifiedPrefix}${CONNECTION_CLIENT_NAMES[client]} 和 ${CONNECTION_CLIENT_NAMES[companionApplied]} ${appliedText}${pluginSuffix}。`,
    };
  }
  if (companionFailure && companionClient) {
    return {
      text: `${verifiedPrefix}${CONNECTION_CLIENT_NAMES[client]} ${appliedText}${pluginSuffix}，但 ${CONNECTION_CLIENT_NAMES[companionClient]} 同步失败。${companionFailure} 可在「${CONNECTION_CLIENT_NAMES[companionClient]}」标签单独重试。`,
      error: true,
    };
  }
  if (companionPreviewWarning && syncTarget) {
    return {
      text: `${verifiedPrefix}${CONNECTION_CLIENT_NAMES[client]} ${appliedText}${pluginSuffix}，但 ${CONNECTION_CLIENT_NAMES[syncTarget]} 预检未通过（${companionPreviewWarning}），可在「${CONNECTION_CLIENT_NAMES[syncTarget]}」标签单独处理。`,
      error: true,
    };
  }
  return {
    text:
      slot === "Official" && !pendingImport
        ? kind === "recover"
          ? "恢复完成，当前使用原有配置。"
          : "已还原连接配置。"
        : kind === "recover"
          ? `恢复完成，当前槽位为${slotNames[slot]}。`
          : pendingImport
            ? `${verifiedPrefix}已切换至${slotNames[slot]}${pluginSuffix}。`
            : `${verifiedPrefix}${appliedText}${pluginSuffix}。`,
  };
}

export function runWithCompanionHelper<T extends { confirmation: string }, S>(params: {
  client: Client;
  companion: Client | null;
  payload: Selection;
  runFor: (target: Client, payload: Selection) => Promise<T>;
  mapSynced: (companion: Client, value: T) => S;
}): Promise<{ primary: T; synced?: S; syncWarning?: string }> {
  const { client, companion, payload, runFor, mapSynced } = params;
  if (!companion) {
    return runFor(client, payload).then((primary) => ({ primary }));
  }
  return Promise.allSettled([
    runFor(client, payload),
    runFor(companion, companionPayload(payload)),
  ]).then(([primaryRes, companionRes]) => {
    if (primaryRes.status === "rejected") {
      if (companionRes.status === "fulfilled") {
        releaseTicket(companionRes.value.confirmation);
      }
      throw primaryRes.reason;
    }
    if (companionRes.status === "fulfilled") {
      return {
        primary: primaryRes.value,
        synced: mapSynced(companion, companionRes.value),
      };
    }
    return {
      primary: primaryRes.value,
      syncWarning: operationError(companionRes.reason),
    };
  });
}
