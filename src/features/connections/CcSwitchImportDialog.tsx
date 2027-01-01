import { useEffect, useId, useState, type RefObject } from "react";
import { useBusyAction } from "../../shared/BusyButton";
import {
  getCcSwitchDefaultStatus, getCcSwitchImportEnabled, importProvidedProfile,
  openCcSwitchDefaultApps, queueCcSwitchImport, setCcSwitchImportEnabled,
} from "../../shared/ipc";
import { errorCodeOf } from "./operationError";
import { parseCcSwitchProvider } from "./ccSwitchProvider";
import { candidateConflict, ccSwitchImportDisabled, useCcSwitchAppName } from "./CcSwitchImportWarning";
import { CC_SWITCH_IMPORT_PREFIX } from "./clientIdentity";
import { ModalDialog } from "../../ui/ModalDialog";
import { parseProvidedProfiles, providedClient, providedClientName } from "./providedProfiles";
import type { Client } from "./ProviderFields";
import { useTransientSecretInput } from "./useTransientSecretInput";

type ImportPreference = "loading" | "unavailable" | "off" | "on" | "revoked";

export function CcSwitchImportDialog({ client, onImported, trigger, onClose }: {
  client: Client;
  onImported?: (ids: string[]) => void;
  trigger: RefObject<HTMLButtonElement | null>;
  onClose: () => void;
}) {
  const hintId = useId();
  const appName = useCcSwitchAppName();
  const { pending, run } = useBusyAction("connections:ccSwitchImport");
  const [preference, setPreference] = useState<ImportPreference>("loading");
  const enabled = preference === "on";
  const revoked = preference === "revoked";
  const ready = preference !== "loading" && preference !== "unavailable";
  const [isDefault, setIsDefault] = useState<boolean | null | "checking" | "unknown">("checking");
  const [error, setError] = useState<string | null>(null);
  const { inputRef: link, bindInput: bindLink, clearInput: clearLink } = useTransientSecretInput();

  // A previous dialog may still be saving. Read once it finishes, never on menu open.
  useEffect(() => {
    if (preference !== "loading" || pending) return;
    let current = true;
    queueMicrotask(async () => {
      if (!current) return;
      try {
        const value = await getCcSwitchImportEnabled();
        if (current) setPreference(value ? "on" : "off");
      } catch {
        if (current) setPreference("unavailable");
      }
    });
    return () => { current = false; };
  }, [preference, pending]);

  // Opening Settings is not a grant. Recheck the OS choice when the user returns.
  useEffect(() => {
    let request = 0;
    async function refreshDefault() {
      const current = ++request;
      try {
        const value = await getCcSwitchDefaultStatus();
        if (current === request) setIsDefault(value ?? null);
      } catch {
        if (current === request) setIsDefault("unknown");
      }
    }
    void refreshDefault();
    window.addEventListener("focus", refreshDefault);
    return () => {
      request++;
      window.removeEventListener("focus", refreshDefault);
    };
  }, [revoked]);

  async function chooseDefault() {
    clearLink();
    setError(null);
    try {
      await openCcSwitchDefaultApps();
    } catch (cause) {
      if (errorCodeOf(cause) === "operation_busy") {
        setError(candidateConflict);
        return;
      }
      setError("无法打开默认应用设置。请手动前往 Windows「设置」→「应用」→「默认应用」。");
    }
  }

  async function changePreference() {
    if (!ready) return;
    clearLink();
    setError(null);
    try {
      await setCcSwitchImportEnabled(!enabled);
      setPreference(enabled ? "revoked" : "on");
      if (enabled) window.dispatchEvent(new Event(ccSwitchImportDisabled));
    } catch (cause) {
      if (errorCodeOf(cause) === "operation_busy") {
        setError(candidateConflict);
        return;
      }
      if (enabled && await getCcSwitchImportEnabled().catch(() => null) === false) {
        setPreference("revoked");
        window.dispatchEvent(new Event(ccSwitchImportDisabled));
        setError("已关闭导入，但未能清理工作台的候选注册。请核对 Windows 默认应用。");
        return;
      }
      setError("未能保存 CC Switch 导入设置，请重试。");
    }
  }

  async function importLink() {
    const field = link.current;
    if (!enabled || !field) return;
    setError(null);
    try {
      // Only explicitly pasted CC Switch links may supply a key. Reject malformed
      // keyed input instead of letting private fields fall back to a public draft.
      const hasKey = field.value.startsWith(CC_SWITCH_IMPORT_PREFIX) && /[?&]apiKey=/.test(field.value);
      const supplied = hasKey ? parseProvidedProfiles(field.value)?.[0] : null;
      const provider = hasKey ? supplied?.provider : parseCcSwitchProvider(field.value);
      field.value = "";
      if (!provider) {
        setError("链接无效或不支持。请粘贴含接口地址和模型的 Claude Code、Claude 桌面或 Codex 供应商链接。");
        return;
      }
      if (supplied) {
        if (providedClient(provider.app) !== client) {
          setError(`此链接含有密钥，请切换到 ${providedClientName(provider.app)} 后重试。`);
          return;
        }
        const saved = importProvidedProfile(client, provider, supplied.apiKey);
        supplied.apiKey = "";
        const id = await saved;
        // Closing this dialog detaches its field. A late save cannot replace a newer draft.
        if (link.current !== field) return;
        onImported?.([id]);
      } else {
        await queueCcSwitchImport(provider);
      }
      if (link.current === field) onClose();
    } catch {
      field.value = "";
      setError("无法导入配置，请核对接口地址和模型后重试。");
    }
  }

  const needsWindows = ready && typeof isDefault === "boolean" && enabled !== isDefault;
  const complete = enabled && isDefault === true;
  const badge = preference === "loading" ? "读取中…" : preference === "unavailable" ? "状态未知"
    : !enabled ? "未接管" : complete ? "已接管" : needsWindows ? "待设置默认应用" : "已开启";

  function describeImport() {
    if (preference === "loading") return "正在读取导入设置…";
    if (preference === "unavailable") return "无法读取 CC Switch 导入设置。";
    if (preference === "revoked" || (!enabled && isDefault === true)) {
      return "已停止接收导入链接。已保存的配置和当前连接不受影响。";
    }
    if (!enabled) return "开启后可从网页导入配置，也可以在这里粘贴供应商链接。";
    if (complete) return <>Windows 已使用「{appName}」打开 <code>ccswitch://</code> 链接。</>;
    if (needsWindows) return "现在可以手动导入。要从网页打开链接，请先设置默认应用。";
    return "可在下方粘贴 CC Switch 供应商链接。";
  }
  return (
    <ModalDialog
      title="CC Switch 配置导入"
      descriptionId={hintId}
      trigger={trigger}
      onClose={onClose}
    >
      <section className="cc-switch-summary">
        <div className="row-between">
          <div className="row-wrap">
            <strong>链接导入</strong>
            <span role="status" className={`status-badge ${!enabled ? "status-missing" : needsWindows ? "status-warn" : "status-ok"}`}>
              {badge}
            </span>
          </div>
          {ready && (
            <button type="button" className={enabled || needsWindows ? "btn btn-sm" : "btn btn-sm btn-primary"}
              disabled={pending} onClick={() => void run(changePreference)}>
              {enabled ? "撤销接管" : "开启接管"}
            </button>
          )}
          {preference === "unavailable" && (
            <button type="button" className="btn btn-sm" onClick={() => setPreference("loading")}>重试读取</button>
          )}
        </div>
        <p className="inline-tip m-0" id={hintId} role={preference === "unavailable" ? "alert" : undefined}>
          {describeImport()}
        </p>
      </section>
      {ready && isDefault === "unknown" && (
        <p role="alert" className="inline-tip text-warn m-0">
          无法读取 Windows 默认应用。请在「设置 → 应用 → 默认应用」核对 CCSWITCH，返回时会重新检查。
        </p>
      )}
      {needsWindows && (
        <section className="cc-switch-guide">
          <div className="row-between">
            <strong>{enabled ? "Windows 默认应用" : "Windows 仍会用本应用打开链接"}</strong>
            <button type="button" className="btn btn-primary btn-sm" disabled={pending} onClick={() => void run(chooseDefault)}>
              打开 Windows 设置
            </button>
          </div>
          <ol>
            <li>在链接类型中搜索 <code>CCSWITCH</code>（无空格）。</li>
            <li>{enabled
              ? <>选择「<strong>{appName}</strong>」并确认。</>
              : <>选择「<strong>CC Switch</strong>」或其他应用并确认。</>}</li>
          </ol>
          <p className="inline-tip m-0">此设置影响所有 <code>ccswitch://</code> 链接，无需更改 <code>CCA</code>。</p>
        </section>
      )}
      {enabled && (
        <section className="cc-switch-manual">
          <strong>手动导入</strong>
          <div className="cc-switch-paste">
            <input
              ref={bindLink}
              className="input"
              aria-label="CC Switch 供应商链接"
              type="password"
              autoComplete="off"
              spellCheck={false}
              disabled={pending}
              placeholder="粘贴 CC Switch 供应商链接"
              onInput={() => setError(null)}
              onKeyDown={event => {
                if (event.key === "Enter" && !event.nativeEvent.isComposing) void run(importLink);
              }}
            />
            <button type="button" className={needsWindows ? "btn" : "btn btn-primary"} disabled={pending} onClick={() => void run(importLink)}>
              导入配置
            </button>
          </div>
          <p className="inline-tip m-0">
            请只粘贴可信链接。链接中的 API 密钥将存入系统凭据库。导入后，当前连接保持不变。
          </p>
        </section>
      )}
      {error && <p role="alert" className="inline-tip text-warn m-0">{error}</p>}
    </ModalDialog>
  );
}
