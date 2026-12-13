import { useCallback, useEffect, useRef, useState } from "react";
import { ConnectionPreviewDetails, slotNames } from "./ConnectionPreviewDetails";
import { operationError } from "./operationError";
import { BusyButton } from "../../shared/BusyButton";
import {
  confirmConnectionSwitch,
  discardConnectionPreview,
  getConnectionStatus,
  isTauriRuntime,
  previewConnectionImport,
  previewConnectionSwitch,
  recoverConnectionSwitch,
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
import { RefreshIcon } from "../../ui/Icons";
import { Select } from "../../ui/Select";
import "./connections.css";

type Status = Awaited<ReturnType<typeof getConnectionStatus>>;
type Preview = Awaited<ReturnType<typeof previewConnectionSwitch>>;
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
  embedded?: boolean;
  prominent?: boolean;
};

type Notice = { text: string; error?: boolean };
const clientNames: Record<Client, string> = {
  codex: "Codex Desktop / CLI",
  "claude-code": "Claude Code",
  "claude-desktop": "Claude 桌面端",
};
const importTargets = {
  official: "官方订阅",
  savedProvider: "已保存的 API 线路",
  provider: "服务商 API",
};
const switchCompleted = "cca:connection-switch-completed";

function unsafePublicField(field: keyof RouteFields, value: string, key: string): boolean {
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
  const inner = isTauriRuntime() ? (
    <DesktopConnectionsPage {...props} />
  ) : (
    <p className="inline-tip m-0">请在桌面应用中打开此页配置接口。</p>
  );

  if (props.embedded) {
    return <div className="connection-layout">{inner}</div>;
  }

  return (
    <section className="card connection-layout">
      <header className="card-header card-header-tight">
        <h2 className="card-title">接口配置</h2>
      </header>
      {inner}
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
      <div className="banner" data-level="error" role="alert">
        <p style={{ margin: "0 0 8px" }}>外部连接请求无效或未获此发行版授权。</p>
        <button type="button" className="btn btn-sm" onClick={() => finishImport()}>
          关闭导入
        </button>
      </div>
    );
  }

  return (
    <>
      {!pendingImport &&
        !lockedClient &&
        (allowedClients ? (
          <div className="segmented-well" role="tablist" aria-label="选择 Claude 客户端">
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
          <div className="connection-client-row">
            <div className="field">
              <label htmlFor="connection-client">客户端</label>
              <Select
                id="connection-client"
                ariaLabel="客户端"
                value={client}
                options={Object.entries(clientNames).map(([id, name]) => ({ value: id, label: name }))}
                onChange={(next) => {
                  setImportResult(null);
                  setClient(next as Client);
                }}
              />
            </div>
          </div>
        ))}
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
  flavor: Flavor | null;
  initialNotice: Notice | null;
  finishImport: (result?: Notice | null) => void;
  prominent: boolean;
};

