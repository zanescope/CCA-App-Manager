import { useCallback, useId, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { discoverConnectionProfiles, importProvidedProfile, type ProviderProfile } from "../../shared/ipc";
import { ConnectionDialog } from "./ConnectionDialog";
import { parseProvidedProfiles, providedClient, providedClientName, type ProvidedProfile } from "./providedProfiles";
import type { Client } from "./ProviderFields";

const sources = [
  { id: "local", label: "本地配置文件" },
  { id: "ccSwitch", label: "CC Switch兼容配置" },
] as const;
type Source = typeof sources[number]["id"];

interface SyncProfilesDialogProps {
  client: Client;
  clientName: string;
  onSync: (profiles: ProviderProfile[], importedIds: string[], partial: boolean) => void;
  trigger: RefObject<HTMLButtonElement | null>;
  onClose: () => void;
}

type Counts = Partial<Record<Source, number | null>>;
const maxBytes = 1024 * 1024;

function profileKey(profile: ProviderProfile) {
  return JSON.stringify([
    profile.base_url.replace(/\/+$/, ""), profile.model, profile.wire_protocol ?? "openai",
    profile.sonnet_model, profile.opus_model, profile.haiku_model, profile.subagent_model,
  ]);
}

function mergeProfiles(selected: Source[], results: PromiseSettledResult<ProviderProfile[]>[]) {
  const counts: Counts = {};
  const profiles = new Map<string, ProviderProfile>();
  results.forEach((result, index) => {
    const source = selected[index];
    if (result.status === "rejected" || !Array.isArray(result.value)) {
      counts[source] = null;
      return;
    }
    counts[source] = result.value.length;
    for (const profile of result.value) {
      const key = profileKey(profile);
      if (!profiles.has(key)) profiles.set(key, profile);
    }
  });
  return { counts, profiles };
}

async function readBundle(file: File) {
  const text = await file.text();
  return /^\s*[\[{]/.test(text) ? parseProvidedProfiles(text) : null;
}

export function SyncProfilesDialog({ client, clientName, onSync, trigger, onClose }: SyncProfilesDialogProps) {
  const descriptionId = useId();
  const [checked, setChecked] = useState({ local: true, ccSwitch: true });
  const selected = sources.map(source => source.id).filter(id => checked[id]);
  const [counts, setCounts] = useState<Counts>({});
  const [error, setError] = useState<string | null>(null);
  const picker = useRef<HTMLInputElement>(null);
  const [hasFile, setHasFile] = useState(false);
  const link = useRef<HTMLInputElement | null>(null);
  const [hasLink, setHasLink] = useState(false);
  const bindLink = useCallback((input: HTMLInputElement | null) => {
    if (link.current) link.current.value = "";
    link.current = input;
  }, []);
  const [busy, setBusy] = useState(false);
  const reading = useRef(false);

  // A late native reply belongs to this dialog and this client only.
  useLayoutEffect(() => () => { reading.current = false; }, []);
  const cancel = useCallback(() => {
    reading.current = false;
    onClose();
  }, [onClose]);

  async function sync() {
    const file = picker.current?.files?.[0];
    const field = link.current;
    if (reading.current || (!selected.length && !file && !field?.value)) return;
    reading.current = true;
    setBusy(true);
    setCounts({});
    setError(null);
    let supplied: ProvidedProfile[] = [];
    try {
      if (file) {
        if (!/\.json$/i.test(file.name) || file.size > maxBytes) {
          setError("请选择不超过 1 MiB 的 .json 配置包。");
          return;
        }
        supplied = await readBundle(file) ?? [];
        if (!reading.current) return;
        if (!supplied.length) {
          setError("配置包无效。请使用含 app、endpoint、model 和 apiKey 的 JSON 对象或数组，最多 32 条。");
          return;
        }
      } else if (field?.value) {
        if (field.value.startsWith("ccswitch://v1/import?")) {
          supplied = parseProvidedProfiles(field.value) ?? [];
        }
        field.value = "";
        setHasLink(false);
        if (!supplied.length) {
          setError("请粘贴包含接口地址、模型和 API 密钥的 CC Switch 供应商链接。");
          return;
        }
      }
      if (supplied.length) {
        const app = supplied[0].provider.app;
        if (supplied.some(item => item.provider.app !== app)) {
          setError("配置包包含多个客户端。请按客户端拆分文件，切换到对应客户端后重试。");
          return;
        }
        if (providedClient(app) !== client) {
          setError(`配置与当前客户端不匹配，请切换到 ${providedClientName(app)} 后重试。`);
          return;
        }
      }
      const results = await Promise.allSettled(selected.map(async source => discoverConnectionProfiles(client, source)));
      if (!reading.current) return;
      const { counts, profiles } = mergeProfiles(selected, results);
      const ids = new Set<string>();
      let partial = Object.values(counts).includes(null);
      // Only explicit input supplies keys. Cancelling stops subsequent saves.
      for (const item of supplied) {
        if (!reading.current) return;
        const { provider } = item;
        try {
          const id = await importProvidedProfile(client, provider, item.apiKey);
          ids.add(id);
          profiles.delete(profileKey({
            base_url: provider.endpoint, model: provider.model ?? "",
            sonnet_model: provider.sonnetModel ?? null, opus_model: provider.opusModel ?? null,
            haiku_model: provider.haikuModel ?? null, subagent_model: null,
          }));
        } catch {
          partial = true;
        } finally {
          item.apiKey = "";
        }
      }
      if (!reading.current) return;
      if (ids.size || profiles.size) {
        onSync([...profiles.values()], [...ids], partial);
        onClose();
      } else {
        setCounts(counts);
        setError(supplied.length
          ? "未能保存带密钥的配置，请检查后重试。"
          : partial ? "部分来源读取失败，未找到可同步的配置。" : "未找到可同步的配置。");
      }
    } catch {
      if (reading.current) setError("无法读取配置，请检查所选文件后重试。");
    } finally {
      for (const item of supplied) item.apiKey = "";
      if (reading.current) setBusy(false);
      reading.current = false;
    }
  }

  return (
    <ConnectionDialog
      title="同步已有配置"
      descriptionId={descriptionId}
      trigger={trigger}
      onClose={cancel}
      actions={
        <>
          <button type="button" className="btn" onClick={cancel}>取消</button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy || (!selected.length && !hasFile && !hasLink)}
            aria-busy={busy}
            onClick={() => void sync()}
          >
            {busy ? "正在同步…" : "开始同步"}
          </button>
        </>
      }
    >
      <p className="modal-lead" id={descriptionId}>
        同步 {clientName} 的接口地址和模型，复用管理器中唯一匹配的密钥。当前连接保持不变。
      </p>
      <div className="stack-xs" role="group" aria-label="同步来源">
        {sources.map(({ id, label }) => {
          const count = counts[id];
          return (
            <div key={id} className="row-between">
              <label className="checkbox-row">
                <input
                  type="checkbox"
                  checked={checked[id]}
                  disabled={busy}
                  onChange={event => {
                    setChecked({ ...checked, [id]: event.currentTarget.checked });
                    setError(null);
                    setCounts({});
                  }}
                />
                <span>{label}</span>
              </label>
              {count !== undefined && (
                <span className="inline-tip">{count === null ? "读取失败" : `${count} 条`}</span>
              )}
            </div>
          );
        })}
      </div>
      {client !== "antigravity" && (
        <div className="stack-xs divider-top-tight">
          <strong>同时导入密钥（可选）</strong>
          {!hasFile && (
            <div className="api-key-input-wrap">
              <input
                ref={bindLink}
                className="input"
                aria-label="带密钥的 CC Switch 供应商链接"
                type="password"
                autoComplete="off"
                spellCheck={false}
                disabled={busy}
                placeholder="粘贴带密钥的 CC Switch 供应商链接"
                onInput={event => {
                  setHasLink(Boolean(event.currentTarget.value));
                  setError(null);
                  setCounts({});
                }}
              />
            </div>
          )}
          <div className="row-wrap">
            <input
              ref={picker}
              hidden
              type="file"
              accept=".json,application/json"
              aria-label="JSON 配置包"
              disabled={busy}
              onChange={event => {
                setHasFile(Boolean(event.currentTarget.files?.[0]));
                setError(null);
                setCounts({});
              }}
            />
            <button type="button" className="btn btn-sm" disabled={busy || hasLink} onClick={() => picker.current?.click()}>
              {hasFile ? "更换 JSON 配置包" : "选择 JSON 配置包"}
            </button>
            {hasFile ? (
              <>
                <span className="inline-tip">已选择 1 个文件</span>
                <button type="button" className="btn btn-sm" disabled={busy} onClick={() => {
                  if (picker.current) picker.current.value = "";
                  setHasFile(false);
                  setError(null);
                }}>移除</button>
              </>
            ) : <span className="inline-tip">最多 1 MiB</span>}
          </div>
          <p className="inline-tip m-0">只保存你在此提供的密钥到系统凭据库，不会从其他应用提取密钥。</p>
        </div>
      )}
      {counts.ccSwitch === null && (
        <p className="inline-tip m-0">如果 CC Switch 正在运行，请完全退出后重试。</p>
      )}
      {error && <p className="inline-tip text-warn m-0" role="alert">{error}</p>}
    </ConnectionDialog>
  );
}
