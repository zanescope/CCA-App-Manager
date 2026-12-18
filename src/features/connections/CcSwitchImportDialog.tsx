import { useCallback, useEffect, useId, useRef, useState, type RefObject } from "react";
import { useBusyAction } from "../../shared/BusyButton";
import {
  getCcSwitchDefaultStatus, getCcSwitchImportEnabled, importProvidedProfile,
  openCcSwitchDefaultApps, queueCcSwitchImport, setCcSwitchImportEnabled,
} from "../../shared/ipc";
import { parseCcSwitchProvider } from "./ccSwitchProvider";
import { ccSwitchImportDisabled, useCcSwitchAppName } from "./CcSwitchImportWarning";
import { ConnectionDialog } from "./ConnectionDialog";
import { parseProvidedProfiles, providedClient, providedClientName } from "./providedProfiles";
import type { Client } from "./ProviderFields";

const title = "接管CC Switch配置导入";

export function CcSwitchImportDialog({ client, onImported, trigger, onClose }: {
  client: Client;
  onImported?: (ids: string[]) => void;
  trigger: RefObject<HTMLButtonElement | null>;
  onClose: () => void;
}) {
  const hintId = useId();
  const appName = useCcSwitchAppName();
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [isDefault, setIsDefault] = useState<boolean | null>(null);
  const [settingsError, setSettingsError] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { pending, run } = useBusyAction("connections:ccSwitchImport");
  const link = useRef<HTMLInputElement | null>(null);

  // A pasted URL can contain a key. Keep it out of React state and clear it on detach.
  const bindLink = useCallback((field: HTMLInputElement | null) => {
    if (link.current) link.current.value = "";
    link.current = field;
  }, []);

  useEffect(() => {
    if (enabled !== null || pending || error) return;
    let active = true;
    async function readSetting() {
      try {
        const saved = await getCcSwitchImportEnabled();
        if (active) setEnabled(saved === true);
      } catch {
        if (active) setError("无法读取 CC Switch 导入设置。");
      }
    }
    void readSetting();
    return () => { active = false; };
  }, [enabled, pending, error]);

  // Opening Settings is not a grant. Recheck the OS choice when the user returns.
  useEffect(() => {
    let request = 0;
    async function refreshDefault() {
      const current = ++request;
      try {
        const value = await getCcSwitchDefaultStatus();
        if (current === request) {
          setIsDefault(value ?? null);
          setSettingsError(false);
        }
      } catch {
        if (current === request) setSettingsError(true);
      }
    }
    void refreshDefault();
    window.addEventListener("focus", refreshDefault);
    return () => {
      request++;
      window.removeEventListener("focus", refreshDefault);
    };
  }, []);

  async function chooseDefault() {
    if (link.current) link.current.value = "";
    setError(null);
    try {
      await openCcSwitchDefaultApps();
    } catch {
      setError("无法打开默认应用设置。请手动前往 Windows「设置」→「应用」→「默认应用」。");
    }
  }

  async function toggle() {
    if (enabled === null) return;
    if (link.current) link.current.value = "";
    setError(null);
    try {
      await setCcSwitchImportEnabled(!enabled);
      if (enabled) window.dispatchEvent(new Event(ccSwitchImportDisabled));
      setEnabled(!enabled);
    } catch {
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
      const hasKey = field.value.startsWith("ccswitch://v1/import?") && /[?&]apiKey=/.test(field.value);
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
        onImported?.([id]);
      } else {
        await queueCcSwitchImport(provider);
      }
      onClose();
    } catch {
      field.value = "";
      setError("无法导入配置，请核对接口地址和模型后重试。");
    }
  }

  return (
    <ConnectionDialog
      title="CC Switch 配置导入"
      descriptionId={hintId}
      trigger={trigger}
      onClose={onClose}
      actions={
        <>
          <button type="button" className="btn" onClick={onClose}>关闭</button>
          {enabled && (
            <button type="button" className="btn btn-primary" disabled={pending} onClick={() => void run(importLink)}>
              导入配置
            </button>
          )}
        </>
      }
    >
      <label className="checkbox-row">
        <input
          type="checkbox"
          role="switch"
          aria-label={title}
          aria-describedby={hintId}
          checked={enabled === true}
          disabled={enabled === null || pending}
          onChange={() => void run(toggle)}
        />
        <strong>{title}</strong>
      </label>
      <p className="inline-tip m-0" id={hintId}>
        开启后可接收 <code>ccswitch://v1/import</code> 和 <code>cca://v1/import</code> 供应商链接。
        链接可能含 API 密钥，请只打开可信来源的链接。点击「导入配置和密钥」后才会保存，当前连接保持不变。
      </p>
      {settingsError && <p role="alert" className="inline-tip text-warn m-0">无法读取系统默认应用，返回此窗口时将重试。</p>}
      {isDefault !== null && (
        <div className="stack-xs divider-top-tight">
          <div className="row-between">
            <strong>Windows 默认应用</strong>
            <span className={`status-badge ${isDefault ? "status-ok" : "status-missing"}`} role="status">
              {isDefault ? "已设为本管理器" : "尚未设为本管理器"}
            </span>
          </div>
          {isDefault ? (
            <p className="inline-tip m-0">
              当前由「{appName}」打开 <code>ccswitch://</code> 链接。关闭上方开关只会停止导入。
              若要改回 CC Switch，请在 Windows「链接类型」中搜索 <code>CCSWITCH</code>（无空格）并更改默认应用。
            </p>
          ) : (
            <div className="stack-xs inline-tip">
              <p className="m-0">{!enabled && "请先开启上方开关。"}在 Windows「默认应用」中任选一种方式查找。</p>
              <p className="m-0">在「搜索应用」中输入 <strong>{appName}</strong>，打开该应用的设置，找到 <code>CCSWITCH</code>。</p>
              <p className="m-0">或在「链接类型」中输入 <code>CCSWITCH</code>（连续输入，不加空格）。</p>
              <p className="m-0">请在系统设置中选择「{appName}」并确认，无需更改 <code>CCA</code>。</p>
            </div>
          )}
          {enabled && (
            <div className="row-wrap">
              <button type="button" className="btn btn-sm" disabled={pending} onClick={() => void run(chooseDefault)}>
                {isDefault ? "更改默认应用" : "设置默认应用"}
              </button>
              <span className="inline-tip">系统关联会影响所有 ccswitch:// 链接。</span>
            </div>
          )}
        </div>
      )}
      {enabled && (
        <div className="stack-xs divider-top-tight">
          <strong>手动导入</strong>
          <div className="api-key-input-wrap">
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
            />
          </div>
          <p className="inline-tip m-0">
            手动粘贴含密钥的 CC Switch 链接后，点击「导入配置」会把密钥保存到系统凭据库，当前连接不变。
            其他链接只导入地址和模型。
          </p>
        </div>
      )}
      {error && (
        <div className="row-wrap" role="alert">
          <span className="inline-tip text-warn">{error}</span>
          {enabled === null && (
            <button type="button" className="btn btn-sm" onClick={() => setError(null)}>重试读取</button>
          )}
        </div>
      )}
    </ConnectionDialog>
  );
}