function ConnectionPanel({
  client,
  flavor,
  privacyMode,
  onApplied,
  pendingImport,
  finishImport,
  onBeginImportConfirm,
  initialNotice,
  prominent,
}: PanelProps) {
  const [status, setStatus] = useState<Status | null>(null);
  const [statusError, setStatusError] = useState(false);
  const [mode, setMode] = useState<"provider" | "savedProvider">("provider");
  const [chosenPreset, setChosenPreset] = useState<string | null>(null);
  const [route, setRoute] = useState<RouteFields>(blankRoute);
  const password = useRef<HTMLInputElement>(null);
  const [hasKey, setHasKey] = useState(false);
  const [preview, setPreview] = useState<Preview | null>(null);
  const ticket = useRef<string | null>(null);
  const generation = useRef(0);
  const readId = useRef(0);
  const writeInFlight = useRef(false);
  const importStage = useRef<"new" | "previewRequested" | "confirming">("new");
  const lastStatus = useRef<Status | null>(null);
  const [phase, setPhase] = useState<"preview" | "confirm" | "recover" | null>(null);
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
  const primaryBtnClass = prominent ? "btn btn-primary" : "btn";

  const clearKey = useCallback(() => {
    if (password.current) password.current.value = "";
    setHasKey(false);
  }, []);

  const invalidate = useCallback(() => {
    generation.current += 1;
    release(ticket.current);
    ticket.current = null;
    setPreview(null);
    setPhase((p) => (p === "preview" ? null : p));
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
    return () => {
      window.removeEventListener("focus", readStatus);
      window.removeEventListener(switchCompleted, onCompletion);
      generation.current += 1;
      readId.current += 1;
      release(ticket.current);
      ticket.current = null;
    };
  }, [client, readStatus]);

  function edit(clearCredential = false) {
    invalidate();
    setNotice(null);
    if (clearCredential) clearKey();
  }

  function changeRoute(field: keyof RouteFields, value: string) {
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

  function sendPreview(target: Selection["kind"]) {
    if (pendingImport) {
      if (pendingImport.kind !== "provider") return previewConnectionImport(pendingImport.id);
      const key = password.current?.value ?? "";
      clearKey();
      if (key.trim()) return previewConnectionImport(pendingImport.id, key);
      return;
    }
    if (target === "provider") {
      if (!flavor || (!preset && !flavor.allowCustomEndpoints)) return;
      const key = password.current?.value ?? "";
      const source = preset ?? route;
      if (!source.baseUrl.trim() || !source.model.trim() || !key.trim()) return;
      clearKey();
      if (
        (Object.keys(blankRoute) as Array<keyof RouteFields>).some((field) =>
          unsafePublicField(field, source[field] || "", key),
        )
      ) {
        if (!preset) setRoute(blankRoute);
        setNotice({ text: "请核对接口地址与模型，并将凭据单独填写在 API 密钥栏。", error: true });
        return;
      }
      return previewConnectionSwitch(client, {
        kind: "provider",
        baseUrl: source.baseUrl.trim(),
        model: source.model.trim(),
        apiKey: key,
        sonnetModel: source.sonnetModel || undefined,
        opusModel: source.opusModel || undefined,
        haikuModel: source.haikuModel || undefined,
        subagentModel: source.subagentModel || undefined,
      });
    }
    return previewConnectionSwitch(client, { kind: target });
  }

  const showPreview = useCallback(
    async (prepare: () => Promise<Preview> | undefined) => {
      invalidate();
      setNotice(null);
      const id = generation.current;
      setPhase("preview");
      try {
        const result = await prepare();
        if (!result) return;
        if (id !== generation.current) {
          release(result.confirmation);
          return;
        }
        ticket.current = result.confirmation;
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
    void showPreview(() => previewConnectionImport(autoPreviewId));
  }, [autoPreviewId, showPreview]);

  async function apply(kind: "confirm" | "recover") {
    const confirmation = ticket.current;
    if (kind === "confirm" && !confirmation) return;
    if (writeInFlight.current) return;
    const id = ++generation.current;
    readId.current += 1;
    writeInFlight.current = true;
    ticket.current = null;
    setPreview(null);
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
      if (id === generation.current) {
        const current = {
          slot,
          hasSavedProvider: slot === "Provider" || Boolean(lastStatus.current?.hasSavedProvider),
          recoveryPending: false,
          canReturnOfficial: false,
        };
        lastStatus.current = current;
        setStatus(current);
        const result = {
          text:
            kind === "recover"
              ? `恢复完成，当前槽位为${slotNames[slot]}。`
              : `已切换至${slotNames[slot]}。`,
        };
        if (pendingImport) finishImport(result);
        else setNotice(result);
      }
      writeInFlight.current = false;
      window.dispatchEvent(new CustomEvent(switchCompleted, { detail: client }));
      onApplied?.();
    } catch (cause) {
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

  return (
    <>
      <div className="connection-status-strip">
        <span role="status" className={`status-badge ${statusPillClass}`}>
          {pending
            ? "上次切换需要恢复"
            : statusError
              ? "无法读取当前连接状态"
              : status?.slot
                ? `当前槽位 · ${slotNames[status.slot]}`
                : status
                  ? "当前槽位尚未识别"
                  : "正在读取当前配置…"}
        </span>
        <div className="connection-status-actions">
          {canSwitchToOfficial && (
            <BusyButton
              busyKey={busyKey}
              className="btn btn-sm"
              disabled={mutating || phase !== null}
              onAction={() => requestPreview("official")}
            >
              切回官方默认
            </BusyButton>
          )}
          <BusyButton
            busyKey={`ConnectionStatus:${client}`}
            className="btn btn-text"
            disabled={mutating}
            onAction={readStatus}
          >
            <RefreshIcon size={13} />
            刷新状态
          </BusyButton>
        </div>
      </div>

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
            <div className="field">
              <label htmlFor="connection-mode">线路来源</label>
              <Select
                id="connection-mode"
                ariaLabel="线路来源"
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
            <div className="inline-tip">当前存在已保存的 API 线路，点击「预览变更」即可切回该线路。</div>
          )}
          {!canUseNew && flavor && <div className="inline-tip">当前发行版未开放新增服务商线路。</div>}
        </>
      )}

      {preview ? (
        <div className="connection-diff banner connection-preview-box" aria-label="变更预览">
          <h3>变更预览</h3>
          <ConnectionPreviewDetails clientName={clientNames[client]} preview={preview} privacyMode={privacyMode} />
          <div className="card-actions">
            <BusyButton busyKey={busyKey} className="btn btn-primary" onAction={() => apply("confirm")}>
              确认切换
            </BusyButton>
            <button type="button" className="btn" onClick={() => (pendingImport ? finishImport() : edit(true))}>
              取消预览
            </button>
          </div>
        </div>
      ) : (
        allowPreview && (
          <div className="card-actions">
            <BusyButton
              busyKey={busyKey}
              className={primaryBtnClass}
              disabled={!canPreview || phase !== null}
              onAction={() => requestPreview()}
            >
              {phase === "preview" ? "正在预览…" : phase === "confirm" ? "正在切换…" : "预览变更"}
            </BusyButton>
            {phase === "preview" && !pendingImport && (
              <button type="button" className="btn" onClick={() => edit(true)}>
                取消预览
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
}
