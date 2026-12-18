import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ConnectionPreviewDetails, slotNames } from "./ConnectionPreviewDetails";
import { CcSwitchImportDialog } from "./CcSwitchImportDialog";
import { SyncProfilesDialog } from "./SyncProfilesDialog";
import { ConnectionVerifyDialog, type ConnectionVerifyWarning } from "./ConnectionVerifyDialog";
import { useAutoInstallPlugin, type ConfigPluginOption } from "./configPlugin";
import { watchBalanceVisibility } from "./balanceVisibility";
import { errorCodeOf, operationError } from "./operationError";
import { resolveFailure } from "../../shared/errorCopy";
import { StepMoreMenu, type StepMoreMenuItem } from "../../ui/StepMoreMenu";
import { BusyButton, useBusyAction } from "../../shared/BusyButton";
import {
  checkAppProcesses,
  closeAppProcesses,
  confirmConnectionSwitch,
  discardConnectionPreview,
  getConnectionStatus,
  listConnectionProfiles,
  queryProfileBalance,
  deleteConnectionProfile,
  isTauriRuntime,
  previewConnectionImport,
  previewConnectionSwitch,
  recoverConnectionSwitch,
  saveConnectionProvider,
  savePendingConnectionProfile,
  stageConnectionProvider,
  verifyConnectionPreview,
  type PendingConnectionImport,
  type ProviderProfile,
} from "../../shared/ipc";
import {
  ApiKeyField,
  blankRoute,
  presetsForClient,
  ProviderFields,
  routeFromPreset,
  type Client,
  type Flavor,
  type RouteFields,
  type Selection,
} from "./ProviderFields";
import { useFlavor } from "../../app/FlavorContext";
import { clientPortalForBuild } from "../../shared/buildFlavor";
import { EyeIcon, EyeOffIcon, RefreshIcon } from "../../ui/Icons";
import { Select } from "../../ui/Select";
import { RunningProcessDialog, type RunningProcessPrompt } from "../localization/RunningProcessDialog";
import "./connections.css";

type Status = Awaited<ReturnType<typeof getConnectionStatus>>;
type SavedProfile = Awaited<ReturnType<typeof listConnectionProfiles>>[number];
function sameRoute(left: ProviderProfile, right: ProviderProfile): boolean {
  return left.base_url === right.base_url && left.model === right.model &&
    (left.wire_protocol ?? "openai") === (right.wire_protocol ?? "openai") &&
    (left.sonnet_model ?? "") === (right.sonnet_model ?? "") &&
    (left.opus_model ?? "") === (right.opus_model ?? "") &&
    (left.haiku_model ?? "") === (right.haiku_model ?? "") &&
    (left.subagent_model ?? "") === (right.subagent_model ?? "");
}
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
  os?: string;
  onApplied?: () => void;
  /** Optional workbench toast notifier; when provided, verification/save/switch notices route to notifications instead of an inline card banner. */
  onNotify?: (notice: { text: string; error?: boolean; client: Client }) => void;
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
  /** Optional resolver providing the active client's in-app config plugin option. */
  resolvePlugin?: (client: Client) => ConfigPluginOption | null;
  embedded?: boolean;
  prominent?: boolean;
};

