import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ConnectionPreviewBundle } from "./ConnectionPreviewBox";
import type { ConnectionVerifyWarning } from "./ConnectionVerifyDialog";
import { useAutoInstallPlugin, type ConfigPluginOption } from "./configPlugin";
import {
  CONNECTION_CLIENT_NAMES,
  CONNECTION_REFRESH_EVENT,
  toDesktopProcessTarget,
  toPortalClient,
} from "./clientIdentity";
import type { ConnectionNotice, SwitchImport } from "./PendingImportBanner";
import {
  balanceOrigin, isLocalGateway, loopbackDraft, publicFieldContainsKey, routeOrigin,
  sameRoute, sameRouteOrigin, unsafePublicField,
} from "./routeValidation";
import { watchBalanceVisibility } from "./balanceVisibility";
import { errorCodeOf, operationError } from "./operationError";
import {
  buildProviderSelection,
  formatApplyNotice,
  formatSaveNotice,
  getConnectionStatusBadge,
  getPreviewDisabledHint,
  getSwitchBlockReason,
  hasUnsavedProfileChanges,
  releaseTicket,
  runningClient,
  runWithCompanionHelper,
  type ConnectionStatus,
  type SavedConnectionProfile,
} from "./connectionFormHelpers";
import { useConnectionProcessGuard } from "./useConnectionProcessGuard";
import { useTransientSecretInput } from "./useTransientSecretInput";
import type { StepMoreMenuItem } from "../../ui/StepMoreMenu";
import { useBusyAction } from "../../shared/BusyButton";
import {
  confirmConnectionSwitch,
  deleteConnectionProfile,
  getConnectionStatus,
  listConnectionProfiles,
  previewConnectionImport,
  previewConnectionSwitch,
  recoverConnectionSwitch,
  saveConnectionProvider,
  stageConnectionProvider,
  verifyConnectionPreview,
  type ProviderProfile,
} from "../../shared/ipc";
import {
  blankRoute,
  parseCodexContextWindow,
  presetsForClient,
  routeFromPreset,
  type Client,
  type Flavor,
  type RouteFields,
  type Selection,
} from "./ProviderFields";
import { clientPortalForBuild } from "../../shared/buildFlavor";

const switchCompleted = "cca:connection-switch-completed";
const refreshRequested = CONNECTION_REFRESH_EVENT;

export type ConnectionPanelPhase =
  | "preview"
  | "verify"
  | "save"
  | "confirm"
  | "restore"
  | "recover"
  | null;

export interface UseConnectionPanelOptions {
  installationKey?: string;
  client: Client;
  deferredBalanceIds: ReadonlySet<string>;
  syncTarget?: Client;
  plugin: ConfigPluginOption | null;
  flavor: Flavor | null;
  privacyMode: boolean;
  onApplied?: () => void;
  onNotify?: (notice: { text: string; error?: boolean; client: Client }) => void;
  pendingImport: SwitchImport | null;
  finishImport: (result?: ConnectionNotice | null) => void;
  onBeginImportConfirm?: (id: string) => void;
  initialNotice: ConnectionNotice | null;
}

