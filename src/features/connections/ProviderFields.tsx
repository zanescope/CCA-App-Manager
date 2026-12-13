import type { RefObject } from "react";
import type { getBuildFlavor, previewConnectionSwitch } from "../../shared/ipc";
import { Select, type SelectOption } from "../../ui/Select";

export type Flavor = Awaited<ReturnType<typeof getBuildFlavor>>;
export type Client = Parameters<typeof previewConnectionSwitch>[0];
export type Selection = Parameters<typeof previewConnectionSwitch>[1];

const roles = {
  sonnetModel: "Sonnet",
  opusModel: "Opus",
  haikuModel: "Haiku",
  subagentModel: "子代理",
} as const;

export type RouteFields = { baseUrl: string; model: string } & Record<keyof typeof roles, string>;
export const blankRoute: RouteFields = {
  baseUrl: "",
  model: "",
  sonnetModel: "",
  opusModel: "",
  haikuModel: "",
  subagentModel: "",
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

export function ApiKeyField({
  password,
  onKeyInput,
  disabled,
}: Pick<Props, "password" | "onKeyInput"> & { disabled?: boolean }) {
  return (
    <div className="field">
      <label htmlFor="connection-api-key">API 密钥</label>
      <input
        id="connection-api-key"
        ref={password}
        type="password"
        autoComplete="new-password"
        placeholder="sk-..."
        spellCheck={false}
        autoCapitalize="none"
        disabled={disabled}
        onInput={onKeyInput}
      />
    </div>
  );
}

export function ProviderFields({
  client,
  flavor,
  presetId,
  onPreset,
  route,
  onField,
  password,
  onKeyInput,
  privacyMode,
  disabled,
}: Props) {
  const presets = flavor.presets ?? [];
  const preset = presets.find((p) => p.id === presetId);
  const groups = new Map<string, Flavor["presets"]>();
  for (const entry of presets) {
    const group = entry.group || "服务商线路";
    if (!groups.has(group)) groups.set(group, []);
    groups.get(group)!.push(entry);
  }
  const presetOptions: SelectOption[] = [
    ...(flavor.allowCustomEndpoints ? [{ value: "", label: "自定义接口" }] : []),
    ...Array.from(groups).flatMap(([group, entries]) =>
      entries.map((entry) => ({
        value: entry.id,
        label: entry.name,
        group,
      })),
    ),
  ];
  return (
    <div className="connection-fields">
      <fieldset disabled={disabled} className="clean-fieldset">
        <legend className="connection-fields-legend">服务商配置</legend>
      {presets.length > 0 && (
        <div className="field">
          <label htmlFor="connection-preset">服务商线路</label>
          <Select
            id="connection-preset"
            ariaLabel="服务商线路"
            value={presetId}
            disabled={disabled}
            options={presetOptions}
            onChange={(value) => onPreset(value)}
          />
        </div>
      )}
      {preset ? (
        <div className="inline-tip">
          {privacyMode ? (
            "隐私模式已隐藏模型配置。"
          ) : (
            <>
              <div>推荐模型　{preset.model}</div>
              {client !== "codex" &&
                (Object.keys(roles) as Array<keyof typeof roles>).map(
                  (key) => preset[key] && <div key={key}>{roles[key]}　{preset[key]}</div>,
                )}
            </>
          )}
        </div>
      ) : (
        flavor.allowCustomEndpoints && (
          <>
            {privacyMode && <p className="inline-tip m-0">关闭隐私遮罩后可编辑自定义地址与模型。</p>}
            <div className="form-grid">
              <div className="field">
                <label htmlFor="connection-url">HTTPS 接口地址</label>
                <input
                  id="connection-url"
                  type="url"
                  autoComplete="off"
                  spellCheck={false}
                  value={privacyMode ? "" : route.baseUrl}
                  disabled={privacyMode}
                  placeholder={privacyMode ? "隐私模式已隐藏地址" : "https://api.example.com/v1"}
                  onChange={(e) => onField("baseUrl", e.target.value)}
                />
              </div>
              <div className="field">
                <label htmlFor="connection-model">默认模型</label>
                <input
                  id="connection-model"
                  value={privacyMode ? "" : route.model}
                  disabled={privacyMode}
                  spellCheck={false}
                  autoComplete="off"
                  onChange={(e) => onField("model", e.target.value)}
                />
              </div>
            </div>
            {client !== "codex" && (
              <details className="connection-model-options">
                <summary>按任务指定模型（可选）</summary>
                <div className="form-grid">
                  {(Object.keys(roles) as Array<keyof typeof roles>).map((key) => (
                    <div key={key} className="field">
                      <label htmlFor={`connection-${key}`}>{roles[key]} 模型</label>
                      <input
                        id={`connection-${key}`}
                        value={privacyMode ? "" : route[key]}
                        disabled={privacyMode}
                        placeholder="沿用默认模型"
                        spellCheck={false}
                        autoComplete="off"
                        onChange={(e) => onField(key, e.target.value)}
                      />
                    </div>
                  ))}
                </div>
              </details>
            )}
          </>
        )
      )}
      <ApiKeyField password={password} onKeyInput={onKeyInput} />
      </fieldset>
    </div>
  );
}
