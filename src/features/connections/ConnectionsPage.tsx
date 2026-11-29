import { useCallback, useEffect, useRef, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import {
  confirmConnectionSwitch, discardConnectionPreview, getConnectionStatus, isTauriRuntime,
  previewConnectionImport, previewConnectionSwitch, recoverConnectionSwitch, type PendingConnectionImport,
} from "../../shared/ipc";
import { ApiKeyField, blankRoute, ProviderFields, type Client, type Flavor, type RouteFields, type Selection } from "./ProviderFields";
import { useFlavor } from "../../app/FlavorContext";
import "./connections.css";

type Status = Awaited<ReturnType<typeof getConnectionStatus>>;
type Preview = Awaited<ReturnType<typeof previewConnectionSwitch>>;
type SwitchImport = PendingConnectionImport & { kind: Exclude<PendingConnectionImport["kind"], "portalStatus"> };
function isSwitchImport(request: PageProps["pendingImport"]): request is SwitchImport {
  return !!request && request.kind !== "portalStatus";
}
type PageProps = {
  privacyMode: boolean;
  onApplied?: () => void;
  pendingImport?: PendingConnectionImport | null;
  onDismissImport?: (id: string) => void;
  onBeginImportConfirm?: (id: string) => void;
};
type Notice = { text: string; error?: boolean };
const clientNames: Record<Client, string> = { codex: "Codex Desktop / CLI", "claude-code": "Claude Code", "claude-desktop": "Claude Desktop" };
const slotNames = { Official: "官方订阅", Provider: "第三方 API" };
const importTargets = { official: "官方订阅", savedProvider: "已保存的 API 线路", provider: "服务商 API" };
const actions = { Create: "新建", Update: "修改", Remove: "删除" };
const switchCompleted = "cca:connection-switch-completed";

// IPC messages can include operating-system diagnostics. Only the stable error code
// participates in the UI. Raw errors, requests and confirmation tickets stay off screen.
function operationError(cause: unknown): string {
  let data = cause;
  if (typeof data === "string") {
    try { data = JSON.parse(data); } catch { data = null; }
  }
  const code = data && typeof data === "object" && "code" in data ? data.code : null;
  switch (code) {
    case "process_running": return "请完全退出目标客户端及其命令行进程后重试。";
    case "operation_busy": return "客户端配置正被其他操作使用，请稍后重试。";
    case "operation_cancelled": return "操作已取消。";
    case "permission": return "无法访问本机配置或凭据库，请核对权限后重试。";
    case "unsafe_path": return "客户端配置位置未通过安全检查，请核对本机配置目录。";
    case "manual_review_required": return "客户端存在未决或冲突的配置，请核对状态后恢复。";
    case "precondition_failed": return "请核对服务商授权、配置和凭据，然后重新预览。";
    default: return "本次操作未完成，请核对客户端状态后重试。";
  }
}

function unsafePublicField(field: keyof RouteFields, value: string, key: string): boolean {
  if (key && (value === key || (key.length >= 4 && value.includes(key)))) return true;
  if (/\b(?:sk[-_][\w-]{8,}|gh[pousr]_[\w-]{16,}|eyJ[\w-]+\.eyJ[\w-]+\.|(?:Bearer|Basic)\s+\S+)/i.test(value)) return true;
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
  return <section className="card connection-layout">
    <header className="card-header"><h2 className="card-title">客户端连接</h2></header>
    {isTauriRuntime() ? <DesktopConnectionsPage {...props} /> :
      <p className="brand-sub">请在 CCA-App-Manager 桌面应用中打开此页，以预览、切换或恢复本机连接。</p>}
  </section>;
}

function DesktopConnectionsPage({ privacyMode, onApplied, pendingImport: request, onDismissImport, onBeginImportConfirm }: PageProps) {
  const pendingImport = isSwitchImport(request) ? request : null;
  const [client, setClient] = useState<Client>("codex");
  const [importResult, setImportResult] = useState<Notice | null>(null);
  const { flavor, failed: loadError, retry } = useFlavor();
  const finishImport = useCallback((result: Notice | null = null) => {
    if (!pendingImport) return;
    if (pendingImport.client) setClient(pendingImport.client);
    setImportResult(result);
    onDismissImport?.(pendingImport.id);
  }, [pendingImport, onDismissImport]);
  const selectedClient = pendingImport?.client ?? client;
  if (pendingImport && (pendingImport.kind === "rejected" || !pendingImport.client)) {
    return <div className="banner" role="alert">
      <p>外部连接请求无效或未获此发行版授权。</p>
      <button type="button" className="btn" onClick={() => finishImport()}>关闭导入</button>
    </div>;
  }
  return <>
    {!pendingImport && <div className="field">
      <label htmlFor="connection-client">客户端</label>
      <select id="connection-client" value={client} onChange={(e) => { setImportResult(null); setClient(e.target.value as Client); }}>
        {Object.entries(clientNames).map(([id, name]) => <option key={id} value={id}>{name}</option>)}
      </select>
    </div>}
    {!pendingImport && loadError && <div className="banner" data-level="warning" role="status">
      未读取到发行版的服务商线路。 <button type="button" className="btn"
        onClick={retry}>重新读取线路</button>
    </div>}
    <ConnectionPanel key={pendingImport?.id ?? selectedClient} client={selectedClient} flavor={flavor} privacyMode={privacyMode}
      onApplied={onApplied} pendingImport={pendingImport} finishImport={finishImport} onBeginImportConfirm={onBeginImportConfirm}
      initialNotice={pendingImport ? null : importResult} />
  </>;
}

type PanelProps = Pick<PageProps, "privacyMode" | "onApplied" | "onBeginImportConfirm"> & {
  pendingImport: SwitchImport | null;
  client: Client; flavor: Flavor | null; initialNotice: Notice | null; finishImport: (result?: Notice | null) => void;
};
function ConnectionPanel({ client, flavor, privacyMode, onApplied, pendingImport, finishImport, onBeginImportConfirm, initialNotice }: PanelProps) {
  const [status, setStatus] = useState<Status | null>(null);
  const [statusError, setStatusError] = useState(false);
  const [mode, setMode] = useState<Selection["kind"]>("official");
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
  const canUseNew = Boolean(flavor && (flavor.allowCustomEndpoints || flavor.presets.length));
  const presetId = chosenPreset ?? flavor?.defaultPresetId ?? (flavor?.allowCustomEndpoints ? "" : flavor?.presets[0]?.id ?? "");
  const preset = flavor?.presets.find((p) => p.id === presetId);
  const pending = status?.recoveryPending === true;
  const busyKey = `ConnectionSwitch:${client}`;

  const clearKey = useCallback(() => {
    if (password.current) password.current.value = "";
    setHasKey(false);
  }, []);

  const invalidate = useCallback(() => {
    generation.current += 1;
    release(ticket.current);
    ticket.current = null;
    setPreview(null);
    setPhase((p) => p === "preview" ? null : p);
  }, []);

  const readStatus = useCallback(async () => {
    if (writeInFlight.current) return;
    const id = ++readId.current;
    try {
      const result = await getConnectionStatus(client);
      if (id !== readId.current) return;
      const prior = lastStatus.current;
      const recoveryChanged = result.recoveryPending !== (prior?.recoveryPending ?? false)
        || (result.recoveryPending && prior?.canReturnOfficial === true && !result.canReturnOfficial);
      if (recoveryChanged || (prior && (result.slot !== prior.slot || result.hasSavedProvider !== prior.hasSavedProvider))) {
        invalidate();
        clearKey();
        if (pendingImport && importStage.current === "previewRequested") {
          // Native discard also consumes the import associated with the preview.
          finishImport({ text: "客户端状态已变化，原预览已失效。请重新打开链接查看最新变更。" });
          return;
        }
      }
      lastStatus.current = result;
      setStatus(result);
      setStatusError(false);
      if (!result.hasSavedProvider) setMode((old) => old === "savedProvider" ? "official" : old);
    } catch {
      if (id !== readId.current) return;
      setStatusError(true);
    }
  }, [client, clearKey, invalidate, pendingImport, finishImport]);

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
    if (unsafe) setNotice({ text: "接口地址与模型请使用公开配置。凭据仅在 API 密钥栏填写。", error: true });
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
      if ((Object.keys(blankRoute) as Array<keyof RouteFields>).some((field) => unsafePublicField(field, source[field] || "", key))) {
        if (!preset) setRoute(blankRoute);
        setNotice({ text: "请核对接口地址与模型，并将凭据单独填写在 API 密钥栏。", error: true });
        return;
      }
      return previewConnectionSwitch(client, {
        kind: "provider", baseUrl: source.baseUrl.trim(), model: source.model.trim(), apiKey: key,
        sonnetModel: source.sonnetModel || undefined, opusModel: source.opusModel || undefined,
        haikuModel: source.haikuModel || undefined, subagentModel: source.subagentModel || undefined,
      });
    }
    return previewConnectionSwitch(client, { kind: target });
  }

  const showPreview = useCallback(async (prepare: () => Promise<Preview> | undefined) => {
    invalidate();
    setNotice(null);
    const id = generation.current;
    setPhase("preview");
    try {
      const result = await prepare();
      if (!result) return;
      if (id !== generation.current) { release(result.confirmation); return; }
      ticket.current = result.confirmation;
      setPreview(result);
    } catch (cause) {
      if (id !== generation.current) return;
      setNotice({ text: operationError(cause), error: true });
      void readStatus();
    } finally {
      if (id === generation.current) setPhase(null);
    }
  }, [invalidate, readStatus]);

  function requestPreview(target = mode) {
    if (pendingImport) importStage.current = "previewRequested";
    return showPreview(() => sendPreview(target));
  }

  const allowPreview = !pending || Boolean(status?.canReturnOfficial && pendingImport?.kind === "official");
  const autoPreviewId = pendingImport?.previewOnOpen && pendingImport.kind === "official" && client === "codex"
    && status && !statusError && allowPreview ? pendingImport.id : null;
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
      const slot = kind === "recover" ? await recoverConnectionSwitch(client) : await confirmConnectionSwitch(client, confirmation!);
      if (id === generation.current) {
        const current = { slot, hasSavedProvider: slot === "Provider" || Boolean(lastStatus.current?.hasSavedProvider), recoveryPending: false, canReturnOfficial: false };
        lastStatus.current = current;
        setStatus(current);
        const result = { text: kind === "recover" ? `恢复完成，当前槽位为${slotNames[slot]}。` : `已切换至${slotNames[slot]}。` };
        if (pendingImport) finishImport(result);
        else setNotice(result);
      }
      writeInFlight.current = false;
      window.dispatchEvent(new CustomEvent(switchCompleted, { detail: client }));
      onApplied?.();
    } catch (cause) {
      writeInFlight.current = false;
      if (id === generation.current) {
        if (pendingImport) finishImport({ text: `${operationError(cause)} 如需继续导入，请重新打开链接。`, error: true });
        else {
          setNotice({ text: operationError(cause), error: true });
          void readStatus();
        }
      }
    } finally {
      if (id === generation.current) setPhase(null);
    }
  }

  const canPreview = pendingImport ? pendingImport.kind !== "provider" || hasKey
    : mode === "provider" ? canUseNew && hasKey && Boolean(preset || (route.baseUrl.trim() && route.model.trim()))
    : mode === "savedProvider" ? Boolean(status?.hasSavedProvider) : true;
  return <>
    <div className="card-header">
      <span role="status">{pending ? "上次切换需要恢复" : statusError ? "无法读取槽位状态" : status?.slot ? `当前槽位 · ${slotNames[status.slot]}` :
        status ? "当前槽位尚未识别" : "正在读取槽位…"}</span>
      <BusyButton busyKey={`ConnectionStatus:${client}`} className="btn" disabled={mutating} onAction={readStatus}>刷新状态</BusyButton>
    </div>
    {pendingImport && pendingImport.kind !== "rejected" ? <div className="connection-diff banner" aria-label="外部连接请求">
      <strong>外部连接请求</strong>
      <span>{clientNames[client]} · {importTargets[pendingImport.kind]}</span>
      {pendingImport.providerHost && !preview && <span>目标主机　{privacyMode ? "已隐藏" : pendingImport.providerHost}</span>}
      {pendingImport.kind === "provider" && !pendingImport.providerHost && !preview &&
        <span>请在变更预览中核对目标主机。预览只读取本机配置。</span>}
      {!allowPreview && <p>请关闭导入，先处理上次未完成的切换。</p>}
      {allowPreview && pendingImport.kind === "provider" && !preview && !mutating &&
        <ApiKeyField password={password} onKeyInput={enteredKey} disabled={phase === "preview"} />}
      {!preview && <button type="button" className="btn" disabled={mutating} onClick={() => finishImport()}>关闭导入</button>}
    </div> : pending ? <div className="connection-diff banner" data-level="warning">
      <strong>恢复上次切换</strong>
      <span>请先完全退出{clientNames[client]}，再恢复配置与历史记录。</span>
      {!preview && <div className="card-actions"><BusyButton busyKey={busyKey} className="btn btn-primary"
        disabled={mutating} onAction={() => apply("recover")}>{phase === "recover" ? "正在恢复…" : "恢复未完成的切换"}</BusyButton>
        {status?.canReturnOfficial && <BusyButton busyKey={busyKey} className="btn"
          disabled={mutating} onAction={() => requestPreview("official")}>预览切回官方</BusyButton>}
      </div>}
    </div> : <>
      <div className="field">
        <label htmlFor="connection-mode">目标槽位</label>
        <select id="connection-mode" disabled={mutating} value={mode} onChange={(e) => { edit(true); setMode(e.target.value as Selection["kind"]); }}>
          <option value="official">官方订阅</option>
          {status?.hasSavedProvider && <option value="savedProvider">已保存的 API 线路</option>}
          {canUseNew && <option value="provider">配置服务商 API</option>}
        </select>
      </div>
      {mode === "provider" && flavor && canUseNew && <ProviderFields client={client} flavor={flavor}
        presetId={presetId} onPreset={(value) => { edit(true); setChosenPreset(value); }}
        route={route} onField={changeRoute}
        password={password} onKeyInput={enteredKey}
        privacyMode={privacyMode} disabled={mutating} />}
      {!canUseNew && flavor && <div className="brand-sub">本发行版未配置可新增的服务商线路。</div>}
    </>}
    {preview ? <div className="connection-diff banner" aria-label="变更预览">
        <h3>变更预览</h3>
        <div>{clientNames[client]} · {slotNames[preview.from]} → {slotNames[preview.to]}</div>
        {preview.providerHost && <div>目标主机　{privacyMode ? "已隐藏" : preview.providerHost}</div>}
        {preview.files.length > 0 ? <table className="audit-table">
          <thead><tr><th>文件</th><th>变更</th><th>影响字段</th></tr></thead>
          <tbody>{preview.files.map(([file, action]) => <tr key={file}>
            <td className="mono">{file}</td><td>{actions[action]}</td>
            <td className="mono">{preview.fields.filter((change) => change.file === file).map((change) => change.field).join("、") || "—"}</td>
          </tr>)}</tbody>
        </table> : <p className="brand-sub">配置文件无需改动。</p>}
        {preview.synchronizeHistory && <div>将同步本机 Codex 会话与归档历史。</div>}
        <p className="brand-sub">请完全退出目标客户端后确认切换。</p>
        <div className="card-actions">
          <BusyButton busyKey={busyKey} className="btn btn-primary" onAction={() => apply("confirm")}>确认切换</BusyButton>
          <button type="button" className="btn" onClick={() => pendingImport ? finishImport() : edit(true)}>取消预览</button>
        </div>
      </div> : allowPreview && <div className="card-actions"><BusyButton busyKey={busyKey} className="btn btn-primary"
        disabled={!canPreview || phase !== null} onAction={() => requestPreview()}>{phase === "preview" ? "正在预览…" : phase === "confirm" ? "正在切换…" : "预览变更"}</BusyButton>
        {phase === "preview" && !pendingImport && <button type="button" className="btn" onClick={() => edit(true)}>取消预览</button>}
      </div>}
    {notice && <div role={notice.error ? "alert" : "status"} className="banner" data-level={notice.error ? "error" : "info"}>{notice.text}</div>}
  </>;
}
