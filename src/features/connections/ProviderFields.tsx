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

export type WireProtocol = "openai" | "genai";

export type RouteFields = {
  baseUrl: string;
  model: string;
  wireProtocol: WireProtocol;
} & Record<keyof typeof roles, string>;

export const blankRoute: RouteFields = {
  baseUrl: "",
  model: "",
  wireProtocol: "openai",
  sonnetModel: "",
  opusModel: "",
  haikuModel: "",
  subagentModel: "",
};

const rolePlaceholders: Record<keyof typeof roles, string> = {
  sonnetModel: "例如 claude-sonnet-5-5",
  opusModel: "例如 claude-opus-5-5",
  haikuModel: "例如 claude-haiku-5-5",
  subagentModel: "例如 claude-haiku-5-5",
};

const protocolOptions: SelectOption[] = [
  { value: "openai", label: "OpenAI 兼容" },
  { value: "genai", label: "Gemini 原生" },
];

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
  const isClaude = client === "claude-code" || client === "claude-desktop";
  const isAntigravity = client === "antigravity";
  const urlPlaceholder = privacyMode
    ? "隐私模式已隐藏地址"
    : isAntigravity && route.wireProtocol === "genai"
      ? "https://api.example.com"
      : "https://api.example.com/v1";
  const modelPlaceholder = privacyMode
    ? "隐私模式已隐藏模型"
    : client === "codex"
      ? "例如 gpt-6.3-astra"
      : isAntigravity
        ? route.wireProtocol === "genai"
          ? "例如 gemini-4-carbon"
          : "例如 gpt-6.3-astra"
        : "例如 claude-sonnet-5-5";

  return (
    <div className="connection-fields">
      <fieldset disabled={disabled} className="clean-fieldset">
        <legend className="sr-only">服务商配置</legend>
        {preset ? (
          <>
            <div className={presets.length > 0 ? "connection-preset-grid" : undefined}>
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
              <ApiKeyField password={password} onKeyInput={onKeyInput} />
            </div>
            <div className="inline-tip">
              {privacyMode ? (
                "隐私模式已隐藏模型配置。"
              ) : (
                <>
                  <div>推荐模型　{preset.model}</div>
                  {isClaude &&
                    (Object.keys(roles) as Array<keyof typeof roles>).map(
                      (key) => preset[key] && <div key={key}>{roles[key]}　{preset[key]}</div>,
                    )}
                </>
              )}
            </div>
          </>
        ) : (
          <>
            {presets.length > 0 && (
              <div className="field connection-preset-row">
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
            {flavor.allowCustomEndpoints ? (
              <>
                {privacyMode && <p className="inline-tip m-0">关闭隐私遮罩后可编辑自定义地址与模型。</p>}
                <div className={`connection-route-grid ${isAntigravity ? "connection-route-grid--with-protocol" : ""}`}>
                  {isAntigravity && (
                    <div className="field">
                      <label htmlFor="connection-protocol">接入协议</label>
                      <Select
                        id="connection-protocol"
                        ariaLabel="接入协议"
                        value={route.wireProtocol}
                        disabled={disabled || privacyMode}
                        options={protocolOptions}
                        onChange={(value) => onField("wireProtocol", value === "genai" ? "genai" : "openai")}
                      />
                    </div>
                  )}
                  <div className="field">
                    <label htmlFor="connection-url">HTTPS 接口地址</label>
                    <input
                      id="connection-url"
                      type="url"
                      autoComplete="off"
                      spellCheck={false}
                      value={privacyMode ? "" : route.baseUrl}
                      disabled={privacyMode}
                      placeholder={urlPlaceholder}
                      onChange={(e) => onField("baseUrl", e.target.value)}
                    />
                  </div>
                  <div className="field">
                    <label htmlFor="connection-model">默认模型</label>
                    <input
                      id="connection-model"
                      value={privacyMode ? "" : route.model}
                      disabled={privacyMode}
                      placeholder={modelPlaceholder}
                      spellCheck={false}
                      autoComplete="off"
                      onChange={(e) => onField("model", e.target.value)}
                    />
                  </div>
                  <ApiKeyField password={password} onKeyInput={onKeyInput} />
                </div>
                {isClaude && (
                  <div className="connection-model-options">
                    <div className="connection-model-options-label">按任务指定模型（可选，留空沿用默认模型）</div>
                    <div className="form-grid connection-roles-grid">
                      {(Object.keys(roles) as Array<keyof typeof roles>).map((key) => (
                        <div key={key} className="field">
                          <label htmlFor={`connection-${key}`}>{roles[key]} 模型</label>
                          <input
                            id={`connection-${key}`}
                            value={privacyMode ? "" : route[key]}
                            disabled={privacyMode}
                            placeholder={privacyMode ? "隐私模式已隐藏模型" : rolePlaceholders[key]}
                            spellCheck={false}
                            autoComplete="off"
                            onChange={(e) => onField(key, e.target.value)}
                          />
                        </div>
                      ))}
                    </div>
                  </div>
                )}
              </>
            ) : (
              <ApiKeyField password={password} onKeyInput={onKeyInput} />
            )}
          </>
        )}
      </fieldset>
    </div>
  );
}
