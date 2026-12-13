import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { ConnectionPreviewDetails, slotNames } from "./ConnectionPreviewDetails";
import { ConnectionVerifyDialog, type ConnectionVerifyWarning } from "./ConnectionVerifyDialog";
import { errorCodeOf, operationError } from "./operationError";
import { BusyButton } from "../../shared/BusyButton";
import {
  confirmConnectionSwitch,
  discardConnectionPreview,
  getConnectionStatus,
  isTauriRuntime,
  previewConnectionImport,
  previewConnectionSwitch,
  recoverConnectionSwitch,
  verifyConnectionPreview,
  type PendingConnectionImport,
} from "../../shared/ipc";
import {
  ApiKeyField,
  blankRoute,
  ProviderFields,
  type Client,
  type Flavor,
  type RouteFields,
  type Selection,
} from "./ProviderFields";
import { useFlavor } from "../../app/FlavorContext";
import { Select } from "../../ui/Select";
import "./connections.css";

type Status = Awaited<ReturnType<typeof getConnectionStatus>>;
type Preview = Awaited<ReturnType<typeof previewConnectionSwitch>>;
type PreviewBundle = {
  primary: Preview;
  synced?: { client: Client; preview: Preview };
  syncWarning?: string;
};
type SwitchImport = PendingConnectionImport & {
  kind: Exclude<PendingConnectionImport["kind"], "portalStatus">;
};

function isSwitchImport(request: PageProps["pendingImport"]): request is SwitchImport {
  return !!request && request.kind !== "portalStatus";
}

export type PageProps = {
  privacyMode: boolean;
  onApplied?: () => void;
  pendingImport?: PendingConnectionImport | null;
  onDismissImport?: (id: string) => void;
  onBeginImportConfirm?: (id: string) => void;
  lockedClient?: Client;
  allowedClients?: Client[];
  /** Optional companion client synced alongside the primary provider switch (e.g. Claude Desktop -> Claude Code). */
  syncTarget?: Client;
  /** Optional left-side header content (e.g. Step 3 index + heading) merged into the top toolbar row. */
  headerPrefix?: ReactNode;
  /** Optional extra right-side header buttons (e.g. 打开应用) merged alongside status actions. */
  headerActions?: ReactNode;
  embedded?: boolean;
  prominent?: boolean;
};

type Notice = { text: string; error?: boolean };
const clientNames: Record<Client, string> = {
  codex: "Codex Desktop / CLI",
  "claude-desktop": "Claude 桌面端",
  "claude-code": "Claude Code",
  antigravity: "Antigravity",
};
const importTargets = {
  official: "官方订阅",
  savedProvider: "已保存的 API 线路",
  provider: "服务商 API",
};
const switchCompleted = "cca:connection-switch-completed";
const refreshRequested = "cca:connection-refresh-requested";

