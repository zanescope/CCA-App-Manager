import type { RefObject } from "react";
import type { getBuildFlavor, previewConnectionSwitch } from "../../shared/ipc";

export type Flavor = Awaited<ReturnType<typeof getBuildFlavor>>;
export type Client = Parameters<typeof previewConnectionSwitch>[0];
export type Selection = Parameters<typeof previewConnectionSwitch>[1];

const roles = {
  sonnetModel: "Sonnet", opusModel: "Opus", haikuModel: "Haiku", subagentModel: "子代理",
} as const;
export type RouteFields = { baseUrl: string; model: string } & Record<keyof typeof roles, string>;
export const blankRoute: RouteFields = {
  baseUrl: "", model: "", sonnetModel: "", opusModel: "", haikuModel: "", subagentModel: "",
};

type Props = {
  client: Client;
  flavor: Flavor;
  presetId: string;
  onPreset: (id: string) => void;
  route: RouteFields;
  onField: (key: keyof RouteFields, value: string) => void;
  password: RefObject<HTMLInputElement | null>;
  onKeyInput: () => void;
  privacyMode: boolean;
  disabled: boolean;
};

export function ApiKeyField({ password, onKeyInput, disabled }: Pick<Props, "password" | "onKeyInput"> & { disabled?: boolean }) {
  return <div className="field">
    <label htmlFor="connection-api-key">API 密钥</label>
    <input id="connection-api-key" ref={password} type="password" autoComplete="new-password"
      placeholder="sk-..." spellCheck={false} autoCapitalize="none" disabled={disabled} onInput={onKeyInput} />
  </div>;
}

export function ProviderFields({ client, flavor, presetId, onPreset, route, onField, password, onKeyInput, privacyMode, disabled }: Props) {
  const preset = flavor.presets.find((p) => p.id === presetId);
  const groups = new Map<string, Flavor["presets"]>();
  for (const entry of flavor.presets) {
    const group = entry.group || "服务商线路";
    if (!groups.has(group)) groups.set(group, []);
    groups.get(group)!.push(entry);
  }
  return <fieldset disabled={disabled} className="connection-fields">
    <legend>服务商配置</legend>
    {flavor.presets.length > 0 && <div className="field">
      <label htmlFor="connection-preset">服务商线路</label>
      <select id="connection-preset" value={presetId} onChange={(e) => onPreset(e.target.value)}>
        {flavor.allowCustomEndpoints && <option value="">自定义接口</option>}
        {Array.from(groups, ([group, entries]) => <optgroup key={group} label={group}>
          {entries.map((entry) => <option key={entry.id} value={entry.id}>{entry.name}</option>)}
        </optgroup>)}
      </select>
    </div>}
    {preset ? <div className="brand-sub">{privacyMode ? "隐私模式已隐藏模型配置。" : <>
      <div>推荐模型　{preset.model}</div>
      {client !== "codex" && (Object.keys(roles) as Array<keyof typeof roles>).map((key) => preset[key] &&
        <div key={key}>{roles[key]}　{preset[key]}</div>)}
    </>}</div> : flavor.allowCustomEndpoints && <>
      {privacyMode && <p className="brand-sub">关闭隐私模式后可编辑接口地址和模型。</p>}
      <div className="form-grid">
        <div className="field">
          <label htmlFor="connection-url">HTTPS 接口地址</label>
          <input id="connection-url" type="url" autoComplete="off" spellCheck={false}
            value={privacyMode ? "" : route.baseUrl} disabled={privacyMode}
            placeholder={privacyMode ? "隐私模式已隐藏地址" : "https://api.example.com/v1"}
            onChange={(e) => onField("baseUrl", e.target.value)} />
        </div>
        <div className="field">
          <label htmlFor="connection-model">默认模型</label>
          <input id="connection-model" value={privacyMode ? "" : route.model} disabled={privacyMode} spellCheck={false} autoComplete="off"
            onChange={(e) => onField("model", e.target.value)} />
        </div>
      </div>
      {client !== "codex" && <details className="connection-model-options">
        <summary>不同任务使用的模型（可选）</summary>
        <div className="form-grid">{(Object.keys(roles) as Array<keyof typeof roles>).map((key) =>
          <div key={key} className="field">
            <label htmlFor={`connection-${key}`}>{roles[key]} 模型</label>
            <input id={`connection-${key}`} value={privacyMode ? "" : route[key]} disabled={privacyMode} placeholder="沿用默认模型"
              spellCheck={false} autoComplete="off" onChange={(e) => onField(key, e.target.value)} />
          </div>)}</div>
      </details>}
    </>}
    <ApiKeyField password={password} onKeyInput={onKeyInput} />
  </fieldset>;
}