export function useConnectionPanel({
  installationKey,
  client,
  deferredBalanceIds,
  syncTarget,
  plugin,
  flavor,
  privacyMode,
  onApplied,
  onNotify,
  pendingImport,
  finishImport,
  onBeginImportConfirm,
  initialNotice,
}: UseConnectionPanelOptions) {
  const [status, setStatus] = useState<ConnectionStatus | null>(null);
  const [statusError, setStatusError] = useState(false);
  const [profiles, setProfiles] = useState<SavedConnectionProfile[]>([]);
  const [profilesReady, setProfilesReady] = useState(false);
  const [balanceVisible, setBalanceVisible] = useState(false);
  const [balanceMasked, setBalanceMasked] = useState(false);
  const balanceClient = toPortalClient(client);
  const portal = clientPortalForBuild(flavor);
  const balanceSupported = Boolean(
    balanceClient && portal?.balanceEnabled && portal.clients[balanceClient],
  );
  const monitorBalance = balanceSupported && !privacyMode && !pendingImport;
  const resumeNeedsProfiles = useRef(false);
  const [profileId, setProfileId] = useState("");
  const [candidates, setCandidates] = useState<ProviderProfile[]>([]);
  const [candidate, setCandidate] = useState<ProviderProfile | null>(null);
  const [lastSavedId, setLastSavedId] = useState<string | null>(null);
  const [profileName, setProfileName] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const deleteOwner = useRef<symbol | null>(null);
  const selected = profiles.find((entry) => entry.id === profileId);
  const toolbarRef = useRef<HTMLDivElement>(null);
  const onNotifyRef = useRef(onNotify);
  onNotifyRef.current = onNotify;
  const finishImportRef = useRef(finishImport);
  finishImportRef.current = finishImport;
  const [notice, setNotice] = useState<ConnectionNotice | null>(initialNotice);

  const emitNotice = useCallback(
    (next: ConnectionNotice | null) => {
      const notify = onNotifyRef.current;
      if (notify) {
        if (next) {
          notify({ text: next.text, error: next.error, client });
        }
        setNotice(null);
      } else {
        setNotice(next);
      }
    },
    [client],
  );

  const libraryRead = useRef(0);
  const readingLibrary = useRef<number | null>(null);
  const visibleBalance = useRef<SavedConnectionProfile | null>(null);
  const refreshProfiles = useCallback(async (poll = false) => {
    const version = ++libraryRead.current;
    readingLibrary.current = version;
    try {
      const entries = await listConnectionProfiles(client);
      if (version === libraryRead.current) {
        // A masked hint can stay unchanged across credential rotations. A timer
        // may retire a stale amount, but only the user can request its successor.
        const owner = visibleBalance.current;
        if (poll && owner && !entries?.some(row =>
          row.id === owner.id &&
          row.verificationRevision === owner.verificationRevision &&
          row.keyHint === owner.keyHint &&
          row.profile.base_url === owner.profile.base_url &&
          row.isActive === owner.isActive &&
          row.hasPendingChanges === owner.hasPendingChanges
        )) setBalanceMasked(true);
        setProfiles(entries ?? []);
        setProfilesReady(true);
        return entries;
      }
    } catch {
      if (version === libraryRead.current) {
        setProfilesReady(false);
        setProfiles((previous) =>
          previous.map((item) => ({ ...item, isActive: false, hasPendingChanges: false })),
        );
        emitNotice({ text: "无法读取已保存的配置，请检查系统凭据库。", error: true });
      }
    } finally {
      if (readingLibrary.current === version) readingLibrary.current = null;
    }
  }, [client, emitNotice]);

  const [chosenPreset, setChosenPreset] = useState<string | null>(null);
  const [route, setRoute] = useState<RouteFields>(blankRoute);
  const [routeSourcePreset, setRouteSourcePreset] = useState<string | null>(null);
  const [syncEnabled, setSyncEnabled] = useState(Boolean(syncTarget));
  useEffect(() => {
    setSyncEnabled(Boolean(syncTarget));
  }, [syncTarget]);

  const [installPlugin, setInstallPlugin] = useAutoInstallPlugin(client);
  const [pluginProgress, setPluginProgress] = useState<string | null>(null);
  const canInstallPlugin =
    plugin?.supported && plugin.status !== "blocked" && plugin.status !== "unsupported";
  const pluginHint = plugin?.unsupportedReason ?? "此版本暂不支持安装或更新配置插件";
  const pluginAction = useBusyAction(plugin?.busyKey ?? "plugin-unavailable");
  const { inputRef: password, bindInput: bindPassword, clearInput: clearPassword } = useTransientSecretInput();
  const [hasKey, setHasKey] = useState(false);
  const [preview, setPreview] = useState<(ConnectionPreviewBundle & { processReview?: string }) | null>(null);
  const sessionPreview = useRef<ConnectionPreviewBundle | null>(null);
  const ticket = useRef<string | null>(null);
  const syncTicket = useRef<{ client: Client; confirmation: string } | null>(null);
  const generation = useRef(0);
  const readId = useRef(0);
  const writeInFlight = useRef(false);
  const retrySavedSwitch = useRef(false);
  const importStage = useRef<"new" | "previewRequested" | "confirming">("new");
  const lastStatus = useRef<ConnectionStatus | null>(null);
  const pendingStatus = useRef<number | null>(null);
  const [phase, setPhase] = useState<ConnectionPanelPhase>(null);
  const [verifyWarning, setVerifyWarning] = useState<(ConnectionVerifyWarning & { processReview?: string }) | null>(null);

  const {
    exitPrompt,
    guardSwitch: guardSwitchRaw,
    reviewCurrent,
    retireProcessPrompt,
    closeAndContinue,
    showProcessRunningPrompt,
    dismissExitPrompt,
  } = useConnectionProcessGuard({
    client,
    generation,
    writeInFlight,
    emitNotice,
  });

  const actionLabel = pendingImport
    ? "切换线路"
    : preview?.primary.to === "Official"
      ? "还原连接配置"
      : "应用配置";
  const guardSwitch = (retry: (processReview?: string) => Promise<void>, label = actionLabel) =>
    guardSwitchRaw(retry, label);

  const writing =
    phase === "save" || phase === "confirm" || phase === "restore" || phase === "recover";
  const mutating = pluginAction.pending || Boolean(exitPrompt) || deleting || writing;
  const presets = presetsForClient(flavor, client);
  const canUseNew = Boolean(flavor && (flavor.allowCustomEndpoints || presets.length > 0));
  const validChosen =
    chosenPreset !== null &&
    (chosenPreset === ""
      ? Boolean(flavor?.allowCustomEndpoints)
      : presets.some((p) => p.id === chosenPreset));
  const defaultPresetForClient =
    flavor?.defaultPresetId && presets.some((p) => p.id === flavor.defaultPresetId)
      ? flavor.defaultPresetId
      : !flavor?.allowCustomEndpoints || flavor?.defaultPresetId
        ? (presets[0]?.id ?? "")
        : "";
  const presetId = validChosen ? chosenPreset! : defaultPresetForClient;
  const preset = presets.find((p) => p.id === presetId);
  const activeRoute = preset && routeSourcePreset !== preset.id ? routeFromPreset(preset) : route;
  const pending = status?.recoveryPending === true;
  const savedPortal =
    pendingImport?.kind === "savedProvider" && pendingImport.previewOnOpen === true;
  const busyKey = `ConnectionSwitch:${client}`;
  const switchAction = useBusyAction(busyKey);

  const enteringLocalAddress = useRef(false);
  const clearKey = useCallback(() => {
    enteringLocalAddress.current = false;
    clearPassword();
    setHasKey(false);
  }, [clearPassword]);

  const invalidate = useCallback(() => {
    generation.current += 1;
    retireProcessPrompt();
    sessionPreview.current = null;
    releaseTicket(ticket.current);
    ticket.current = null;
    if (syncTicket.current) {
      releaseTicket(syncTicket.current.confirmation);
      syncTicket.current = null;
    }
    setPreview(null);
    setVerifyWarning(null);
    setPhase((p) => (p === "preview" || p === "verify" ? null : p));
  }, [retireProcessPrompt]);

  const readStatus = useCallback(
    async (source?: Event | "poll") => {
      if (writeInFlight.current || (source === "poll" && pendingStatus.current !== null)) return;
      const id = ++readId.current;
      pendingStatus.current = id;
      try {
        const result = await getConnectionStatus(client);
        if (id !== readId.current) return;
        const prior = lastStatus.current;
        const routeChanged = prior && (
          result.slot !== prior.slot ||
          result.hasSavedProvider !== prior.hasSavedProvider ||
          (result.savedProfileId != null && result.savedProfileId !== prior.savedProfileId) ||
          (result.savedKeyHint != null && result.savedKeyHint !== prior.savedKeyHint)
        );
        const recoveryChanged =
          result.recoveryPending !== (prior?.recoveryPending ?? false) ||
          (result.recoveryPending && prior?.canReturnOfficial === true && !result.canReturnOfficial);
        if (recoveryChanged || routeChanged) {
          invalidate();
          clearKey();
          setLastSavedId(null);
          if (pendingImport && importStage.current === "previewRequested") {
            finishImportRef.current({
              text: "客户端状态已变化，原预览已失效。请重新打开链接查看最新变更。",
            });
            return;
          }
        }
        lastStatus.current = result;
        setStatus(result);
        setStatusError(false);
        const refreshLibrary =
          source !== "poll" ||
          resumeNeedsProfiles.current ||
          !prior ||
          (visibleBalance.current !== null && readingLibrary.current === null) ||
          recoveryChanged ||
          routeChanged ||
          prior.activeModel !== result.activeModel;
        if (refreshLibrary && !pendingImport && !result.recoveryPending) {
          resumeNeedsProfiles.current = false;
          void refreshProfiles(source === "poll");
        }
      } catch {
        if (id !== readId.current) return;
        setStatusError(true);
        if (savedPortal && importStage.current === "previewRequested") {
          invalidate();
          finishImportRef.current({
            text: "无法核对已保存的线路。请重新打开入口查看最新变更。",
            error: true,
          });
        }
      } finally {
        if (pendingStatus.current === id) pendingStatus.current = null;
      }
    },
    [client, clearKey, invalidate, pendingImport, savedPortal, refreshProfiles],
  );

  // A write can finish after a switch away and back to the same root.
  // Refresh through the current panel only, never an unmounted callback.
  const activePanel = useRef<{ read: () => Promise<void>; importId?: string } | null>(null);
  useLayoutEffect(() => {
    activePanel.current = { read: readStatus, importId: pendingImport?.id };
    return () => { activePanel.current = null; };
  }, [readStatus, pendingImport?.id]);

  const lastInstallation = useRef(installationKey);
  useLayoutEffect(() => {
    if (lastInstallation.current === installationKey) return;
    lastInstallation.current = installationKey;
    // Keep an unsaved form draft, but never carry an old ticket, password
    // reference or active status into a different configuration directory.
    invalidate();
    clearKey();
    deleteOwner.current = null;
    setDeleting(false);
    setConfirmDelete(false);
    readId.current++;
    libraryRead.current++;
    lastStatus.current = null;
    retrySavedSwitch.current = false;
    setStatus(null);
    setProfiles([]);
    setProfilesReady(false);
    setProfileId("");
    setLastSavedId(null);
    setPluginProgress(null);
    setNotice(null);
    if (pendingImport && importStage.current === "previewRequested") {
      finishImportRef.current({ text: "已切换安装版本，请重新打开链接预览配置。" });
    }
  }, [installationKey, invalidate, clearKey, pendingImport]);

  useEffect(() => {
    void readStatus();
    const onCompletion = (event: Event) => {
      if ((event as CustomEvent<Client>).detail === client) void readStatus();
    };
    window.addEventListener(switchCompleted, onCompletion);
    window.addEventListener(refreshRequested, readStatus);
    return () => {
      window.removeEventListener(switchCompleted, onCompletion);
      window.removeEventListener(refreshRequested, readStatus);
      generation.current += 1;
      readId.current += 1;
      libraryRead.current += 1;
      releaseTicket(ticket.current);
      ticket.current = null;
      if (syncTicket.current) {
        releaseTicket(syncTicket.current.confirmation);
        syncTicket.current = null;
      }
    };
  }, [client, readStatus, installationKey]);

  useEffect(() => {
    if (!monitorBalance) {
      setBalanceVisible(false);
      window.addEventListener("focus", readStatus);
      return () => window.removeEventListener("focus", readStatus);
    }
    let resuming = false;
    return watchBalanceVisibility(toolbarRef.current, (visible) => {
      if (visible && resuming && !writeInFlight.current) {
        // Another client may have switched routes. Wait for fresh saved profiles
        // before mounting the amount, without racing the credential store.
        libraryRead.current++;
        resumeNeedsProfiles.current = true;
        setProfilesReady(false);
        void readStatus();
      }
      resuming = !visible;
      // Unmount the amount, its accessible status and its title together.
      setBalanceVisible(visible);
    });
  }, [monitorBalance, readStatus]);

  function edit(clearCredential = false) {
    invalidate();
    setConfirmDelete(false);
    emitNotice(null);
    if (clearCredential) clearKey();
  }

  // A desktop plugin can change the route while the workbench stays in
  // view. Focus/explicit refresh still work even when the timer is suspended.
  useEffect(() => {
    if (client === "claude-code" || pendingImport || phase || preview || verifyWarning || mutating)
      return;
    const timer = window.setInterval(() => {
      if (document.hidden || document.visibilityState === "hidden" ||
        !toolbarRef.current?.isConnected || toolbarRef.current.closest("[hidden]")) return;
      void readStatus("poll");
    }, 5000);
    return () => window.clearInterval(timer);
  }, [client, pendingImport, phase, preview, verifyWarning, mutating, readStatus]);

  function loadProfile(
    entry: SavedConnectionProfile | undefined,
    draft: ProviderProfile | null = null,
  ) {
    setCandidate(draft);
    setProfileId(entry?.id ?? "");
    setProfileName(entry?.name ?? "");
    setSyncEnabled(Boolean(syncTarget && !entry && !draft));
    const p = draft ?? entry?.profile;
    const match = presets.find(
      (item) =>
        item.baseUrl === p?.base_url &&
        (item.wireProtocol ?? "openai") === (p?.wire_protocol ?? "openai"),
    );
    setChosenPreset(p ? (match?.id ?? "") : null);
    setRouteSourcePreset(match?.id ?? null);
    setRoute(
      p
        ? {
            baseUrl: p.base_url,
            model: p.model,
            wireProtocol: p.wire_protocol === "genai" ? "genai" : "openai",
            contextWindow: p.context_window != null ? String(p.context_window) : "",
            sonnetModel: p.sonnet_model ?? "",
            opusModel: p.opus_model ?? "",
            haikuModel: p.haiku_model ?? "",
            subagentModel: p.subagent_model ?? "",
          }
        : blankRoute,
    );
  }

  function chooseProfile(id: string) {
    edit(true);
    if (id.startsWith("draft:")) {
      const draft = candidates[Number(id.slice(6))];
      if (draft) loadProfile(undefined, draft);
      return;
    }
    loadProfile(profiles.find((item) => item.id === id));
  }

  async function syncProfiles(found: ProviderProfile[], importedIds: string[], partial: boolean) {
    if (!found.length && !importedIds.length) return;
    const version = generation.current;
    const saved = await refreshProfiles();
    if (generation.current !== version || !saved) return;
    // Never guess between multiple accounts on the same endpoint. A new import
    // carries an exact vault ID, while public discoveries must match every field.
    const imported = saved.filter((entry) => importedIds.includes(entry.id));
    const matches = new Set(imported);
    const drafts = found.filter((foundRoute) => {
      const exact = saved.filter((entry) => sameRoute(entry.profile, foundRoute));
      if (exact.length === 1) matches.add(exact[0]);
      return !exact.length || (exact.length > 1 && !exact.some((entry) => matches.has(entry)));
    });
    if (!matches.size && !drafts.length) {
      emitNotice({ text: "配置已导入，请刷新列表后查看。", error: true });
      return;
    }
    edit(true);
    setCandidates(drafts);
    const first = matches.values().next().value;
    if (first) loadProfile(first);
    else loadProfile(undefined, drafts[0]);
    const summary = [
      matches.size && `${matches.size} 条配置已有密钥`,
      drafts.length && `${drafts.length} 条待补密钥`,
    ]
      .filter(Boolean)
      .join("，");
    emitNotice({
      text: `已同步，${summary}。${partial ? "部分配置未能读取或保存，请检查来源后重试。" : ""}`,
      error: partial,
    });
  }

  async function removeProfile() {
    if (!selected || deleting || deleteOwner.current) return;
    const owner = Symbol();
    deleteOwner.current = owner;
    const version = generation.current;
    setDeleting(true);
    try {
      await deleteConnectionProfile(client, selected.id);
      if (owner !== deleteOwner.current || version !== generation.current) return;
      ++libraryRead.current;
      setProfiles((entries) => entries.filter((item) => item.id !== selected.id));
      chooseProfile("");
      emitNotice({ text: "已从列表删除配置，当前线路保持不变。" });
    } catch {
      if (owner !== deleteOwner.current || version !== generation.current) return;
      emitNotice({ text: "删除配置失败，请重试。", error: true });
    } finally {
      if (deleteOwner.current === owner) {
        deleteOwner.current = null;
        setDeleting(false);
      }
    }
  }

  const reuseKey = Boolean(
    selected &&
      sameRouteOrigin(selected.profile.base_url, preset?.baseUrl ?? activeRoute.baseUrl) &&
      !(syncTarget && syncEnabled),
  );

  function changeRoute(field: keyof RouteFields, value: string) {
    if (field === "wireProtocol") {
      const nextProtocol = value === "genai" ? "genai" : "openai";
      if (!flavor?.allowCustomEndpoints && client === "antigravity") {
        const matching = presets.find((p) => (p.wireProtocol ?? "openai") === nextProtocol);
        if (matching) {
          edit(!sameRouteOrigin(matching.baseUrl, preset?.baseUrl ?? ""));
          setChosenPreset(matching.id);
          setRoute(routeFromPreset(matching));
          setRouteSourcePreset(matching.id);
          return;
        }
      }
      edit(false);
      setRoute({ ...activeRoute, wireProtocol: nextProtocol });
      setRouteSourcePreset(preset?.id ?? null);
      return;
    }
    const unsafe = unsafePublicField(field, value, password.current?.value || "");
    if (field === "baseUrl") {
      // A local placeholder entered before its first URL has no bound origin yet.
      // Never carry a saved key or an already bound credential across ports.
      const composing = enteringLocalAddress.current && value.startsWith(activeRoute.baseUrl) && loopbackDraft(value);
      enteringLocalAddress.current = composing && !value.slice(7).includes("/");
      edit(unsafe || (!composing && !sameRouteOrigin(activeRoute.baseUrl, value)));
    } else {
      edit();
    }
    setRoute({ ...activeRoute, [field]: unsafe ? "" : value });
    setRouteSourcePreset(preset?.id ?? null);
    if (unsafe) {
      emitNotice({ text: "接口地址与模型请填写公开配置，凭据仅填在 API 密钥栏。", error: true });
    }
  }

  function finishAddressDraft() {
    if (isLocalGateway(activeRoute.baseUrl)) enteringLocalAddress.current = false;
  }

  function changePreset(value: string) {
    const nextPreset = presets.find((p) => p.id === value);
    edit(true);
    setChosenPreset(value);
    if (nextPreset) {
      setRoute(routeFromPreset(nextPreset));
      setRouteSourcePreset(nextPreset.id);
    } else {
      setRoute(blankRoute);
      setRouteSourcePreset(null);
    }
  }

  function changeProfileName(name: string) {
    edit();
    if (unsafePublicField("model", name, password.current?.value ?? "")) {
      setProfileName("");
      emitNotice({ text: "配置名称不能包含密钥。", error: true });
    } else {
      setProfileName(name);
    }
  }

  function enteredKey() {
    edit();
    const key = password.current?.value.trim() ?? "";
    enteringLocalAddress.current = !activeRoute.baseUrl && (key === "local" || key === "localhost");
    if (
      key.length >= 8 &&
      (profileName.includes(key) || (Object.keys(activeRoute) as (keyof RouteFields)[]).some(
        (field) => publicFieldContainsKey(field, activeRoute[field], key),
      ))
    ) {
      clearKey();
      setProfileName("");
      setRoute(preset ? routeFromPreset(preset) : blankRoute);
      setRouteSourcePreset(preset?.id ?? null);
      emitNotice({ text: "已清空含密钥的线路输入，请分别填写公开配置与 API 密钥。", error: true });
      return;
    }
    setHasKey(Boolean(key));
  }

  function buildProviderPayload(): Selection | null {
    const key = password.current?.value ?? "";
    const built = buildProviderSelection({
      client,
      flavor,
      preset,
      activeRoute,
      key,
      reuseKey,
      selected,
      profileName,
    });
    if (built.kind === "empty") return null;
    clearKey();
    if (built.kind === "unsafe") {
      setProfileName("");
      setRoute(preset ? routeFromPreset(preset) : blankRoute);
      setRouteSourcePreset(preset?.id ?? null);
      emitNotice({ text: "请核对配置名称、接口地址与模型，并将凭据单独填写在 API 密钥栏。", error: true });
      return null;
    }
    return built.payload;
  }

  function runWithCompanion<T extends { confirmation: string }, S>(
    runFor: (target: Client, payload: Selection) => Promise<T>,
    mapSynced: (companion: Client, value: T) => S,
  ): Promise<{ primary: T; synced?: S; syncWarning?: string }> | undefined {
    const payload = buildProviderPayload();
    if (!payload) return;
    return runWithCompanionHelper({
      client,
      companion: syncTarget && syncEnabled ? syncTarget : null,
      payload,
      runFor,
      mapSynced,
    });
  }

  function sendStageProvider() {
    return runWithCompanion(stageConnectionProvider, (companion, value) => ({
      client: companion,
      confirmation: value.confirmation,
    }));
  }

  function sendPreview(target: Selection["kind"]): Promise<ConnectionPreviewBundle> | undefined {
    if (pendingImport) {
      if (pendingImport.kind !== "provider") {
        return previewConnectionImport(pendingImport.id).then((primary) => ({ primary }));
      }
      const key = password.current?.value ?? "";
      clearKey();
      if (key.trim()) {
        return previewConnectionImport(pendingImport.id, key).then((primary) => ({ primary }));
      }
      return;
    }
    if (target === "provider") {
      return runWithCompanion(previewConnectionSwitch, (companion, value) => ({
        client: companion,
        preview: value,
      }));
    }
    return previewConnectionSwitch(client, { kind: target }).then((primary) => ({ primary }));
  }

  const showPreview = useCallback(
    async (
      prepare: () => Promise<ConnectionPreviewBundle> | undefined,
      commitOfficial?: () => Promise<void>,
      processReview?: string,
    ) => {
      invalidate();
      emitNotice(null);
      const id = generation.current;
      setPhase("preview");
      try {
        const result = await prepare();
        if (!result) return;
        if (id !== generation.current) {
          releaseTicket(result.primary.confirmation);
          if (result.synced) releaseTicket(result.synced.preview.confirmation);
          return;
        }
        ticket.current = result.primary.confirmation;
        syncTicket.current = result.synced
          ? { client: result.synced.client, confirmation: result.synced.preview.confirmation }
          : null;
        if (
          commitOfficial &&
          result.primary.from === "Provider" &&
          result.primary.to === "Official" &&
          !result.primary.synchronizeHistory &&
          !result.primary.claudeSessions &&
          !result.synced &&
          !result.syncWarning
        ) {
          await commitOfficial();
        } else {
          setPreview({ ...result, processReview });
        }
      } catch (cause) {
        if (id !== generation.current) return;
        if (pendingImport?.kind === "official" && client === "claude-desktop") {
          // The request panel owns its preview error. A global notification outlives cancellation.
          setNotice({ text: operationError(cause, "claude-official-preview"), error: true });
        } else {
          emitNotice({ text: operationError(cause), error: true });
        }
        void readStatus();
      } finally {
        if (id === generation.current) setPhase(null);
      }
    },
    [invalidate, readStatus, emitNotice, pendingImport?.kind, client],
  );

  const activeFormMode: "provider" | "savedProvider" | null = canUseNew
    ? "provider"
    : status?.hasSavedProvider
      ? "savedProvider"
      : null;

  function requestPreview(target?: Selection["kind"], processReview?: string) {
    const resolvedTarget = target ?? activeFormMode ?? "official";
    if (pendingImport) importStage.current = "previewRequested";
    return showPreview(() => sendPreview(resolvedTarget), undefined, processReview);
  }

  function returnToOfficial(processReview?: string): Promise<void> {
    if (pendingImport || pending || status?.slot !== "Provider") return requestPreview("official", processReview);
    return showPreview(
      () => sendPreview("official"),
      () => apply("confirm", { directOfficial: true, processReview }),
      processReview,
    );
  }

  async function confirmPreview(confirmation: string) {
    // Bind an earlier manual review only to this still-live preview. Cancelling
    // or replacing the preview discards the review, even for the same profile.
    if (!preview || ticket.current !== preview.primary.confirmation) return;
    if (preview.processReview) {
      return apply("confirm", { confirmation, processReview: preview.processReview });
    }
    return guardSwitch(processReview => apply("confirm", { confirmation, processReview }));
  }

  // A plugin failure cannot undo the configuration that was just committed.
  async function ensureConfigPlugin(mode: "save" | "apply", id: number): Promise<string> {
    if (id !== generation.current || pendingImport || !installPlugin || !plugin?.available || !canInstallPlugin) return "";
    if (mode === "save" && plugin.installed) return "";
    let step = "检查";
    try {
      setPluginProgress("正在检查插件…");
      const action = mode === "apply" ? await plugin.onInspect() : "install";
      if (id !== generation.current || action === "current") return "";
      if (action === "blocked") return "（当前版本暂不支持自动处理配置插件）";
      if (action !== "install" && action !== "update") throw new Error("未知的插件状态");
      step = action === "update" ? "更新" : "安装";
      if (await runningClient(client)) return `（客户端运行中，已跳过插件${step}）`;
      if (id !== generation.current) return "";
      setPluginProgress(`正在${step}插件…`);
      if (await plugin.onInstall(action === "update")) return `，并已${step}配置插件`;
    } catch {
      // Do not echo raw plugin or process errors into the configuration panel.
    } finally {
      if (id === generation.current) setPluginProgress(null);
    }
    return `（配置插件${step}未完成，可在「更多配置操作」中重试）`;
  }

  function finishWrite(id: number) {
    // The old writer prevents a successor from starting until it settles.
    // Retire only its busy state and refresh the currently selected copy.
    if (generation.current === id) {
      setPhase(null);
    } else {
      setPhase(current => current === "save" || current === "confirm" ||
        current === "restore" || current === "recover" ? null : current);
    }
  }

  async function saveOnly(opts?: {
    verifiedLatencyMs?: number | null;
    companionPreviewWarning?: string | null;
  }) {
    const confirmation = ticket.current;
    const companion = syncTicket.current;
    if (!confirmation || writeInFlight.current) return;
    const id = ++generation.current;
    readId.current += 1;
    writeInFlight.current = true;
    ticket.current = null;
    syncTicket.current = null;
    setPreview(null);
    setVerifyWarning(null);
    clearKey();
    setPhase("save");
    emitNotice(null);
    try {
      const nextStatus = await saveConnectionProvider(client, confirmation);
      let companionFailure: string | null = null;
      let companionSaved: Client | null = null;
      if (companion && id !== generation.current) {
        releaseTicket(companion.confirmation);
      } else if (companion) {
        try {
          await saveConnectionProvider(companion.client, companion.confirmation);
          companionSaved = companion.client;
        } catch (companionCause) {
          companionFailure = operationError(companionCause);
        }
      }
      const pluginSuffix = await ensureConfigPlugin("save", id);
      if (id === generation.current) {
        lastStatus.current = nextStatus;
        setStatus(nextStatus);
        const entries = await refreshProfiles();
        // Use the ID from this save, even when several profiles share a name and endpoint.
        const updated = entries?.find(
          (entry) => entry.id === (nextStatus.savedProfileId ?? profileId),
        );
        if (id === generation.current) {
          setLastSavedId(updated && !updated.isActive ? updated.id : null);
          if (updated) {
            if (candidate) setCandidates((items) => items.filter((item) => item !== candidate));
            loadProfile(updated);
          }
        }
        const result = formatSaveNotice({
          client,
          updated,
          verifiedLatencyMs: opts?.verifiedLatencyMs,
          pluginSuffix,
          companionSaved,
          companionFailure,
          companionClient: companion?.client ?? null,
          companionPreviewWarning: opts?.companionPreviewWarning,
          syncTarget,
        });
        if (id === generation.current && entries) emitNotice(result);
      }
      writeInFlight.current = false;
      window.dispatchEvent(new CustomEvent(switchCompleted, { detail: client }));
      if (companionSaved) {
        window.dispatchEvent(new CustomEvent(switchCompleted, { detail: companionSaved }));
      }
      onApplied?.();
    } catch (cause) {
      if (companion) releaseTicket(companion.confirmation);
      writeInFlight.current = false;
      if (id !== generation.current) void activePanel.current?.read();
      if (id === generation.current) {
        emitNotice({ text: operationError(cause), error: true });
        void readStatus();
      }
    } finally {
      finishWrite(id);
    }
  }

  async function saveDirectProvider(commitMode: "save" | "switch" = "save", processReview?: string) {
    invalidate();
    emitNotice(null);
    const id = generation.current;
    retrySavedSwitch.current = commitMode === "switch" && reuseKey && !hasKey;
    setPhase("preview");
    let primaryConfirmation: string;
    let providerHost: string | null = null;
    let syncedClient: Client | null = null;
    let syncWarning: string | null = null;
    try {
      const prepared =
        commitMode === "save"
          ? await sendStageProvider()?.then((res) => ({
              sessionPreview: null,
              primary: res.primary,
              synced: res.synced,
              syncWarning: res.syncWarning,
            }))
          : await sendPreview("provider")?.then((res) => ({
              sessionPreview: res.primary.claudeSessions ? res : null,
              primary: res.primary,
              synced: res.synced
                ? { client: res.synced.client, confirmation: res.synced.preview.confirmation }
                : undefined,
              syncWarning: res.syncWarning,
            }));
      if (!prepared) {
        if (id === generation.current) setPhase(null);
        return;
      }
      if (id !== generation.current) {
        releaseTicket(prepared.primary.confirmation);
        if (prepared.synced) releaseTicket(prepared.synced.confirmation);
        return;
      }
      primaryConfirmation = prepared.primary.confirmation;
      sessionPreview.current = prepared.sessionPreview;
      providerHost = prepared.primary.providerHost ?? null;
      syncedClient = prepared.synced?.client ?? null;
      syncWarning = prepared.syncWarning ?? null;
      ticket.current = primaryConfirmation;
      syncTicket.current = prepared.synced
        ? { client: prepared.synced.client, confirmation: prepared.synced.confirmation }
        : null;
    } catch (cause) {
      if (id !== generation.current) return;
      emitNotice({ text: operationError(cause), error: true });
      void readStatus();
      setPhase(null);
      return;
    }

    setPhase("verify");
    try {
      const report = await verifyConnectionPreview(client, primaryConfirmation);
      if (id !== generation.current) return;
      if (report.ok) {
        if (commitMode === "save") {
          await saveOnly({
            verifiedLatencyMs: report.latencyMs,
            companionPreviewWarning: syncWarning,
          });
        } else {
          await apply("confirm", {
            processReview,
            verifiedLatencyMs: report.latencyMs,
            companionPreviewWarning: syncWarning,
          });
        }
        return;
      }
      setPhase(null);
      setVerifyWarning({
        commitMode,
        processReview,
        clientName: CONNECTION_CLIENT_NAMES[client],
        syncedClientName: syncedClient ? CONNECTION_CLIENT_NAMES[syncedClient] : null,
        providerHost,
        reason: report.message,
        statusCode: report.statusCode,
        authEvidence: report.authEvidence,
        syncWarning,
        saving: false,
      });
    } catch (cause) {
      if (id !== generation.current) return;
      if (errorCodeOf(cause) === "operation_cancelled") {
        invalidate();
        emitNotice({ text: "已取消密钥验证，未写入任何配置。" });
        return;
      }
      setPhase(null);
      setVerifyWarning({
        commitMode,
        processReview,
        clientName: CONNECTION_CLIENT_NAMES[client],
        syncedClientName: syncedClient ? CONNECTION_CLIENT_NAMES[syncedClient] : null,
        providerHost,
        reason: operationError(cause),
        statusCode: null,
        authEvidence: null,
        syncWarning,
        saving: false,
      });
    }
  }

  async function apply(
    kind: "confirm" | "recover",
    opts?: {
      verifiedLatencyMs?: number | null;
      companionPreviewWarning?: string | null;
      directOfficial?: boolean;
      confirmation?: string;
      processReview?: string;
    },
  ): Promise<void> {
    const confirmation = opts?.confirmation ?? ticket.current;
    if (kind === "confirm" && sessionPreview.current && !opts?.confirmation) {
      setVerifyWarning(null);
      setPreview({ ...sessionPreview.current, processReview: opts?.processReview });
      setPhase(null);
      return;
    }
    sessionPreview.current = null;
    const companion = kind === "confirm" ? syncTicket.current : null;
    if (kind === "confirm" && !confirmation) return;
    if (writeInFlight.current) return;
    if (opts?.processReview && !reviewCurrent(opts.processReview)) {
      // The five-minute preview can outlive a Linux process approval. Keep
      // only the unsubmitted native ticket and re-check; never resend a key.
      setVerifyWarning(null);
      setPhase(null);
      return guardSwitchRaw(
        processReview => apply(kind, { ...opts, processReview }),
        actionLabel,
        invalidate,
      );
    }
    const id = ++generation.current;
    readId.current += 1;
    writeInFlight.current = true;
    ticket.current = null;
    syncTicket.current = null;
    setPreview(null);
    setVerifyWarning(null);
    clearKey();
    const restoring = !pendingImport && (opts?.directOfficial || preview?.primary.to === "Official");
    setPhase(kind === "confirm" && restoring ? "restore" : kind);
    emitNotice(null);
    try {
      if (pendingImport && kind === "confirm") {
        importStage.current = "confirming";
        onBeginImportConfirm?.(pendingImport.id);
      }
      const slot =
        kind === "recover"
          ? await recoverConnectionSwitch(client, ...(opts?.processReview ? [opts.processReview] : []))
          : await confirmConnectionSwitch(client, confirmation!, ...(opts?.processReview ? [opts.processReview] : []));
      let companionFailure: string | null = null;
      let companionApplied: Client | null = null;
      if (companion && id !== generation.current) {
        releaseTicket(companion.confirmation);
      } else if (companion) {
        try {
          await confirmConnectionSwitch(companion.client, companion.confirmation);
          companionApplied = companion.client;
        } catch (companionCause) {
          companionFailure = operationError(companionCause);
        }
      }
      const pluginSuffix =
        kind === "confirm" && slot === "Provider" ? await ensureConfigPlugin("apply", id) : "";
      if (id === generation.current) {
        const current = {
          slot,
          hasSavedProvider: slot === "Provider" || Boolean(lastStatus.current?.hasSavedProvider),
          hasStagedProvider: false,
          recoveryPending: false,
          canReturnOfficial: false,
        };
        lastStatus.current = current;
        setStatus(current);
        setLastSavedId(null);
        // A provider confirmation commits the profile and the live route in one
        // native transaction. Select the committed ID, never another account
        // with the same public name or endpoint.
        const savedAndApplied =
          kind === "confirm" &&
          slot === "Provider" &&
          !pendingImport &&
          activeFormMode === "provider";
        if (savedAndApplied) {
          const entries = await refreshProfiles();
          if (id === generation.current) {
            const applied = entries?.find(
              (entry) => entry.isActive && (!selected || selected.id === entry.id),
            );
            if (applied) {
              if (candidate) setCandidates((items) => items.filter((item) => item !== candidate));
              loadProfile(applied);
            }
          }
        } else {
          void refreshProfiles();
        }
        const result = formatApplyNotice({
          client,
          kind,
          slot,
          pendingImport: Boolean(pendingImport),
          savedAndApplied,
          verifiedLatencyMs: opts?.verifiedLatencyMs,
          pluginSuffix,
          companionApplied,
          companionFailure,
          companionClient: companion?.client ?? null,
          companionPreviewWarning: opts?.companionPreviewWarning,
          syncTarget,
        });
        if (id === generation.current) {
          if (pendingImport) finishImport(result);
          else emitNotice(result);
        }
      } else if (pendingImport && activePanel.current?.importId === pendingImport.id) {
        // Native confirmation consumed the import. Release just that request,
        // without publishing the previous installation's status on this copy.
        finishImportRef.current({ text: "原安装副本已完成切换，请核对当前副本的线路状态。" });
      }
      writeInFlight.current = false;
      window.dispatchEvent(new CustomEvent(switchCompleted, { detail: client }));
      if (companionApplied) {
        window.dispatchEvent(new CustomEvent(switchCompleted, { detail: companionApplied }));
      }
      onApplied?.();
    } catch (cause) {
      if (companion) releaseTicket(companion.confirmation);
      writeInFlight.current = false;
      if (id !== generation.current) void activePanel.current?.read();
      if (id !== generation.current && pendingImport && activePanel.current?.importId === pendingImport.id) {
        finishImportRef.current({ text: "原安装副本的切换结果未确认，请检查线路状态。", error: true });
      }
      if (id === generation.current) {
        // A process may start between preview and commit. The backend consumes
        // the receipt even on failure. Never replay that receipt or a manual key.
        const target = toDesktopProcessTarget(client);
        if (
          kind === "confirm" &&
          !pendingImport &&
          target &&
          errorCodeOf(cause) === "process_running"
        ) {
          const retry = opts?.directOfficial
            ? returnToOfficial
            : opts && selected && retrySavedSwitch.current
              ? (receipt?: string) => saveDirectProvider("switch", receipt)
              : undefined;
          showProcessRunningPrompt({
            target,
            actionLabel: restoring ? "还原连接配置" : "应用配置",
            generationId: id,
            retry,
          });
        } else if (pendingImport) {
          finishImport({
            text: `${operationError(cause)} 如需继续导入，请重新打开链接。`,
            error: true,
          });
        } else {
          emitNotice({ text: operationError(cause), error: true });
          void readStatus();
        }
      }
    } finally {
      finishWrite(id);
    }
  }

  function handlePrimaryAction() {
    if (pendingImport) return requestPreview();
    if (activeFormMode === "provider") return saveDirectProvider("save");
    return requestPreview();
  }

  const savedPortalReady = status?.slot === "Official" && status.hasSavedProvider && !statusError;
  const allowPreview = pending
    ? Boolean(status?.canReturnOfficial && pendingImport?.kind === "official")
    : pendingImport
      ? !savedPortal || savedPortalReady
      : activeFormMode !== null;
  const automaticPortal = savedPortal
    ? client === "codex" || client === "claude-desktop"
    : pendingImport?.kind === "official" && client === "codex";
  const autoPreviewId =
    pendingImport?.previewOnOpen && automaticPortal && status && !statusError && allowPreview
      ? pendingImport.id
      : null;

  useEffect(() => {
    if (!autoPreviewId || importStage.current !== "new") return;
    importStage.current = "previewRequested";
    void showPreview(() => previewConnectionImport(autoPreviewId).then((primary) => ({ primary })));
  }, [autoPreviewId, showPreview]);

  const alignOfficial =
    client === "antigravity" && status?.slot === "Official" && status.canReturnOfficial;
  const canSwitchToOfficial = Boolean(
    status && !statusError && !pending && !pendingImport && (status.slot !== "Official" || alignOfficial),
  );
  const gatewayActive = status?.slot === "Provider" && !pending && !statusError;
  const showSwitchToGateway =
    !pendingImport &&
    !statusError &&
    !pending &&
    (status?.slot === "Official" || status?.slot === "Provider");
  const isPendingProfile = (entry: SavedConnectionProfile) =>
    !entry.isActive && ((gatewayActive && entry.hasPendingChanges) || entry.id === lastSavedId);
  const unsavedChanges = hasUnsavedProfileChanges({
    selected,
    hasKey,
    reuseKey,
    profileName,
    activeRoute,
    preset,
    client,
  });
  const showPlugin = !preview && plugin?.available && !pendingImport && !pending;
  const moreTrigger = useRef<HTMLButtonElement>(null);
  const [importDialog, setImportDialog] = useState<"sync" | "ccSwitch" | null>(null);
  const closeImportDialog = useCallback(() => setImportDialog(null), []);
  const showImports = allowPreview && !preview && !pendingImport && !pending;
  const canImport = showImports && !mutating && phase === null;
  useEffect(() => {
    if (!canImport || (importDialog === "sync" && !canUseNew)) closeImportDialog();
  }, [canImport, canUseNew, importDialog, closeImportDialog]);

  const moreItems: StepMoreMenuItem[] = [];
  if (canSwitchToOfficial) {
    moreItems.push({
      id: "restore",
      label: alignOfficial ? "同步官方线路" : "无损还原",
      description: alignOfficial
        ? "应用内已切回官方。先核对变更，再将管理器记录同步为官方线路。"
        : "撤销工作台对连接配置的修改，保留已保存的网关配置",
      onSelect: () => switchAction.run(() => guardSwitch(returnToOfficial, "还原连接配置")),
    });
  }
  if (showImports) {
    if (canUseNew) {
      moreItems.push({
        id: "sync-profiles",
        label: "同步已有配置",
        group: "import",
        opensDialog: true,
        onSelect: () => setImportDialog("sync"),
      });
    }
    moreItems.push({
      id: "cc-switch-import",
      label: "CC Switch 配置导入",
      group: "import",
      opensDialog: true,
      description: "设置如何打开 CC Switch 链接，或手动导入配置",
      onSelect: () => setImportDialog("ccSwitch"),
    });
  }
  if (showPlugin) {
    moreItems.push(
      {
        id: "install",
        label: "插件安装",
        disabled: !canInstallPlugin || plugin.installed,
        onSelect: () => pluginAction.run(() => plugin.onInstall(false)),
      },
      {
        id: "update",
        label: "插件更新",
        disabled: !canInstallPlugin || !plugin.installed,
        onSelect: () => pluginAction.run(() => plugin.onInstall(true)),
      },
      {
        id: "remove",
        label: "插件卸载",
        disabled: !plugin.supported || !plugin.installed,
        onSelect: () =>
          pluginAction.run(async () => {
            // The actual removal may be deferred while the user closes the client.
            setInstallPlugin(false);
            await plugin.onRemove();
          }),
      },
    );
  }

  const showModeSelector = Boolean(
    (profiles.length > 0 || candidates.length > 0) &&
      canUseNew &&
      !pending &&
      !pendingImport &&
      !statusError,
  );
  const hasEffectiveBaseUrl = Boolean(routeOrigin(preset ? preset.baseUrl : activeRoute.baseUrl));
  const hasEffectiveModel = Boolean(activeRoute.model.trim());
  const validContextWindow =
    client !== "codex" || parseCodexContextWindow(activeRoute.contextWindow) !== "invalid";
  const canPreview = pendingImport
    ? pendingImport.kind !== "provider" || hasKey
    : activeFormMode === "provider"
      ? canUseNew &&
        (hasKey || reuseKey) &&
        hasEffectiveBaseUrl &&
        hasEffectiveModel &&
        validContextWindow
      : activeFormMode === "savedProvider"
        ? Boolean(status?.hasSavedProvider)
        : false;
  const previewDisabledHint = getPreviewDisabledHint({
    pendingImportKind: pendingImport?.kind ?? null,
    activeFormMode,
    canUseNew,
    hasEffectiveBaseUrl,
    hasEffectiveModel,
    validContextWindow,
    hasKey,
    reuseKey,
    selected,
    syncEnabled,
  });
  const switchDisabledHint = getSwitchBlockReason({
    activeFormMode,
    canPreview,
    gatewayActive,
    hasStagedProvider: Boolean(status?.hasStagedProvider),
    selected,
    privacyMode,
    isSelectedPending: Boolean(selected && isPendingProfile(selected)),
    unsavedChanges,
    previewDisabledHint,
  });

  async function switchProvider() {
    if (switchDisabledHint) return;
    return guardSwitch(processReview =>
      activeFormMode === "provider"
        ? saveDirectProvider("switch", processReview)
        : requestPreview("savedProvider", processReview),
    );
  }

  function confirmVerifyWarning() {
    if (!verifyWarning) return;
    if (!ticket.current || writeInFlight.current) {
      invalidate();
      const action = verifyWarning.commitMode === "save" ? "保存配置" : "应用配置";
      emitNotice({ text: `验证已失效，请重新输入 API 密钥，再点击「${action}」。`, error: true });
      return;
    }
    const companionWarn = verifyWarning.syncWarning ?? null;
    setVerifyWarning((w) => (w ? { ...w, saving: true } : null));
    if (verifyWarning.commitMode === "save") {
      void saveOnly({ companionPreviewWarning: companionWarn });
    } else {
      void apply("confirm", { companionPreviewWarning: companionWarn, processReview: verifyWarning.processReview });
    }
  }

  const statusBadge = getConnectionStatusBadge(status, pending, statusError);
  const activeProfile = gatewayActive ? profiles.find((item) => item.isActive) : undefined;
  const pendingEdit = profiles.find((item) => item.hasPendingChanges);
  const balanceEnabled =
    balanceSupported &&
    !pendingImport &&
    !pending &&
    !statusError &&
    (gatewayActive || status?.slot === "Official");
  // A gateway still uses its previous revision while edits are pending. On
  // official, prefer the user's explicit selection over a matching preset.
  // Saving an external draft is not consent to query its balance.
  const presetOrigin = balanceOrigin(preset?.baseUrl ?? presets[0]?.baseUrl ?? "");
  const balanceProfile = gatewayActive
    ? (activeProfile ?? pendingEdit)
    : (selected ??
      (presetOrigin
        ? profiles.find(
            (entry) =>
              !deferredBalanceIds.has(entry.id) &&
              balanceOrigin(entry.profile.base_url) === presetOrigin,
          )
        : undefined));
  const appliedText = !gatewayActive
    ? null
    : privacyMode
      ? "生效中 · 已隐藏"
      : activeProfile
        ? "生效中 · " + activeProfile.name
        : pendingEdit
          ? "生效中 · " + pendingEdit.name + "（修改未应用）"
          : status?.activeModel
            ? "当前模型 · " + status.activeModel + "（未匹配保存项）"
            : null;
  // Keep the same space while revalidating the saved profile, without retaining its sensitive DOM.
  const concealBalance = privacyMode || !balanceVisible || !profilesReady || mutating;
  const showBalanceOwner = !concealBalance && !balanceMasked;
  visibleBalance.current = balanceEnabled && showBalanceOwner && balanceProfile &&
    !isLocalGateway(balanceProfile.profile.base_url) ? balanceProfile : null;

  return {
    toolbarRef,
    moreTrigger,
    password: bindPassword,
    status,
    statusError,
    statusBadge,
    profiles,
    selected,
    activeProfile,
    candidates,
    candidate,
    profileName,
    confirmDelete,
    setConfirmDelete,
    notice,
    presetId,
    activeRoute,
    syncEnabled,
    setSyncEnabled,
    installPlugin,
    pluginProgress,
    canInstallPlugin: Boolean(canInstallPlugin),
    pluginHint,
    pluginPending: pluginAction.pending,
    hasKey,
    reuseKey,
    preview,
    phase,
    verifyWarning,
    exitPrompt,
    mutating,
    canUseNew,
    pending,
    savedPortal,
    savedPortalReady,
    allowPreview,
    activeFormMode,
    busyKey,
    switchActionPending: switchAction.pending,
    gatewayActive,
    showSwitchToGateway,
    showPlugin: Boolean(showPlugin),
    showModeSelector,
    canPreview,
    previewDisabledHint,
    switchDisabledHint,
    unsavedChanges,
    moreItems,
    importDialog,
    canImport,
    closeImportDialog,
    balanceClient,
    balanceEnabled: balanceEnabled && !isLocalGateway(balanceProfile?.profile.base_url ?? ""),
    balanceProfile,
    balanceMasked,
    setBalanceMasked,
    concealBalance,
    showBalanceOwner,
    appliedText,
    isPendingProfile,
    invalidate,
    edit,
    readStatus,
    chooseProfile,
    syncProfiles,
    removeProfile,
    changeRoute,
    finishAddressDraft,
    changePreset,
    changeProfileName,
    enteredKey,
    requestPreview,
    confirmPreview,
    switchProvider,
    handlePrimaryAction,
    apply,
    guardSwitch,
    closeAndContinue,
    dismissExitPrompt,
    confirmVerifyWarning,
  };
}