function unsafePublicField(field: keyof RouteFields, value: string, key: string): boolean {
  if (field === "wireProtocol") return false;
  if (key && (value === key || (key.length >= 4 && value.includes(key)))) return true;
  if (/\b(?:sk[-_][\w-]{8,}|gh[pousr]_[\w-]{16,}|eyJ[\w-]+\.eyJ[\w-]+\.|(?:Bearer|Basic)\s+\S+)/i.test(value))
    return true;
  if (field !== "baseUrl" || !value) return false;
  const url = value.trim().toLowerCase();
  if ("https://".startsWith(url)) return false;
  if (!url.startsWith("https://") || /[?#\\\s]/.test(url)) return true;
  const authority = url.slice(8).split("/")[0];
  return authority.includes("@") || (!authority.startsWith("[") && /:\D/.test(authority));
}

function release(ticket: string | null) {
  if (ticket) void discardConnectionPreview(ticket).catch(() => {});
}

export function ConnectionsPage(props: PageProps) {
  const desktop = isTauriRuntime();
  if (props.embedded) {
    if (!desktop) {
      return (
        <div className="connection-layout connection-layout--embedded">
          {(props.headerPrefix || props.headerActions) && (
            <div className="connection-toolbar">
              <div className="connection-toolbar-left">{props.headerPrefix}</div>
              {props.headerActions && <div className="connection-status-actions">{props.headerActions}</div>}
            </div>
          )}
          <div className={props.headerPrefix ? "connection-embedded-body" : undefined}>
            <p className="inline-tip m-0">请在桌面应用中打开此页配置接口。</p>
          </div>
        </div>
      );
    }
    return (
      <div className="connection-layout connection-layout--embedded">
        <DesktopConnectionsPage {...props} />
      </div>
    );
  }

  const standalonePrefix = <h2 className="card-title">接口配置</h2>;
  if (!desktop) {
    return (
      <section className="card card-compact connection-layout">
        <header className="card-header card-header-tight">{standalonePrefix}</header>
        <p className="inline-tip m-0">请在桌面应用中打开此页配置接口。</p>
      </section>
    );
  }

  return (
    <section className="card card-compact connection-layout">
      <DesktopConnectionsPage {...props} headerPrefix={props.headerPrefix ?? standalonePrefix} />
    </section>
  );
}

function DesktopConnectionsPage({
  privacyMode,
  onApplied,
  pendingImport: request,
  onDismissImport,
  onBeginImportConfirm,
  lockedClient,
  allowedClients,
  syncTarget,
  headerPrefix,
  headerActions,
  embedded,
  prominent = true,
}: PageProps) {
  const pendingImport = isSwitchImport(request) ? request : null;
  const selectableClients = allowedClients?.length
    ? allowedClients
    : (Object.keys(clientNames) as Client[]);
  const initialClient = lockedClient ?? selectableClients[0] ?? "codex";
  const [client, setClient] = useState<Client>(initialClient);
  const [importResult, setImportResult] = useState<Notice | null>(null);
  const { flavor, failed: loadError, retry } = useFlavor();

  useEffect(() => {
    if (lockedClient) {
      setClient(lockedClient);
    } else if (allowedClients?.length && !allowedClients.includes(client)) {
      setClient(allowedClients[0]);
    }
  }, [lockedClient, allowedClients, client]);

  const finishImport = useCallback(
    (result: Notice | null = null) => {
      if (!pendingImport) return;
      if (pendingImport.client && (!allowedClients || allowedClients.includes(pendingImport.client))) {
        setClient(pendingImport.client);
      }
      setImportResult(result);
      onDismissImport?.(pendingImport.id);
    },
    [pendingImport, onDismissImport, allowedClients],
  );

  const selectedClient = pendingImport?.client ?? lockedClient ?? client;
  if (pendingImport && (pendingImport.kind === "rejected" || !pendingImport.client)) {
    return (
      <>
        {(headerPrefix || headerActions) && (
          <div className="connection-toolbar">
            <div className="connection-toolbar-left">{headerPrefix}</div>
            {headerActions && <div className="connection-status-actions">{headerActions}</div>}
          </div>
        )}
        <div className={embedded && headerPrefix ? "connection-embedded-body" : undefined}>
          <div className="banner" data-level="error" role="alert">
            <p style={{ margin: "0 0 8px" }}>外部连接请求无效或未获此发行版授权。</p>
            <button type="button" className="btn btn-sm" onClick={() => finishImport()}>
              关闭导入
            </button>
          </div>
        </div>
      </>
    );
  }

  const clientSelector =
    !pendingImport && !lockedClient ? (
      allowedClients ? (
        <div className="segmented-well connection-client-tabs" role="tablist" aria-label="选择 Claude 客户端">
          {selectableClients.map((id) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={selectedClient === id}
              className={`seg-tab ${selectedClient === id ? "active" : ""}`}
              onClick={() => {
                setImportResult(null);
                setClient(id);
              }}
            >
              {clientNames[id]}
            </button>
          ))}
        </div>
      ) : (
        <div className="connection-client-select">
          <label htmlFor="connection-client" className="sr-only">
            客户端
          </label>
          <Select
            id="connection-client"
            ariaLabel="客户端"
            size="sm"
            value={client}
            options={Object.entries(clientNames).map(([id, name]) => ({ value: id, label: name }))}
            onChange={(next) => {
              setImportResult(null);
              setClient(next as Client);
            }}
          />
        </div>
      )
    ) : null;

  return (
    <>
      {!pendingImport && loadError && (
        <div className="banner" data-level="warning" role="status">
          未读取到预置线路。{" "}
          <button type="button" className="btn btn-sm" onClick={retry}>
            重新读取线路
          </button>
        </div>
      )}
      <ConnectionPanel
        key={pendingImport?.id ?? selectedClient}
        client={selectedClient}
        clientSelector={clientSelector}
        headerPrefix={headerPrefix}
        headerActions={headerActions}
        embedded={Boolean(embedded)}
        indentBody={Boolean(embedded && headerPrefix)}
        syncTarget={syncTarget && syncTarget !== selectedClient ? syncTarget : undefined}
        flavor={flavor}
        privacyMode={privacyMode}
        onApplied={onApplied}
        pendingImport={pendingImport}
        finishImport={finishImport}
        onBeginImportConfirm={onBeginImportConfirm}
        initialNotice={pendingImport ? null : importResult}
        prominent={prominent || Boolean(pendingImport)}
      />
    </>
  );
}

type PanelProps = Pick<PageProps, "privacyMode" | "onApplied" | "onBeginImportConfirm"> & {
  pendingImport: SwitchImport | null;
  client: Client;
  clientSelector?: ReactNode;
  headerPrefix?: ReactNode;
  headerActions?: ReactNode;
  embedded?: boolean;
  indentBody?: boolean;
  syncTarget?: Client;
  flavor: Flavor | null;
  initialNotice: Notice | null;
  finishImport: (result?: Notice | null) => void;
  prominent: boolean;
};

function ConnectionPanel({
  client,
  clientSelector,
  headerPrefix,
  headerActions,
  embedded = false,
  indentBody = false,
  syncTarget,
  flavor,
  privacyMode,
  onApplied,
  pendingImport,
  finishImport,
  onBeginImportConfirm,
  initialNotice,
}: PanelProps) {
  const [status, setStatus] = useState<Status | null>(null);
  const [statusError, setStatusError] = useState(false);
  const [mode, setMode] = useState<"provider" | "savedProvider">("provider");
  const [chosenPreset, setChosenPreset] = useState<string | null>(null);
  const [route, setRoute] = useState<RouteFields>(blankRoute);
  const [syncEnabled, setSyncEnabled] = useState(Boolean(syncTarget));
  useEffect(() => {
    setSyncEnabled(Boolean(syncTarget));
  }, [syncTarget]);
  const password = useRef<HTMLInputElement>(null);
  const [hasKey, setHasKey] = useState(false);
  const [preview, setPreview] = useState<PreviewBundle | null>(null);
  const ticket = useRef<string | null>(null);
  const syncTicket = useRef<{ client: Client; confirmation: string } | null>(null);
  const generation = useRef(0);
  const readId = useRef(0);
  const writeInFlight = useRef(false);
  const importStage = useRef<"new" | "previewRequested" | "confirming">("new");
  const lastStatus = useRef<Status | null>(null);
  const [phase, setPhase] = useState<"preview" | "verify" | "confirm" | "recover" | null>(null);
  const [verifyWarning, setVerifyWarning] = useState<ConnectionVerifyWarning | null>(null);
  const [notice, setNotice] = useState<Notice | null>(initialNotice);
  const mutating = phase === "confirm" || phase === "recover";
  const presets = flavor?.presets ?? [];
  const canUseNew = Boolean(flavor && (flavor.allowCustomEndpoints || presets.length > 0));
  const presetId =
    chosenPreset ?? flavor?.defaultPresetId ?? (flavor?.allowCustomEndpoints ? "" : (presets[0]?.id ?? ""));
  const preset = presets.find((p) => p.id === presetId);
  const pending = status?.recoveryPending === true;
  const savedPortal = pendingImport?.kind === "savedProvider" && pendingImport.previewOnOpen === true;
  const busyKey = `ConnectionSwitch:${client}`;
  const primaryBtnClass = "btn btn-primary step-cta-btn";

  const clearKey = useCallback(() => {
    if (password.current) password.current.value = "";
    setHasKey(false);
  }, []);

  const invalidate = useCallback(() => {
    generation.current += 1;
    release(ticket.current);
    ticket.current = null;
    if (syncTicket.current) {
      release(syncTicket.current.confirmation);
      syncTicket.current = null;
    }
    setPreview(null);
    setVerifyWarning(null);
    setPhase((p) => (p === "preview" || p === "verify" ? null : p));
  }, []);

  const readStatus = useCallback(async () => {
    if (writeInFlight.current) return;
    const id = ++readId.current;
    try {
      const result = await getConnectionStatus(client);
      if (id !== readId.current) return;
      const prior = lastStatus.current;
      const recoveryChanged =
        result.recoveryPending !== (prior?.recoveryPending ?? false) ||
        (result.recoveryPending && prior?.canReturnOfficial === true && !result.canReturnOfficial);
      if (
        recoveryChanged ||
        (prior && (result.slot !== prior.slot || result.hasSavedProvider !== prior.hasSavedProvider))
      ) {
        invalidate();
        clearKey();
        if (pendingImport && importStage.current === "previewRequested") {
          finishImport({ text: "客户端状态已变化，原预览已失效。请重新打开链接查看最新变更。" });
          return;
        }
      }
      lastStatus.current = result;
      setStatus(result);
      setStatusError(false);
      if (!result.hasSavedProvider) setMode((old) => (old === "savedProvider" ? "provider" : old));
    } catch {
      if (id !== readId.current) return;
      setStatusError(true);
      if (savedPortal && importStage.current === "previewRequested") {
        invalidate();
        finishImport({ text: "无法核对已保存的线路。请重新打开入口查看最新变更。", error: true });
      }
    }
  }, [client, clearKey, invalidate, pendingImport, finishImport, savedPortal]);

  useEffect(() => {
    void readStatus();
    const onCompletion = (event: Event) => {
      if ((event as CustomEvent<Client>).detail === client) void readStatus();
    };
    window.addEventListener("focus", readStatus);
    window.addEventListener(switchCompleted, onCompletion);
    window.addEventListener(refreshRequested, readStatus);
    return () => {
      window.removeEventListener("focus", readStatus);
      window.removeEventListener(switchCompleted, onCompletion);
      window.removeEventListener(refreshRequested, readStatus);
      generation.current += 1;
      readId.current += 1;
      release(ticket.current);
      ticket.current = null;
      if (syncTicket.current) {
        release(syncTicket.current.confirmation);
        syncTicket.current = null;
      }
    };
  }, [client, readStatus]);

  function edit(clearCredential = false) {
    invalidate();
    setNotice(null);
    if (clearCredential) clearKey();
  }

  function changeRoute(field: keyof RouteFields, value: string) {
    if (field === "wireProtocol") {
      edit(false);
      setRoute((previous) => ({ ...previous, wireProtocol: value === "genai" ? "genai" : "openai" }));
      return;
    }
    const unsafe = unsafePublicField(field, value, password.current?.value || "");
    edit(field === "baseUrl");
    setRoute((previous) => ({ ...previous, [field]: unsafe ? "" : value }));
    if (unsafe) setNotice({ text: "接口地址与模型请填写公开配置，凭据仅填在 API 密钥栏。", error: true });
  }

  function enteredKey() {
    edit();
    const key = password.current?.value ?? "";
    if (!preset && key.length >= 8 && Object.values(route).some((value) => value.includes(key))) {
      clearKey();
      setRoute(blankRoute);
      setNotice({ text: "已清空含密钥的线路输入，请分别填写公开配置与 API 密钥。", error: true });
      return;
    }
    setHasKey(Boolean(key.trim()));
  }

  function sendPreview(target: Selection["kind"]): Promise<PreviewBundle> | undefined {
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
      if (!flavor || (!preset && !flavor.allowCustomEndpoints)) return;
      const key = password.current?.value ?? "";
      const source = preset ?? route;
      if (!source.baseUrl.trim() || !source.model.trim() || !key.trim()) return;
      clearKey();
      if (
        (["baseUrl", "model", "sonnetModel", "opusModel", "haikuModel", "subagentModel"] as const).some((field) =>
          unsafePublicField(field, source[field] || "", key),
        )
      ) {
        if (!preset) setRoute(blankRoute);
        setNotice({ text: "请核对接口地址与模型，并将凭据单独填写在 API 密钥栏。", error: true });
        return;
      }
      const wireProtocol = client === "antigravity" ? (preset ? undefined : route.wireProtocol) : undefined;
      const payload: Selection = {
        kind: "provider",
        baseUrl: source.baseUrl.trim(),
        model: source.model.trim(),
        apiKey: key,
        sonnetModel: source.sonnetModel || undefined,
        opusModel: source.opusModel || undefined,
        haikuModel: source.haikuModel || undefined,
        subagentModel: source.subagentModel || undefined,
        ...(wireProtocol ? { wireProtocol } : {}),
      };
      const companion = syncTarget && syncEnabled ? syncTarget : null;
      if (!companion) {
        return previewConnectionSwitch(client, payload).then((primary) => ({ primary }));
      }
      return Promise.allSettled([
        previewConnectionSwitch(client, payload),
        previewConnectionSwitch(companion, payload),
      ]).then(([primaryRes, companionRes]) => {
        if (primaryRes.status === "rejected") {
          if (companionRes.status === "fulfilled") {
            release(companionRes.value.confirmation);
          }
          throw primaryRes.reason;
        }
        if (companionRes.status === "fulfilled") {
          return {
            primary: primaryRes.value,
            synced: { client: companion, preview: companionRes.value },
          };
        }
        return {
          primary: primaryRes.value,
          syncWarning: operationError(companionRes.reason),
        };
      });
    }
    return previewConnectionSwitch(client, { kind: target }).then((primary) => ({ primary }));
  }

  const showPreview = useCallback(
    async (prepare: () => Promise<PreviewBundle> | undefined) => {
      invalidate();
      setNotice(null);
      const id = generation.current;
      setPhase("preview");
      try {
        const result = await prepare();
        if (!result) return;
        if (id !== generation.current) {
          release(result.primary.confirmation);
          if (result.synced) release(result.synced.preview.confirmation);
          return;
        }
        ticket.current = result.primary.confirmation;
        syncTicket.current = result.synced
          ? { client: result.synced.client, confirmation: result.synced.preview.confirmation }
          : null;
        setPreview(result);
      } catch (cause) {
        if (id !== generation.current) return;
        setNotice({ text: operationError(cause), error: true });
        void readStatus();
      } finally {
        if (id === generation.current) setPhase(null);
      }
    },
    [invalidate, readStatus],
  );

  const activeFormMode: "provider" | "savedProvider" | null =
    mode === "savedProvider" && status?.hasSavedProvider
      ? "savedProvider"
      : canUseNew
        ? "provider"
        : status?.hasSavedProvider
          ? "savedProvider"
          : null;

  function requestPreview(target?: Selection["kind"]) {
    const resolvedTarget = target ?? activeFormMode ?? "official";
    if (pendingImport) importStage.current = "previewRequested";
    return showPreview(() => sendPreview(resolvedTarget));
  }

  async function saveDirectProvider() {
    invalidate();
    setNotice(null);
    const id = generation.current;
    setPhase("preview");
    let result: PreviewBundle | undefined;
    try {
      result = await sendPreview("provider");
      if (!result) {
        if (id === generation.current) setPhase(null);
        return;
      }
      if (id !== generation.current) {
        release(result.primary.confirmation);
        if (result.synced) release(result.synced.preview.confirmation);
        return;
      }
      ticket.current = result.primary.confirmation;
      syncTicket.current = result.synced
        ? { client: result.synced.client, confirmation: result.synced.preview.confirmation }
        : null;
    } catch (cause) {
      if (id !== generation.current) return;
      setNotice({ text: operationError(cause), error: true });
      void readStatus();
      setPhase(null);
      return;
    }

    setPhase("verify");
    try {
      const report = await verifyConnectionPreview(client, result.primary.confirmation);
      if (id !== generation.current) return;
      if (report.ok) {
        await apply("confirm", {
          verifiedLatencyMs: report.latencyMs,
          companionPreviewWarning: result.syncWarning ?? null,
        });
        return;
      }
      setPhase(null);
      setVerifyWarning({
        clientName: clientNames[client],
        syncedClientName: result.synced ? clientNames[result.synced.client] : null,
        providerHost: result.primary.providerHost ?? null,
        reason: report.message,
        statusCode: report.statusCode,
        authEvidence: report.authEvidence,
        syncWarning: result.syncWarning ?? null,
        saving: false,
      });
    } catch (cause) {
      if (id !== generation.current) return;
      if (errorCodeOf(cause) === "operation_cancelled") {
        invalidate();
        setNotice({ text: "已取消密钥验证，未写入任何配置。" });
        return;
      }
      setPhase(null);
      setVerifyWarning({
        clientName: clientNames[client],
        syncedClientName: result.synced ? clientNames[result.synced.client] : null,
        providerHost: result.primary.providerHost ?? null,
        reason: operationError(cause),
        statusCode: null,
        authEvidence: null,
        syncWarning: result.syncWarning ?? null,
        saving: false,
      });
    }
  }

  function handlePrimaryAction() {
    if (pendingImport) return requestPreview();
    if (activeFormMode === "provider") return saveDirectProvider();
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

  async function apply(
    kind: "confirm" | "recover",
    opts?: { verifiedLatencyMs?: number | null; companionPreviewWarning?: string | null },
  ) {
    const confirmation = ticket.current;
    const companion = kind === "confirm" ? syncTicket.current : null;
    if (kind === "confirm" && !confirmation) return;
    if (writeInFlight.current) return;
    const id = ++generation.current;
    readId.current += 1;
    writeInFlight.current = true;
    ticket.current = null;
    syncTicket.current = null;
    setPreview(null);
    setVerifyWarning(null);
    clearKey();
    setPhase(kind);
    setNotice(null);
    try {
      if (pendingImport && kind === "confirm") {
        importStage.current = "confirming";
        onBeginImportConfirm?.(pendingImport.id);
      }
      const slot =
        kind === "recover"
          ? await recoverConnectionSwitch(client)
          : await confirmConnectionSwitch(client, confirmation!);
      let companionFailure: string | null = null;
      let companionApplied: Client | null = null;
      if (companion) {
        try {
          await confirmConnectionSwitch(companion.client, companion.confirmation);
          companionApplied = companion.client;
        } catch (companionCause) {
          companionFailure = operationError(companionCause);
        }
      }
      if (id === generation.current) {
        const current = {
          slot,
          hasSavedProvider: slot === "Provider" || Boolean(lastStatus.current?.hasSavedProvider),
          recoveryPending: false,
          canReturnOfficial: false,
        };
        lastStatus.current = current;
        setStatus(current);
        const verifiedPrefix =
          opts?.verifiedLatencyMs != null ? `密钥验证通过（${opts.verifiedLatencyMs} ms），` : "";
        const result: Notice = companionApplied
          ? {
              text: `${verifiedPrefix}已同步切换 ${clientNames[client]}与 ${clientNames[companionApplied]} 至${slotNames[slot]}。`,
            }
          : companionFailure && companion
            ? {
                text: `${verifiedPrefix}${clientNames[client]} 已切换至${slotNames[slot]}，但 ${clientNames[companion.client]} 同步失败：${companionFailure} 可切换至「${clientNames[companion.client]}」标签单独重试。`,
                error: true,
              }
            : opts?.companionPreviewWarning && syncTarget
              ? {
                  text: `${verifiedPrefix}${clientNames[client]} 已切换至${slotNames[slot]}，但 ${clientNames[syncTarget]} 预检未通过（${opts.companionPreviewWarning}），可切至「${clientNames[syncTarget]}」标签单独处理。`,
                  error: true,
                }
              : {
                  text:
                    kind === "recover"
                      ? `恢复完成，当前槽位为${slotNames[slot]}。`
                      : `${verifiedPrefix}已切换至${slotNames[slot]}。`,
                };
        if (pendingImport) finishImport(result);
        else setNotice(result);
      }
      writeInFlight.current = false;
      window.dispatchEvent(new CustomEvent(switchCompleted, { detail: client }));
      if (companionApplied) {
        window.dispatchEvent(new CustomEvent(switchCompleted, { detail: companionApplied }));
      }
      onApplied?.();
    } catch (cause) {
      if (companion) release(companion.confirmation);
      writeInFlight.current = false;
      if (id === generation.current) {
        if (pendingImport)
          finishImport({ text: `${operationError(cause)} 如需继续导入，请重新打开链接。`, error: true });
        else {
          setNotice({ text: operationError(cause), error: true });
          void readStatus();
        }
      }
    } finally {
      if (id === generation.current) setPhase(null);
    }
  }

  const canSwitchToOfficial = Boolean(
    status && !statusError && !pending && !pendingImport && status.slot !== "Official",
  );
  const showModeSelector = Boolean(canUseNew && status?.hasSavedProvider);

  const canPreview = pendingImport
    ? pendingImport.kind !== "provider" || hasKey
    : activeFormMode === "provider"
      ? canUseNew && hasKey && Boolean(preset || (route.baseUrl.trim() && route.model.trim()))
      : activeFormMode === "savedProvider"
        ? Boolean(status?.hasSavedProvider)
        : false;

  const previewDisabledHint = pendingImport
    ? pendingImport.kind === "provider" && !hasKey
      ? "请输入 API 密钥后预览变更"
      : null
    : activeFormMode === "provider" && canUseNew
      ? !preset && (!route.baseUrl.trim() || !route.model.trim()) && !hasKey
        ? "请填写接口地址、默认模型与 API 密钥"
        : !preset && !route.baseUrl.trim()
          ? "请填写 HTTPS 接口地址"
          : !preset && !route.model.trim()
            ? "请填写默认模型"
            : !hasKey
              ? "请输入 API 密钥"
              : null
      : null;

  const statusPillClass = pending
    ? "status-warn"
    : statusError
      ? "status-danger"
      : status?.slot === "Official"
        ? "status-ok"
        : status?.slot === "Provider"
          ? "status-accent"
          : "status-missing";

  const statusLabel = pending
    ? "上次切换待恢复"
    : statusError
      ? "状态读取失败"
      : status?.slot === "Official"
        ? "官方账号"
        : status?.slot === "Provider"
          ? "第三方 API"
          : status
            ? "外部配置未识别"
            : "检测中…";

  const statusTitle =
    status?.slot === "Official" && !pending && !statusError
      ? "当前使用官方账号登录；如需接入第三方 API，请在下方配置并预览变更"
      : undefined;

  const bodyContent = (
    <>
      {pendingImport && pendingImport.kind !== "rejected" ? (
        <div className="connection-diff banner" data-level="warning" aria-label="外部连接请求">
          <strong>外部连接请求</strong>
          <span>
            {clientNames[client]} · {importTargets[pendingImport.kind]}
          </span>
          {pendingImport.providerHost && !preview && (
            <span>目标主机　{privacyMode ? "已隐藏" : pendingImport.providerHost}</span>
          )}
          {pendingImport.kind === "provider" && !pendingImport.providerHost && !preview && (
            <span>请在变更预览中核对目标主机。</span>
          )}
          {!allowPreview && pending && <p className="m-0">请关闭导入，先处理上次未完成的切换。</p>}
          {savedPortal && !pending && !statusError && status && !savedPortalReady && (
            <p className="m-0">
              {status.slot === "Provider"
                ? "当前已使用服务商 API 线路。"
                : !status.hasSavedProvider
                  ? "此客户端没有已保存的 API 线路。"
                  : "请先核对当前槽位，再预览已保存的 API 线路。"}
            </p>
          )}
          {allowPreview && pendingImport.kind === "provider" && !preview && !mutating && (
            <ApiKeyField password={password} onKeyInput={enteredKey} disabled={phase === "preview"} />
          )}
          {!preview && (
            <div className="card-actions">
              <button type="button" className="btn btn-sm" disabled={mutating} onClick={() => finishImport()}>
                关闭导入
              </button>
            </div>
          )}
        </div>
      ) : pending ? (
        <div className="connection-diff banner" data-level="warning">
          <strong>恢复上次切换</strong>
          <span>请先完全退出 {clientNames[client]}，再恢复配置。</span>
          {!preview && (
            <div className="card-actions">
              <BusyButton busyKey={busyKey} className={primaryBtnClass} disabled={mutating} onAction={() => apply("recover")}>
                {phase === "recover" ? "正在恢复…" : "恢复未完成的切换"}
              </BusyButton>
              {status?.canReturnOfficial && (
                <BusyButton busyKey={busyKey} className="btn" disabled={mutating} onAction={() => requestPreview("official")}>
                  预览切回官方
                </BusyButton>
              )}
            </div>
          )}
        </div>
      ) : (
        <>
          {showModeSelector && (
            <div className="connection-mode-row">
              <label htmlFor="connection-mode" className="connection-mode-label">
                线路来源
              </label>
              <Select
                id="connection-mode"
                ariaLabel="线路来源"
                size="sm"
                className="connection-mode-select"
                disabled={mutating}
                value={activeFormMode ?? "provider"}
                options={[
                  { value: "provider", label: "配置服务商 API" },
                  { value: "savedProvider", label: "已保存的 API 线路" },
                ]}
                onChange={(next) => {
                  edit(true);
                  setMode(next as "provider" | "savedProvider");
                }}
              />
            </div>
          )}
          {activeFormMode === "provider" && flavor && canUseNew && (
            <ProviderFields
              client={client}
              flavor={flavor}
              presetId={presetId}
              onPreset={(value) => {
                edit(true);
                setChosenPreset(value);
              }}
              route={route}
              onField={changeRoute}
              password={password}
              onKeyInput={enteredKey}
              privacyMode={privacyMode}
              disabled={mutating}
            />
          )}
          {!showModeSelector && activeFormMode === "savedProvider" && (
            <div className="inline-tip">当前存在已保存的 API 线路，点击「预览变更」即可查看并切回该线路。</div>
          )}
          {!canUseNew && flavor && <div className="inline-tip">当前发行版未开放新增服务商线路。</div>}
        </>
      )}

      {preview ? (
        <div className="connection-diff banner connection-preview-box" aria-label="变更预览">
          <h3>变更预览</h3>
          <ConnectionPreviewDetails
            clientName={clientNames[client]}
            preview={preview.primary}
            privacyMode={privacyMode}
            hideExitTip={Boolean(preview.synced)}
          />
          {preview.synced && (
            <div className="connection-sync-preview-section">
              <ConnectionPreviewDetails
                clientName={clientNames[preview.synced.client]}
                preview={preview.synced.preview}
                privacyMode={privacyMode}
              />
            </div>
          )}
          {preview.syncWarning && syncTarget && (
            <p className="inline-tip m-0" role="status">
              {clientNames[syncTarget]} 预检未通过（{preview.syncWarning}），本次确认仅切换{" "}
              {clientNames[client]}；可稍后切到「{clientNames[syncTarget]}」标签单独处理。
            </p>
          )}
          <div className="card-actions">
            <BusyButton busyKey={busyKey} className="btn btn-primary step-cta-btn" onAction={() => apply("confirm")}>
              确认切换
            </BusyButton>
            <button type="button" className="btn step-inline-btn" onClick={() => (pendingImport ? finishImport() : edit(true))}>
              取消预览
            </button>
          </div>
        </div>
      ) : (
        allowPreview && (
          <div className="connection-action-row">
            <BusyButton
              busyKey={busyKey}
              className={primaryBtnClass}
              disabled={!canPreview || phase !== null}
              onAction={() => handlePrimaryAction()}
            >
              {pendingImport || activeFormMode !== "provider"
                ? phase === "preview"
                  ? "正在预览…"
                  : phase === "confirm"
                    ? "正在切换…"
                    : "预览变更"
                : phase === "preview"
                  ? "准备配置…"
                  : phase === "verify"
                    ? "正在验证密钥…"
                    : phase === "confirm"
                      ? "正在保存…"
                      : "保存配置"}
            </BusyButton>
            {syncTarget && !pendingImport && !pending && activeFormMode === "provider" && canUseNew && (
              <label className="checkbox-row connection-sync-toggle">
                <input
                  id="connection-sync-companion"
                  type="checkbox"
                  checked={syncEnabled}
                  disabled={mutating || phase !== null}
                  onChange={(e) => {
                    edit(false);
                    setSyncEnabled(e.target.checked);
                  }}
                />
                <span>同时配置到 {clientNames[syncTarget]}</span>
              </label>
            )}
            {(phase === "preview" || phase === "verify") && !pendingImport && (
              <button type="button" className="btn step-inline-btn" onClick={() => edit(true)}>
                取消
              </button>
            )}
            {!canPreview && phase === null && previewDisabledHint && (
              <span className="inline-tip">{previewDisabledHint}</span>
            )}
          </div>
        )
      )}

      {notice && (
        <div role={notice.error ? "alert" : "status"} className="banner" data-level={notice.error ? "error" : "info"}>
          {notice.text}
        </div>
      )}
    </>
  );

  return (
    <>
      <div className="connection-toolbar">
        <div className="connection-toolbar-left">
          {headerPrefix}
          {clientSelector}
          <span role="status" className={`status-badge ${statusPillClass}`} title={statusTitle}>
            {statusLabel}
          </span>
        </div>
        {(canSwitchToOfficial || headerActions || !embedded || Boolean(pendingImport) || statusError || pending) && (
          <div className="connection-status-actions">
            {canSwitchToOfficial && (
              <BusyButton
                busyKey={busyKey}
                className="btn step-inline-btn"
                disabled={mutating || phase !== null}
                onAction={() => requestPreview("official")}
              >
                切回官方默认
              </BusyButton>
            )}
            {headerActions}
            {(!embedded || Boolean(pendingImport) || statusError || pending) && (
              <BusyButton
                busyKey={`ConnectionStatus:${client}`}
                className="btn step-inline-btn"
                disabled={mutating}
                onAction={readStatus}
              >
                刷新状态
              </BusyButton>
            )}
          </div>
        )}
      </div>
      {indentBody ? <div className="connection-embedded-body">{bodyContent}</div> : bodyContent}
      <ConnectionVerifyDialog
        warning={verifyWarning}
        privacyMode={privacyMode}
        onCancel={invalidate}
        onConfirmSave={() => {
          const companionWarn = verifyWarning?.syncWarning ?? null;
          setVerifyWarning((w) => (w ? { ...w, saving: true } : null));
          void apply("confirm", { companionPreviewWarning: companionWarn });
        }}
      />
    </>
  );
}