type Notice = { text: string; error?: boolean };
const clientNames: Record<Client, string> = {
  codex: "Codex Desktop / CLI",
  "claude-desktop": "Claude Desktop",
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

function processTargetForClient(client: Client): "claude" | "codex" | "antigravity" | null {
  if (client === "claude-desktop") return "claude";
  if (client === "codex") return "codex";
  if (client === "antigravity") return "antigravity";
  return null;
}

async function runningClient(client: Client): Promise<RunningProcessPrompt | null> {
  const target = processTargetForClient(client);
  if (!target) return null;
  const report = await checkAppProcesses(target);
  if (!report || (report.blocking && !report.runningProcesses?.length)) {
    throw new Error("无法确认客户端进程状态");
  }
  const running = report.runningProcesses ?? [];
  const processes = running.filter(name => target !== "claude" || name.toLowerCase() !== "cowork-svc.exe");
  if (!processes.length && (!report.blocking || running.length)) return null;
  return {
    client: target, clientName: clientNames[client], installRoot: null, processes,
    closing: false,
  };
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

// The native draft owns the secret. The optional label only names a new row.
function PendingProfileImport({
  request, privacyMode, onBegin, onSaved, finish,
}: {
  request: SwitchImport;
  privacyMode: boolean;
  onBegin?: (id: string) => void;
  onSaved: (id: string) => void;
  finish: (result?: Notice) => void;
}) {
  const [saving, setSaving] = useState(false);
  const keyName = useRef<HTMLInputElement>(null);
  const submitted = useRef(false);
  const active = useRef(false);
  useLayoutEffect(() => {
    active.current = true;
    return () => { active.current = false; };
  }, []);

  async function confirm() {
    if (!active.current || submitted.current) return;
    submitted.current = true;
    setSaving(true);
    onBegin?.(request.id);
    let savedId: string;
    try {
      const label = keyName.current?.value.trim();
      savedId = label
        ? await savePendingConnectionProfile(request.id, label)
        : await savePendingConnectionProfile(request.id);
    } catch {
      if (active.current) finish({ text: "未能保存配置和密钥。请检查系统凭据库，重新打开导入链接后重试。", error: true });
      return;
    }
    if (!active.current) return;
    onSaved(savedId);
    finish({ text: "已导入配置和密钥，当前连接保持不变。可从已保存的配置列表中选择使用。" });
  }

  return (
    <div className="connection-diff banner" data-level="warning" aria-label="外部连接请求" aria-busy={saving}>
      <strong>外部连接请求</strong>
      <span>{clientNames[request.client!]} · 服务商 API</span>
      {request.providerHost && <span>目标主机　{privacyMode ? "已隐藏" : request.providerHost}</span>}
      <p className="m-0">链接中包含 API 密钥。请只导入可信来源的配置。密钥将保存到系统凭据库，当前连接保持不变。</p>
      {!privacyMode && (
        <label className="stack-xs">
          <span>配置名称（可选）</span>
          <span className="row-wrap">
            <span>{request.providerHost || "接口域名"} ·</span>
            <input ref={keyName} className="input flex-1-min" aria-label="密钥名称" autoComplete="off"
              disabled={saving} maxLength={Math.max(0, 117 - (request.providerHost?.length ?? 0))}
              placeholder="密钥名称（留空使用链接中的密钥名称或模型名）" />
          </span>
        </label>
      )}
      <div className="card-actions">
        <button type="button" className="btn btn-sm" disabled={saving} onClick={() => finish()}>取消</button>
        <button type="button" className="btn btn-primary step-cta-btn" disabled={saving} onClick={() => void confirm()}>
          {saving ? "正在导入…" : "导入配置和密钥"}
        </button>
      </div>
    </div>
  );
}

function DesktopConnectionsPage({
  privacyMode,
  os,
  onApplied,
  onNotify,
  pendingImport: request,
  onDismissImport,
  onBeginImportConfirm,
  lockedClient,
  allowedClients,
  syncTarget,
  headerPrefix,
  headerActions,
  resolvePlugin,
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
  const [deferredBalanceIds, setDeferredBalanceIds] = useState<ReadonlySet<string>>(() => new Set());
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
      if (result && onNotify) {
        onNotify({ ...result, client: pendingImport.client ?? client });
        setImportResult(null);
      } else {
        setImportResult(result);
      }
      onDismissImport?.(pendingImport.id);
    },
    [pendingImport, onDismissImport, allowedClients, onNotify, client],
  );

  const selectedClient = pendingImport?.client ?? lockedClient ?? (selectableClients.includes(client) ? client : initialClient);
  const keyedProfile = pendingImport?.kind === "provider" && pendingImport.hasApiKey === true;
  if (pendingImport && (pendingImport.kind === "rejected" || !pendingImport.client || keyedProfile)) {
    return (
      <>
        {(headerPrefix || headerActions) && (
          <div className="connection-toolbar">
            <div className="connection-toolbar-left">{headerPrefix}</div>
            {headerActions && <div className="connection-status-actions">{headerActions}</div>}
          </div>
        )}
        <div className={embedded && headerPrefix ? "connection-embedded-body" : undefined}>
          {keyedProfile && pendingImport.client ? (
            <PendingProfileImport
              key={pendingImport.id}
              request={pendingImport}
              privacyMode={privacyMode}
              onBegin={onBeginImportConfirm}
              onSaved={id => setDeferredBalanceIds(previous => new Set(previous).add(id))}
              finish={finishImport}
            />
          ) : (
            <div className="banner" data-level="error" role="alert">
              <p style={{ margin: "0 0 8px" }}>外部连接请求无效或未获此发行版授权。</p>
              <button type="button" className="btn btn-sm" onClick={() => finishImport()}>
                关闭导入
              </button>
            </div>
          )}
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
        deferredBalanceIds={deferredBalanceIds}
        client={selectedClient}
        os={os}
        clientSelector={clientSelector}
        headerPrefix={headerPrefix}
        headerActions={headerActions}
        embedded={Boolean(embedded)}
        indentBody={Boolean(embedded && headerPrefix)}
        syncTarget={syncTarget && syncTarget !== selectedClient ? syncTarget : undefined}
        plugin={resolvePlugin ? resolvePlugin(selectedClient) : null}
        flavor={flavor}
        privacyMode={privacyMode}
        onApplied={onApplied}
        onNotify={onNotify}
        pendingImport={pendingImport}
        finishImport={finishImport}
        onBeginImportConfirm={onBeginImportConfirm}
        initialNotice={pendingImport ? null : importResult}
        prominent={prominent || Boolean(pendingImport)}
      />
    </>
  );
}

type PanelProps = Pick<PageProps, "os" | "privacyMode" | "onApplied" | "onNotify" | "onBeginImportConfirm"> & {
  pendingImport: SwitchImport | null;
  deferredBalanceIds: ReadonlySet<string>;
  client: Client;
  clientSelector?: ReactNode;
  headerPrefix?: ReactNode;
  headerActions?: ReactNode;
  embedded?: boolean;
  indentBody?: boolean;
  syncTarget?: Client;
  plugin?: ConfigPluginOption | null;
  flavor: Flavor | null;
  initialNotice: Notice | null;
  finishImport: (result?: Notice | null) => void;
  prominent: boolean;
};

function balanceOrigin(value: string) {
  if (!value) return null;
  try {
    const url = new URL(value);
    if (url.protocol === "https:" && !url.username && !url.password) return url.origin;
  } catch {
    // Malformed saved endpoints cannot be a fallback for the official slot.
  }
  return null;
}

const manualBalanceInterval = 5_000;

function ProfileBalance({ client, id, name, masked, onMask }: {
  client: Parameters<typeof queryProfileBalance>[0];
  id: string;
  name: string;
  masked: boolean;
  onMask: (masked: boolean) => void;
}) {
  const [amount, setAmount] = useState<number | null>(null);
  const [state, setState] = useState<"hidden" | "reading" | "ready" | "failed">("hidden");
  const [cooling, setCooling] = useState(false);
  const refresh = useRef<(() => void) | null>(null);

  useEffect(() => {
    if (masked) {
      setAmount(null);
      setState("hidden");
      return;
    }
    let active = true;
    let reading = false;
    let cooldown: number | undefined;

    async function read(manual = false) {
      if (!active || reading || (manual && cooldown !== undefined)) return;
      if (manual) {
        setCooling(true);
        cooldown = window.setTimeout(() => {
          cooldown = undefined;
          setCooling(false);
        }, manualBalanceInterval);
      }
      reading = true;
      setState("reading");
      // The native cache resolves the current credential. Only an explicit click forces a refresh.
      const next = await (manual ? queryProfileBalance(client, id, true) : queryProfileBalance(client, id))
        .catch(() => null);
      if (!active) return;
      reading = false;
      if (typeof next === "number" && Number.isFinite(next)) {
        setAmount(next);
        setState("ready");
      } else {
        // Only a refresh of this same visible profile can retain a prior amount.
        setState("failed");
      }
    }

    refresh.current = () => void read(true);
    setCooling(false);
    // Defer past Strict Mode's immediate setup/cleanup pair.
    void Promise.resolve().then(() => read());
    return () => {
      active = false;
      refresh.current = null;
      window.clearTimeout(cooldown);
    };
  }, [client, id, masked]);

  const hidden = masked || state === "hidden";
  const reading = state === "reading";
  const failed = state === "failed";
  const label = hidden ? "余额已隐藏"
    : amount !== null ? (failed ? "上次 ¥" : "余额 ¥") + amount.toFixed(2)
    : failed ? "余额查询失败" : "余额查询中…";
  const retry = failed ? "重试查询余额" : "刷新余额";
  return (
    <span className="connection-balance connection-balance-slot" role="group" aria-label={hidden ? "配置余额" : name + " 的余额"}>
      <span className="connection-balance-value" role="status" title={hidden ? undefined : label}>{label}</span>
      <button type="button" aria-label={masked ? "显示余额" : "隐藏余额"}
        title={masked ? "显示余额" : "隐藏余额"} onClick={() => onMask(!masked)}>
        {masked ? <EyeIcon /> : <EyeOffIcon />}
      </button>
      <button type="button" aria-label={retry} aria-busy={reading}
        disabled={hidden || reading || cooling} data-failed={failed}
        title={hidden ? "显示余额后可刷新" : reading ? "正在查询余额" : cooling ? "请稍后刷新"
          : failed ? "未能更新余额，点击重试" : "刷新余额"}
        onClick={() => refresh.current?.()}>
        <RefreshIcon />
      </button>
    </span>
  );
}

function ConnectionPanel({
  client,
  deferredBalanceIds,
  os,
  clientSelector,
  headerPrefix,
  headerActions,
  embedded = false,
  indentBody = false,
  syncTarget,
  plugin = null,
  flavor,
  privacyMode,
  onApplied,
  onNotify,
  pendingImport,
  finishImport,
  onBeginImportConfirm,
  initialNotice,
}: PanelProps) {
  const [status, setStatus] = useState<Status | null>(null);
  const [statusError, setStatusError] = useState(false);
  const [profiles, setProfiles] = useState<SavedProfile[]>([]);
  const [profilesReady, setProfilesReady] = useState(false);
  const [balanceVisible, setBalanceVisible] = useState(false);
  const [balanceMasked, setBalanceMasked] = useState(false);
  const balanceClient = client === "claude-desktop" ? "claude" : client === "claude-code" ? null : client;
  const portal = clientPortalForBuild(flavor);
  const balanceSupported = Boolean(balanceClient && portal?.balanceEnabled && portal.clients[balanceClient]);
  const monitorBalance = balanceSupported && !privacyMode && !pendingImport;
  const resumeNeedsProfiles = useRef(false);
  const [profileId, setProfileId] = useState("");
  const [candidates, setCandidates] = useState<ProviderProfile[]>([]);
  const [candidate, setCandidate] = useState<ProviderProfile | null>(null);
  const [lastSavedId, setLastSavedId] = useState<string | null>(null);
  const [profileName, setProfileName] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const selected = profiles.find((entry) => entry.id === profileId);
  const toolbarRef = useRef<HTMLDivElement>(null);
  const libraryRead = useRef(0);
  const refreshProfiles = useCallback(async () => {
    const version = ++libraryRead.current;
    try {
      const entries = await listConnectionProfiles(client);
      if (version === libraryRead.current) {
        setProfiles(entries ?? []);
        setProfilesReady(true);
        return entries;
      }
    } catch {
      if (version === libraryRead.current) {
        setProfilesReady(false);
        setProfiles(previous => previous.map(item => ({ ...item, isActive: false, hasPendingChanges: false })));
        emitNotice({ text: "无法读取已保存的配置，请检查系统凭据库。", error: true });
      }
    }
  }, [client]);
  const [chosenPreset, setChosenPreset] = useState<string | null>(null);
  const [route, setRoute] = useState<RouteFields>(blankRoute);
  const [routeSourcePreset, setRouteSourcePreset] = useState<string | null>(null);
  const [syncEnabled, setSyncEnabled] = useState(Boolean(syncTarget));
  useEffect(() => {
    setSyncEnabled(Boolean(syncTarget));
  }, [syncTarget]);
  const [installPlugin, setInstallPlugin] = useAutoInstallPlugin(client);
  const [pluginProgress, setPluginProgress] = useState<string | null>(null);
  const canInstallPlugin = plugin?.supported && plugin.status !== "blocked" && plugin.status !== "unsupported";
  const pluginHint = plugin?.unsupportedReason ?? "此版本暂不支持安装或更新配置插件";
  const pluginAction = useBusyAction(plugin?.busyKey ?? "plugin-unavailable");
  const password = useRef<HTMLInputElement>(null);
  const [hasKey, setHasKey] = useState(false);
  const [preview, setPreview] = useState<PreviewBundle | null>(null);
  const ticket = useRef<string | null>(null);
  const syncTicket = useRef<{ client: Client; confirmation: string } | null>(null);
  const generation = useRef(0);
  const readId = useRef(0);
  const writeInFlight = useRef(false);
  const retrySavedSwitch = useRef(false);
  const importStage = useRef<"new" | "previewRequested" | "confirming">("new");
  const lastStatus = useRef<Status | null>(null);
  const [phase, setPhase] = useState<"preview" | "verify" | "save" | "confirm" | "restore" | "recover" | null>(null);
  const [verifyWarning, setVerifyWarning] = useState<ConnectionVerifyWarning | null>(null);
  const onNotifyRef = useRef(onNotify);
  onNotifyRef.current = onNotify;
  const finishImportRef = useRef(finishImport);
  finishImportRef.current = finishImport;

  const [notice, setNotice] = useState<Notice | null>(initialNotice);
  const emitNotice = useCallback(
    (next: Notice | null) => {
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
  type ExitPrompt = RunningProcessPrompt & { retry?: () => Promise<void>; generation: number };
  const [exitPrompt, setExitPrompt] = useState<ExitPrompt | null>(null);
  const closing = useRef(false);

  const actionLabel = pendingImport ? "切换线路" : preview?.primary.to === "Official" ? "还原连接配置" : "应用配置";

  async function guardSwitch(retry: () => Promise<void>, label = actionLabel) {
    const id = generation.current;
    let prompt;
    try {
      prompt = await runningClient(client);
    } catch {
      if (id === generation.current) {
        emitNotice({ text: "无法确认客户端进程状态，请稍后重试。", error: true });
      }
      return;
    }
    if (id !== generation.current || writeInFlight.current) return;
    if (prompt) {
      setExitPrompt({ ...prompt, actionLabel: label, generation: id, retry });
      return;
    }
    await retry();
  }

  async function closeAndContinue() {
    const current = exitPrompt;
    if (!current || closing.current) return;
    if (current.generation !== generation.current) {
      setExitPrompt(null);
      return;
    }
    closing.current = true;
    setExitPrompt({ ...current, closing: true });
    let stage: "close" | "check" | "retry" = "close";
    try {
      await closeAppProcesses(current.client, current.installRoot);
      if (current.generation !== generation.current) return;
      stage = "check";
      const remaining = await runningClient(client);
      if (current.generation !== generation.current) return;
      if (remaining) {
        emitNotice({ text: "仍检测到同名进程，请检查其他安装或命令行任务后重试。", error: true });
        return;
      }
      stage = "retry";
      await current.retry?.();
    } catch (cause) {
      if (current.generation !== generation.current) return;
      // Only expose localized summaries here. The raw detail can contain private data.
      const text = stage === "close"
        ? resolveFailure(cause, `关闭 ${current.clientName} 失败`).message
        : stage === "check"
          ? "退出后无法复查进程状态，请稍后重试。"
          : operationError(cause);
      emitNotice({ text, error: true });
    } finally {
      closing.current = false;
      setExitPrompt(previous => previous?.closing ? null : previous);
    }
  }

  const writing = phase === "save" || phase === "confirm" || phase === "restore" || phase === "recover";
  const mutating = pluginAction.pending || Boolean(exitPrompt) || deleting || writing;
  const presets = presetsForClient(flavor, client);
  const canUseNew = Boolean(flavor && (flavor.allowCustomEndpoints || presets.length > 0));
  const validChosen =
    chosenPreset !== null && (chosenPreset === "" ? Boolean(flavor?.allowCustomEndpoints) : presets.some((p) => p.id === chosenPreset));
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
  const savedPortal = pendingImport?.kind === "savedProvider" && pendingImport.previewOnOpen === true;
  const busyKey = `ConnectionSwitch:${client}`;
  const switchAction = useBusyAction(busyKey);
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

  const readStatus = useCallback(async (source?: Event | "poll") => {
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
        setLastSavedId(null);
        if (pendingImport && importStage.current === "previewRequested") {
          finishImportRef.current({ text: "客户端状态已变化，原预览已失效。请重新打开链接查看最新变更。" });
          return;
        }
      }
      lastStatus.current = result;
      setStatus(result);
      setStatusError(false);
      const refreshLibrary = source !== "poll" || resumeNeedsProfiles.current || !prior || recoveryChanged ||
        prior.slot !== result.slot || prior.activeModel !== result.activeModel ||
        prior.hasSavedProvider !== result.hasSavedProvider;
      if (refreshLibrary && !pendingImport && !result.recoveryPending) {
        resumeNeedsProfiles.current = false;
        void refreshProfiles();
      }
    } catch {
      if (id !== readId.current) return;
      setStatusError(true);
      if (savedPortal && importStage.current === "previewRequested") {
        invalidate();
        finishImportRef.current({ text: "无法核对已保存的线路。请重新打开入口查看最新变更。", error: true });
      }
    }
  }, [client, clearKey, invalidate, pendingImport, savedPortal, refreshProfiles]);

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
      release(ticket.current);
      ticket.current = null;
      if (syncTicket.current) {
        release(syncTicket.current.confirmation);
        syncTicket.current = null;
      }
    };
  }, [client, readStatus]);

  useEffect(() => {
    if (!monitorBalance) {
      setBalanceVisible(false);
      window.addEventListener("focus", readStatus);
      return () => window.removeEventListener("focus", readStatus);
    }
    let resuming = false;
    return watchBalanceVisibility(toolbarRef.current, visible => {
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
    if (client !== "claude-desktop" || pendingImport || phase || preview || verifyWarning || mutating) return;
    const timer = window.setInterval(() => {
      if (document.hidden || !toolbarRef.current || toolbarRef.current.closest("[hidden]")) return;
      void readStatus("poll");
    }, 5000);
    return () => window.clearInterval(timer);
  }, [client, pendingImport, phase, preview, verifyWarning, mutating, readStatus]);

  function loadProfile(entry: SavedProfile | undefined, draft: ProviderProfile | null = null) {
    setCandidate(draft);
    setProfileId(entry?.id ?? "");
    setProfileName(entry?.name ?? "");
    setSyncEnabled(Boolean(syncTarget && !entry && !draft));
    const p = draft ?? entry?.profile;
    const match = presets.find((item) => item.baseUrl === p?.base_url &&
      (item.wireProtocol ?? "openai") === (p?.wire_protocol ?? "openai"));
    setChosenPreset(p ? (match?.id ?? "") : null);
    setRouteSourcePreset(match?.id ?? null);
    setRoute(p ? {
      baseUrl: p.base_url, model: p.model,
      wireProtocol: p.wire_protocol === "genai" ? "genai" : "openai",
      sonnetModel: p.sonnet_model ?? "", opusModel: p.opus_model ?? "",
      haikuModel: p.haiku_model ?? "", subagentModel: p.subagent_model ?? "",
    } : blankRoute);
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
    const imported = saved.filter(entry => importedIds.includes(entry.id));
    const matches = new Set(imported);
    const drafts = found.filter(route => {
      const exact = saved.filter(entry => sameRoute(entry.profile, route));
      if (exact.length === 1) matches.add(exact[0]);
      return !exact.length || (exact.length > 1 && !exact.some(entry => matches.has(entry)));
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
    ].filter(Boolean).join("，");
    emitNotice({
      text: `已同步，${summary}。${partial ? "部分配置未能读取或保存，请检查来源后重试。" : ""}`,
      error: partial,
    });
  }

  async function removeProfile() {
    if (!selected || deleting) return;
    setDeleting(true);
    try {
      await deleteConnectionProfile(client, selected.id);
      ++libraryRead.current;
      setProfiles((entries) => entries.filter((item) => item.id !== selected.id));
      chooseProfile("");
      emitNotice({ text: "已从列表删除配置，当前线路保持不变。" });
    } catch {
      emitNotice({ text: "删除配置失败，请重试。", error: true });
    } finally {
      setDeleting(false);
    }
  }

  const reuseKey = Boolean(selected && selected.profile.base_url === (preset?.baseUrl ?? activeRoute.baseUrl).trim()
    && !(syncTarget && syncEnabled));
  function changeRoute(field: keyof RouteFields, value: string) {
    if (field === "wireProtocol") {
      const nextProtocol = value === "genai" ? "genai" : "openai";
      if (!flavor?.allowCustomEndpoints && client === "antigravity") {
        const matching = presets.find((p) => (p.wireProtocol ?? "openai") === nextProtocol);
        if (matching) {
          const sameHost = (() => {
            try {
              return new URL(matching.baseUrl).host === (preset ? new URL(preset.baseUrl).host : "");
            } catch {
              return false;
            }
          })();
          edit(!sameHost);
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
    edit(field === "baseUrl");
    setRoute({ ...activeRoute, [field]: unsafe ? "" : value });
    setRouteSourcePreset(preset?.id ?? null);
    if (unsafe) emitNotice({ text: "接口地址与模型请填写公开配置，凭据仅填在 API 密钥栏。", error: true });
  }

  function enteredKey() {
    edit();
    const key = password.current?.value ?? "";
    if (key.length >= 8 && [...Object.values(activeRoute), profileName].some((value) => value.includes(key))) {
      clearKey();
      setProfileName("");
      setRoute(preset ? routeFromPreset(preset) : blankRoute);
      setRouteSourcePreset(preset?.id ?? null);
      emitNotice({ text: "已清空含密钥的线路输入，请分别填写公开配置与 API 密钥。", error: true });
      return;
    }
    setHasKey(Boolean(key.trim()));
  }

  function buildProviderPayload(): Selection | null {
    if (!flavor || (!preset && !flavor.allowCustomEndpoints)) return null;
    const key = password.current?.value ?? "";
    const effectiveBaseUrl = (preset ? preset.baseUrl : activeRoute.baseUrl).trim();
    const effectiveModel = activeRoute.model.trim();
    if (!effectiveBaseUrl || !effectiveModel || (!key.trim() && !reuseKey)) return null;
    clearKey();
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
      (["baseUrl", "model", "sonnetModel", "opusModel", "haikuModel", "subagentModel"] as const).some((field) =>
        unsafePublicField(field, publicValues[field] || "", key),
      )
    ) {
      setRoute(preset ? routeFromPreset(preset) : blankRoute);
      setRouteSourcePreset(preset?.id ?? null);
      emitNotice({ text: "请核对接口地址与模型，并将凭据单独填写在 API 密钥栏。", error: true });
      return null;
    }
    const wireProtocol =
      client === "antigravity" ? (preset ? (preset.wireProtocol ?? activeRoute.wireProtocol) : activeRoute.wireProtocol) : undefined;
    return {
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
    };
  }

  function companionPayload(payload: Selection): Selection {
    if (payload.kind !== "provider" || !payload.profileId) return payload;
    const { profileId: _, ...copy } = payload;
    return copy;
  }

  function sendStageProvider(): Promise<{
    primary: { confirmation: string; providerHost: string | null };
    synced?: { client: Client; confirmation: string };
    syncWarning?: string;
  }> | undefined {
    const payload = buildProviderPayload();
    if (!payload) return;
    const companion = syncTarget && syncEnabled ? syncTarget : null;
    if (!companion) {
      return stageConnectionProvider(client, payload).then((primary) => ({ primary }));
    }
    return Promise.allSettled([
      stageConnectionProvider(client, payload),
      stageConnectionProvider(companion, companionPayload(payload)),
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
          synced: { client: companion, confirmation: companionRes.value.confirmation },
        };
      }
      return {
        primary: primaryRes.value,
        syncWarning: operationError(companionRes.reason),
      };
    });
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
      const payload = buildProviderPayload();
      if (!payload) return;
      const companion = syncTarget && syncEnabled ? syncTarget : null;
      if (!companion) {
        return previewConnectionSwitch(client, payload).then((primary) => ({ primary }));
      }
      return Promise.allSettled([
        previewConnectionSwitch(client, payload),
        previewConnectionSwitch(companion, companionPayload(payload)),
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
    async (prepare: () => Promise<PreviewBundle> | undefined, commitOfficial?: () => Promise<void>) => {
      invalidate();
      emitNotice(null);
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
        if (commitOfficial && result.primary.from === "Provider" && result.primary.to === "Official" &&
            !result.primary.synchronizeHistory && !result.synced && !result.syncWarning) {
          await commitOfficial();
        } else {
          setPreview(result);
        }
      } catch (cause) {
        if (id !== generation.current) return;
        emitNotice({ text: operationError(cause), error: true });
        void readStatus();
      } finally {
        if (id === generation.current) setPhase(null);
      }
    },
    [invalidate, readStatus, emitNotice],
  );

  const activeFormMode: "provider" | "savedProvider" | null =
    canUseNew
        ? "provider"
        : status?.hasSavedProvider
          ? "savedProvider"
          : null;

  function requestPreview(target?: Selection["kind"]) {
    const resolvedTarget = target ?? activeFormMode ?? "official";
    if (pendingImport) importStage.current = "previewRequested";
    return showPreview(() => sendPreview(resolvedTarget));
  }

  function returnToOfficial(): Promise<void> {
    if (pendingImport || pending || status?.slot !== "Provider") return requestPreview("official");
    return showPreview(() => sendPreview("official"), () => apply("confirm", { directOfficial: true }));
  }

  async function switchProvider() {
    if (switchDisabledHint) return;
    return guardSwitch(() => activeFormMode === "provider"
      ? saveDirectProvider("switch")
      : requestPreview("savedProvider"));
  }

  async function saveDirectProvider(commitMode: "save" | "switch" = "save") {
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
      if (commitMode === "save") {
        const staged = await sendStageProvider();
        if (!staged) {
          if (id === generation.current) setPhase(null);
          return;
        }
        if (id !== generation.current) {
          release(staged.primary.confirmation);
          if (staged.synced) release(staged.synced.confirmation);
          return;
        }
        primaryConfirmation = staged.primary.confirmation;
        providerHost = staged.primary.providerHost ?? null;
        syncedClient = staged.synced?.client ?? null;
        syncWarning = staged.syncWarning ?? null;
        ticket.current = primaryConfirmation;
        syncTicket.current = staged.synced
          ? { client: staged.synced.client, confirmation: staged.synced.confirmation }
          : null;
      } else {
        const result = await sendPreview("provider");
        if (!result) {
          if (id === generation.current) setPhase(null);
          return;
        }
        if (id !== generation.current) {
          release(result.primary.confirmation);
          if (result.synced) release(result.synced.preview.confirmation);
          return;
        }
        primaryConfirmation = result.primary.confirmation;
        providerHost = result.primary.providerHost ?? null;
        syncedClient = result.synced?.client ?? null;
        syncWarning = result.syncWarning ?? null;
        ticket.current = primaryConfirmation;
        syncTicket.current = result.synced
          ? { client: result.synced.client, confirmation: result.synced.preview.confirmation }
          : null;
      }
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
            verifiedLatencyMs: report.latencyMs,
            companionPreviewWarning: syncWarning,
          });
        }
        return;
      }
      setPhase(null);
      setVerifyWarning({
        commitMode,
        clientName: clientNames[client],
        syncedClientName: syncedClient ? clientNames[syncedClient] : null,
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
        clientName: clientNames[client],
        syncedClientName: syncedClient ? clientNames[syncedClient] : null,
        providerHost,
        reason: operationError(cause),
        statusCode: null,
        authEvidence: null,
        syncWarning,
        saving: false,
      });
    }
  }

  // A plugin failure cannot undo the configuration that was just committed.
  async function ensureConfigPlugin(mode: "save" | "apply"): Promise<string> {
    if (pendingImport || !installPlugin || !plugin?.available || !canInstallPlugin) return "";
    if (mode === "save" && plugin.installed) return "";
    let step = "检查";
    try {
      setPluginProgress("正在检查插件…");
      const action = mode === "apply" ? await plugin.onInspect() : "install";
      if (action === "current") return "";
      if (action === "blocked") return "（当前版本暂不支持自动处理配置插件）";
      if (action !== "install" && action !== "update") throw new Error("未知的插件状态");
      step = action === "update" ? "更新" : "安装";
      if (await runningClient(client)) return `（客户端运行中，已跳过插件${step}）`;
      setPluginProgress(`正在${step}插件…`);
      if (await plugin.onInstall(action === "update")) return `，并已${step}配置插件`;
    } catch {
      // Do not echo raw plugin or process errors into the configuration panel.
    } finally {
      setPluginProgress(null);
    }
    return `（配置插件${step}未完成，可在「更多配置操作」中重试）`;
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
      if (companion) {
        try {
          await saveConnectionProvider(companion.client, companion.confirmation);
          companionSaved = companion.client;
        } catch (companionCause) {
          companionFailure = operationError(companionCause);
        }
      }
      const pluginSuffix = await ensureConfigPlugin("save");
      if (id === generation.current) {
        lastStatus.current = nextStatus;
        setStatus(nextStatus);
        const entries = await refreshProfiles();
        // Use the ID from this save, even when several profiles share a name and endpoint.
        const updated = entries?.find(entry => entry.id === (nextStatus.savedProfileId ?? profileId));
        if (id === generation.current) {
          setLastSavedId(updated && !updated.isActive ? updated.id : null);
          if (updated) {
            if (candidate) setCandidates(items => items.filter(item => item !== candidate));
            loadProfile(updated);
          }
        }
        const verifiedPrefix =
          opts?.verifiedLatencyMs != null ? `密钥验证通过（${opts.verifiedLatencyMs} ms），` : "";
        const switchHint = updated?.isActive ? "。"
          : updated ? "。当前线路未变，点击「应用配置」后生效。"
          : "。当前线路未变，请从列表中选择已保存的配置，再点击「应用配置」。";
        const result: Notice = companionSaved
          ? {
              text: `${verifiedPrefix}已保存 ${clientNames[client]}与 ${clientNames[companionSaved]} 的网关配置到系统凭据库${pluginSuffix}${switchHint}`,
            }
          : companionFailure && companion
            ? {
                text: `${verifiedPrefix}已保存 ${clientNames[client]} 网关配置到系统凭据库${pluginSuffix}，但 ${clientNames[companion.client]} 保存失败：${companionFailure}`,
                error: true,
              }
            : opts?.companionPreviewWarning && syncTarget
              ? {
                  text: `${verifiedPrefix}已保存 ${clientNames[client]} 网关配置到系统凭据库${pluginSuffix}，但 ${clientNames[syncTarget]} 预检未通过（${opts.companionPreviewWarning}）。`,
                  error: true,
                }
              : {
                  text: `${verifiedPrefix}已保存网关配置到系统凭据库${pluginSuffix}${switchHint}`,
                };
        if (id === generation.current && entries) emitNotice(result);
      }
      writeInFlight.current = false;
      window.dispatchEvent(new CustomEvent(switchCompleted, { detail: client }));
      if (companionSaved) {
        window.dispatchEvent(new CustomEvent(switchCompleted, { detail: companionSaved }));
      }
      onApplied?.();
    } catch (cause) {
      if (companion) release(companion.confirmation);
      writeInFlight.current = false;
      if (id === generation.current) {
        emitNotice({ text: operationError(cause), error: true });
        void readStatus();
      }
    } finally {
      if (id === generation.current) setPhase(null);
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

  async function apply(
    kind: "confirm" | "recover",
    opts?: { verifiedLatencyMs?: number | null; companionPreviewWarning?: string | null; directOfficial?: boolean },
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
      const pluginSuffix = kind === "confirm" && slot === "Provider" ? await ensureConfigPlugin("apply") : "";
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
        const savedAndApplied = kind === "confirm" && slot === "Provider" && !pendingImport && activeFormMode === "provider";
        if (savedAndApplied) {
          const entries = await refreshProfiles();
          if (id === generation.current) {
            const applied = entries?.find(entry => entry.isActive && (!selected || selected.id === entry.id));
            if (applied) {
              if (candidate) setCandidates(items => items.filter(item => item !== candidate));
              loadProfile(applied);
            }
          }
        } else {
          void refreshProfiles();
        }
        const appliedText = savedAndApplied ? "已保存并应用网关配置" : "已应用网关配置";
        const verifiedPrefix =
          opts?.verifiedLatencyMs != null ? `密钥验证通过（${opts.verifiedLatencyMs} ms），` : "";
        const result: Notice = companionApplied
          ? {
              text: `${verifiedPrefix}${clientNames[client]} 和 ${clientNames[companionApplied]} ${appliedText}${pluginSuffix}。`,
            }
          : companionFailure && companion
            ? {
                text: `${verifiedPrefix}${clientNames[client]} ${appliedText}${pluginSuffix}，但 ${clientNames[companion.client]} 同步失败。${companionFailure} 可在「${clientNames[companion.client]}」标签单独重试。`,
                error: true,
              }
            : opts?.companionPreviewWarning && syncTarget
              ? {
                  text: `${verifiedPrefix}${clientNames[client]} ${appliedText}${pluginSuffix}，但 ${clientNames[syncTarget]} 预检未通过（${opts.companionPreviewWarning}），可在「${clientNames[syncTarget]}」标签单独处理。`,
                  error: true,
                }
              : {
                  text:
                    slot === "Official" && !pendingImport
                      ? (kind === "recover" ? "恢复完成，当前使用原有配置。" : "已还原连接配置。")
                      : kind === "recover"
                        ? `恢复完成，当前槽位为${slotNames[slot]}。`
                        : pendingImport
                          ? `${verifiedPrefix}已切换至${slotNames[slot]}${pluginSuffix}。`
                          : `${verifiedPrefix}${appliedText}${pluginSuffix}。`,
                };
        if (id === generation.current) {
          if (pendingImport) finishImport(result);
          else emitNotice(result);
        }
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
        // A process may start between preview and commit. The backend consumes
        // the receipt even on failure. Never replay that receipt or a manual key.
        const target = processTargetForClient(client);
        if (kind === "confirm" && !pendingImport && target && errorCodeOf(cause) === "process_running") {
          const retry = opts?.directOfficial ? returnToOfficial
            : opts && selected && retrySavedSwitch.current ? () => saveDirectProvider("switch") : undefined;
          setExitPrompt({
            client: target, clientName: clientNames[client], installRoot: null, processes: [],
            actionLabel: restoring ? "还原连接配置" : "应用配置", generation: id, closing: false,
            mode: retry ? "continue" : "close-only",
            retry,
          });
        } else if (pendingImport)
          finishImport({ text: `${operationError(cause)} 如需继续导入，请重新打开链接。`, error: true });
        else {
          emitNotice({ text: operationError(cause), error: true });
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
  const gatewayActive = status?.slot === "Provider" && !pending && !statusError;
  const showSwitchToGateway = !pendingImport && !statusError && !pending &&
    (status?.slot === "Official" || status?.slot === "Provider");
  const isPendingProfile = (entry: SavedProfile) => !entry.isActive &&
    ((gatewayActive && entry.hasPendingChanges) || entry.id === lastSavedId);
  const saved = selected?.profile;
  const unsavedChanges = !saved || hasKey || !reuseKey ||
    (profileName.trim() !== "" && profileName.trim() !== selected.name) ||
    activeRoute.model.trim() !== saved.model ||
    (client === "antigravity" && (preset?.wireProtocol ?? activeRoute.wireProtocol) !== (saved.wire_protocol ?? "openai")) ||
    activeRoute.sonnetModel.trim() !== (saved.sonnet_model ?? "") ||
    activeRoute.opusModel.trim() !== (saved.opus_model ?? "") ||
    activeRoute.haikuModel.trim() !== (saved.haiku_model ?? "") ||
    activeRoute.subagentModel.trim() !== (saved.subagent_model ?? "");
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
      label: "无损还原",
      description: "撤销工作台对连接配置的修改，保留已保存的网关配置",
      onSelect: () => switchAction.run(() => guardSwitch(returnToOfficial, "还原连接配置")),
    });
  }
  if (showImports) {
    if (canUseNew) {
      moreItems.push({
        id: "sync-profiles", label: "同步已有配置", group: "import", opensDialog: true,
        onSelect: () => setImportDialog("sync"),
      });
    }
    moreItems.push({
      id: "cc-switch-import", label: "CC Switch 配置导入", group: "import", opensDialog: true,
      description: "设置如何打开 CC Switch 链接，或手动导入配置",
      onSelect: () => setImportDialog("ccSwitch"),
    });
  }
  if (showPlugin) {
    moreItems.push(
      { id: "install", label: "插件安装", disabled: !canInstallPlugin || plugin.installed, onSelect: () => pluginAction.run(plugin.onInstall) },
      { id: "update", label: "插件更新", disabled: !canInstallPlugin || !plugin.installed, onSelect: () => pluginAction.run(plugin.onInstall) },
      { id: "remove", label: "插件卸载", disabled: !plugin.supported || !plugin.installed, onSelect: () => pluginAction.run(async () => {
        // The actual removal may be deferred while the user closes the client.
        setInstallPlugin(false);
        await plugin.onRemove();
      }) },
    );
  }
  const showModeSelector = Boolean(
    (profiles.length > 0 || candidates.length > 0) &&
      canUseNew &&
      !pending &&
      !pendingImport &&
      !statusError,
  );

  const hasEffectiveBaseUrl = Boolean((preset ? preset.baseUrl : activeRoute.baseUrl).trim());
  const hasEffectiveModel = Boolean(activeRoute.model.trim());

  const canPreview = pendingImport
    ? pendingImport.kind !== "provider" || hasKey
    : activeFormMode === "provider"
      ? canUseNew && (hasKey || reuseKey) && hasEffectiveBaseUrl && hasEffectiveModel
      : activeFormMode === "savedProvider"
        ? Boolean(status?.hasSavedProvider)
        : false;

  const previewDisabledHint = pendingImport
    ? pendingImport.kind === "provider" && !hasKey
      ? "请输入 API 密钥后预览变更"
      : null
    : activeFormMode === "provider" && canUseNew
      ? !hasEffectiveBaseUrl && !hasEffectiveModel && !hasKey
        ? "请填写接口地址、默认模型与 API 密钥"
        : !hasEffectiveBaseUrl
          ? "请填写 HTTPS 接口地址"
          : !hasEffectiveModel
            ? "请填写默认模型"
            : !hasKey && !reuseKey
              ? selected && syncEnabled ? "同步到其他客户端需重新输入 API 密钥" : "请输入 API 密钥"
              : null
      : null;

  // Only editions without an editable form can switch via an implicit saved route.
  // An incomplete "新建" form must never resolve to a different, staged profile.
  function switchBlockReason() {
    if (activeFormMode !== "provider") {
      return canPreview && (!gatewayActive || status?.hasStagedProvider) ? null : "没有可应用的网关配置";
    }
    if (selected && privacyMode && (isPendingProfile(selected) || unsavedChanges)) return "请关闭隐私模式后再应用配置";
    if (gatewayActive && selected?.isActive && !unsavedChanges) return "当前配置已生效";
    return canPreview ? null : previewDisabledHint ?? "请先选择或填写完整配置";
  }
  const switchDisabledHint = switchBlockReason();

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
        ? "原有配置"
        : status?.slot === "Provider"
          ? "网关配置"
          : status
            ? "外部配置未识别"
            : "检测中…";

  const activeProfile = gatewayActive ? profiles.find(item => item.isActive) : undefined;
  const pendingEdit = profiles.find(item => item.hasPendingChanges);
  const balanceEnabled = balanceSupported && !pendingImport && !pending && !statusError &&
    (gatewayActive || status?.slot === "Official");
  // A gateway still uses its previous revision while edits are pending. On
  // official, prefer the user's explicit selection over a matching preset.
  // Saving an external draft is not consent to query its balance.
  const presetOrigin = balanceOrigin(preset?.baseUrl ?? presets[0]?.baseUrl ?? "");
  const balanceProfile = gatewayActive ? activeProfile ?? pendingEdit
    : selected ?? (presetOrigin && profiles.find(entry =>
      !deferredBalanceIds.has(entry.id) && balanceOrigin(entry.profile.base_url) === presetOrigin));
  const appliedText = !gatewayActive ? null
    : privacyMode ? "生效中 · 已隐藏"
    : activeProfile ? "生效中 · " + activeProfile.name
    : pendingEdit ? "生效中 · " + pendingEdit.name + "（修改未应用）"
    : status.activeModel ? "当前模型 · " + status.activeModel + "（未匹配保存项）"
    : null;
  const statusTitle =
    status?.slot === "Official" && !pending && !statusError
      ? "当前使用客户端原有配置，登录状态以客户端为准"
      : undefined;

  // Keep the same space while revalidating the saved profile, without retaining its sensitive DOM.
  const concealBalance = privacyMode || !balanceVisible || !profilesReady || mutating;
  const showBalanceOwner = !concealBalance && !balanceMasked;
  const balance = balanceEnabled && balanceClient && balanceProfile && (
    concealBalance ? (
      <span className="connection-balance-slot connection-balance-muted">
        <span className="connection-balance-value">余额已隐藏</span>
        <span aria-hidden="true"><EyeIcon /></span>
        <span aria-hidden="true"><RefreshIcon /></span>
      </span>
    ) : (
      <>
        {!gatewayActive && showBalanceOwner && <span className="connection-balance-owner" title={balanceProfile.name}>
          {balanceProfile.name}
        </span>}
        <ProfileBalance
          key={JSON.stringify([client, status?.slot, balanceProfile.id, balanceProfile.hasPendingChanges,
            balanceProfile.keyHint, balanceProfile.profile.base_url])}
          client={balanceClient} id={balanceProfile.id} name={balanceProfile.name}
          masked={balanceMasked} onMask={setBalanceMasked}
        />
      </>
    )
  );
  const profileHeading = (
    <div className="connection-profile-heading">
      {activeFormMode === "provider" && <label htmlFor="connection-profile-name">配置名称（可选）</label>}
      {appliedText && (activeFormMode === "provider" || showBalanceOwner) && (
        <span className="connection-applied" title={appliedText} aria-live="polite">
          {appliedText}
        </span>
      )}
      {balance}
    </div>
  );

  const bodyContent = (
    <>
      {os === "macos" && client === "claude-desktop" && (
        <p className="inline-tip">在 Mac 上切换 Claude Desktop 线路时，官方和第三方模式各自保留 Code 会话历史，不会自动同步。请切回原模式查看原有会话。</p>
      )}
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
                <BusyButton busyKey={busyKey} className="btn" disabled={mutating} onAction={() => guardSwitch(() => requestPreview("official"), "还原连接配置")}>
                  预览还原配置
                </BusyButton>
              )}
            </div>
          )}
        </div>
      ) : (
        <>
          {activeFormMode !== "provider" && balance && profileHeading}
          {activeFormMode === "provider" && flavor && canUseNew && (
            <>
            <div className="field">
              {profileHeading}
              <input id="connection-profile-name" autoComplete="off" maxLength={120}
                placeholder={privacyMode ? "已隐藏" : "留空时使用接口域名和模型"}
                disabled={mutating || privacyMode} value={privacyMode ? "" : profileName}
                onChange={(event) => {
                  edit();
                  const name = event.target.value;
                  if (unsafePublicField("model", name, password.current?.value ?? "")) {
                    setProfileName("");
                    emitNotice({ text: "配置名称不能包含密钥。", error: true });
                  } else {
                    setProfileName(name);
                  }
                }} />
            </div>
            <ProviderFields
              client={client}
              flavor={flavor}
              presetId={presetId}
              onPreset={(value) => {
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
              }}
              route={activeRoute}
              onField={changeRoute}
              password={password}
              hasKey={hasKey}
              onKeyInput={enteredKey}
              savedKeyHint={reuseKey ? selected?.keyHint ?? null : null}
              privacyMode={privacyMode}
              disabled={mutating}
            />
            </>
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
            useOriginalConfigLabel={!pendingImport}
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
              {clientNames[syncTarget]} 预检未通过（{preview.syncWarning}），本次仅向 {clientNames[client]} 应用配置。
              可稍后在「{clientNames[syncTarget]}」标签单独处理。
            </p>
          )}
          <div className="card-actions">
            <BusyButton busyKey={busyKey} className="btn btn-primary step-cta-btn" onAction={() => guardSwitch(() => apply("confirm"))}>
              {pendingImport ? "确认切换" : preview.primary.to === "Official" ? "确认还原" : "确认应用"}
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
              disabled={mutating || !canPreview || phase !== null}
              title={(!canPreview && phase === null && previewDisabledHint) || undefined}
              onAction={() => handlePrimaryAction()}
            >
              {pendingImport || activeFormMode !== "provider"
                ? phase === "preview"
                  ? "正在预览…"
                  : pendingImport && phase === "confirm"
                    ? "正在切换…"
                    : "预览变更"
                : phase === "preview"
                  ? "准备配置…"
                  : phase === "verify"
                    ? "正在验证密钥…"
                    : phase === "save"
                      ? "正在保存…"
                      : "保存配置"}
            </BusyButton>
            {selected && activeFormMode === "provider" && flavor && canUseNew && !pendingImport && !pending && (
              <>
                <button
                  type="button"
                  className="btn step-inline-btn"
                  disabled={mutating || phase !== null || privacyMode}
                  onClick={() => confirmDelete ? void removeProfile() : setConfirmDelete(true)}
                >
                  {confirmDelete ? "确认从列表删除" : "删除配置"}
                </button>
                {confirmDelete && (
                  <button type="button" className="btn step-inline-btn" onClick={() => setConfirmDelete(false)}>
                    取消删除
                  </button>
                )}
              </>
            )}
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
      <div className="connection-toolbar" ref={toolbarRef}>
        <div className="connection-toolbar-left">
          {headerPrefix}
          {clientSelector}
          <span role="status" className={`status-badge ${statusPillClass}`} title={statusTitle}>
            {statusLabel}
          </span>
          {showPlugin && (
            <span className="connection-plugin-inline" ref={plugin.focusRef} tabIndex={-1}
              role="group" aria-label="配置插件" aria-busy={pluginAction.pending || Boolean(pluginProgress)}>
              {pluginProgress ? (
                <span role="status" className="connection-plugin-badge">{pluginProgress}</span>
              ) : (
                <span className="connection-plugin-badge" title={canInstallPlugin
                  ? `可在「更多配置操作」中管理插件。自动更新已${installPlugin ? "开启" : "关闭"}，可在「高级工具」中调整。`
                  : pluginHint}>
                  {!plugin.installed ? "配置插件未安装" : plugin.status === "outdated" ? "配置插件可更新"
                    : plugin.status === "damaged" ? "配置插件需修复" : "配置插件已安装"}
                </span>
              )}
              {!canInstallPlugin && <span className="inline-tip">{pluginHint}</span>}
              {pluginAction.pending && <span role="status" className="inline-tip">正在处理插件…</span>}
            </span>
          )}
        </div>
        {(showModeSelector ||
          moreItems.length > 0 ||
          showSwitchToGateway ||
          headerActions ||
          !embedded ||
          Boolean(pendingImport) ||
          statusError ||
          pending) && (
          <div className="connection-status-actions">
            {showModeSelector && (
              <Select
                id="connection-mode"
                ariaLabel="已保存的配置列表"
                size="sm"
                className="connection-mode-select"
                disabled={mutating || phase !== null}
                value={candidate ? `draft:${candidates.indexOf(candidate)}` : selected?.id ?? "provider"}
                options={[
                  { value: "provider", label: "新建" },
                  ...candidates.map((draft, index) => ({
                    value: `draft:${index}`,
                    label: privacyMode ? `同步配置 ${index + 1}` : `${draft.base_url.replace(/^https:\/\//, "")} · ${draft.model}`,
                    badge: "待补密钥",
                  })),
                  ...profiles.map((entry, index) => ({
                    value: entry.id,
                    label: privacyMode ? "配置 " + (index + 1) : entry.name,
                    badge: entry === activeProfile ? "生效中" : isPendingProfile(entry) ? "待应用" : undefined,
                  })),
                ]}
                onChange={chooseProfile}
              />
            )}
            {showSwitchToGateway && (
              <BusyButton
                busyKey={busyKey}
                className="btn step-inline-btn"
                disabled={mutating || phase !== null || Boolean(switchDisabledHint)}
                title={switchDisabledHint ?? (activeFormMode === "provider" && unsavedChanges
                  ? "验证通过后自动保存并应用配置"
                  : selected ? "验证并应用所选配置" : "应用网关配置")}
                onAction={switchProvider}
              >
                {phase === "confirm" ? "正在应用…" : "应用配置"}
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
            {moreItems.length > 0 && (
              <StepMoreMenu
                ariaLabel="更多配置操作"
                triggerRef={moreTrigger}
                disabled={mutating || phase !== null || switchAction.pending || moreItems.every(item => item.disabled)}
                items={moreItems}
              />
            )}
          </div>
        )}
      </div>
      {indentBody ? <div className="connection-embedded-body">{bodyContent}</div> : bodyContent}
      {canImport && canUseNew && importDialog === "sync" && (
        <SyncProfilesDialog
          trigger={moreTrigger}
          onClose={closeImportDialog}
          client={client}
          clientName={clientNames[client]}
          onSync={syncProfiles}
        />
      )}
      {canImport && importDialog === "ccSwitch" && (
        <CcSwitchImportDialog
          trigger={moreTrigger}
          onClose={closeImportDialog}
          client={client}
          onImported={ids => void syncProfiles([], ids, false)}
        />
      )}
      <RunningProcessDialog
        prompt={exitPrompt}
        onCancel={() => { if (!closing.current) setExitPrompt(null); }}
        onConfirm={closeAndContinue}
      />
      <ConnectionVerifyDialog
        warning={verifyWarning}
        privacyMode={privacyMode}
        onCancel={invalidate}
        onConfirm={() => {
          if (!verifyWarning) return;
          if (!ticket.current || writeInFlight.current) {
            invalidate();
            const action = verifyWarning.commitMode === "save" ? "保存配置" : "应用配置";
            emitNotice({ text: `验证已失效，请重新输入 API 密钥，再点击「${action}」。`, error: true });
            return;
          }
          const companionWarn = verifyWarning?.syncWarning ?? null;
          setVerifyWarning((w) => (w ? { ...w, saving: true } : null));
          if (verifyWarning.commitMode === "save") {
            void saveOnly({ companionPreviewWarning: companionWarn });
          } else {
            void apply("confirm", { companionPreviewWarning: companionWarn });
          }
        }}
      />
    </>
  );
}
