import { useEffect, useState, type RefObject } from "react";
import type { getBuildFlavor, previewConnectionSwitch } from "../../shared/ipc";
import { Select, type SelectOption } from "../../ui/Select";

export type Flavor = Awaited<ReturnType<typeof getBuildFlavor>>;
export type Client = Parameters<typeof previewConnectionSwitch>[0];
export type Selection = Parameters<typeof previewConnectionSwitch>[1];

export function presetsForClient(flavor: Flavor | null | undefined, client: Client): Flavor["presets"] {
  const all = flavor?.presets ?? [];
  return all.filter((entry) => !entry.clients?.length || entry.clients.includes(client));
}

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

export function routeFromPreset(preset: Flavor["presets"][number]): RouteFields {
  return {
    baseUrl: preset.baseUrl ?? "",
    model: preset.model ?? "",
    wireProtocol: preset.wireProtocol === "genai" ? "genai" : "openai",
    sonnetModel: preset.sonnetModel ?? "",
    opusModel: preset.opusModel ?? "",
    haikuModel: preset.haikuModel ?? "",
    subagentModel: preset.subagentModel ?? "",
  };
}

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
  hasKey?: boolean;
  onKeyInput: () => void;
  savedKeyHint?: string | null;
  privacyMode: boolean;
  disabled: boolean;
};

export function ApiKeyField({
  password,
  hasKey = false,
  onKeyInput,
  savedKeyHint,
  privacyMode,
  disabled,
}: Pick<Props, "password" | "hasKey" | "onKeyInput" | "savedKeyHint"> & {
  privacyMode?: boolean;
  disabled?: boolean;
}) {
  const [focused, setFocused] = useState(false);
  const [showInputKey, setShowInputKey] = useState(false);
  const [maskSavedHint, setMaskSavedHint] = useState(false);

  useEffect(() => {
    if (privacyMode || !hasKey) {
      setShowInputKey(false);
    }
  }, [privacyMode, hasKey]);

  const showingSavedOverlay = Boolean(savedKeyHint && !hasKey && !focused);
  const visible = hasKey ? showInputKey && !privacyMode : !maskSavedHint && !privacyMode;

  return (
    <div className="field">
      <label htmlFor="connection-api-key">API 密钥</label>
      <div className="api-key-input-wrap">
        <input
          id="connection-api-key"
          ref={password}
          type={hasKey && showInputKey && !privacyMode ? "text" : "password"}
          autoComplete="new-password"
          placeholder={showingSavedOverlay ? "" : "sk-..."}
          title={
            savedKeyHint && !privacyMode
              ? `当前已保存密钥：${savedKeyHint}（点击输入新密钥可覆盖）`
              : undefined
          }
          spellCheck={false}
          autoCapitalize="none"
          disabled={disabled}
          onFocus={() => setFocused(true)}
          onBlur={() => setFocused(false)}
          onInput={onKeyInput}
        />
        {showingSavedOverlay && (
          <span className="api-key-saved-display" data-testid="saved-key-hint" aria-hidden="true">
            {privacyMode || maskSavedHint ? "••••••••••••" : savedKeyHint}
          </span>
        )}
        <button
          type="button"
          className="api-key-toggle-btn"
          tabIndex={-1}
          aria-label={visible ? "隐藏 API 密钥" : "显示 API 密钥"}
          disabled={disabled || privacyMode || (!hasKey && !savedKeyHint)}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => {
            if (hasKey) {
              setShowInputKey((v) => !v);
            } else if (savedKeyHint) {
              setMaskSavedHint((v) => !v);
            }
          }}
        >
          {visible ? (
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94" />
              <path d="M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19" />
              <path d="M14.12 14.12a3 3 0 1 1-4.24-4.24" />
              <line x1="1" y1="1" x2="23" y2="23" />
            </svg>
          ) : (
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z" />
              <circle cx="12" cy="12" r="3" />
            </svg>
          )}
        </button>
      </div>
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
  hasKey,
  onKeyInput,
  savedKeyHint,
  privacyMode,
  disabled,
}: Props) {
  const presets = presetsForClient(flavor, client);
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
  const antigravityProtocolPresets =
    !flavor.allowCustomEndpoints &&
    isAntigravity &&
    presets.length === 2 &&
    presets.some((p) => (p.wireProtocol ?? "openai") === "openai") &&
    presets.some((p) => p.wireProtocol === "genai");
  const showPresetSelector = flavor.allowCustomEndpoints
    ? presets.length > 0
    : presets.length > 1 && !antigravityProtocolPresets;
  const baseUrlLocked = Boolean(preset) || !flavor.allowCustomEndpoints;
  const showRouteForm = Boolean(preset) || flavor.allowCustomEndpoints;
  const showProtocolSelector = isAntigravity && (flavor.allowCustomEndpoints && !preset || antigravityProtocolPresets);
  const effectiveProtocol: WireProtocol =
    preset?.wireProtocol === "genai"
      ? "genai"
      : preset?.wireProtocol === "openai"
        ? "openai"
        : route.wireProtocol;
  const effectiveBaseUrl = preset ? preset.baseUrl : route.baseUrl;
  const urlPlaceholder = privacyMode
    ? "隐私模式已隐藏地址"
    : isAntigravity && effectiveProtocol === "genai"
      ? "https://api.example.com"
      : "https://api.example.com/v1";
  const modelPlaceholder = privacyMode
    ? "隐私模式已隐藏模型"
    : client === "codex"
      ? "例如 gpt-6.3-astra"
      : isAntigravity
        ? effectiveProtocol === "genai"
          ? "例如 gemini-4-carbon"
          : "例如 gpt-6.3-astra"
        : "例如 claude-sonnet-5-5";

  return (
    <div className="connection-fields">
      <fieldset disabled={disabled} className="clean-fieldset">
        <legend className="sr-only">服务商配置</legend>
        {showPresetSelector && (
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
        {showRouteForm ? (
          <>
            {privacyMode && (
              <p className="sr-only" role="status">
                {baseUrlLocked
                  ? "隐私模式已隐藏模型配置与接口地址。"
                  : "关闭隐私遮罩后可编辑自定义地址与模型。"}
              </p>
            )}
            <div className={`connection-route-grid ${showProtocolSelector ? "connection-route-grid--with-protocol" : ""}`}>
              {showProtocolSelector && (
                <div className="field">
                  <label htmlFor="connection-protocol">接入协议</label>
                  <Select
                    id="connection-protocol"
                    ariaLabel="接入协议"
                    value={effectiveProtocol}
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
                  className={baseUrlLocked ? "field-input--locked" : undefined}
                  autoComplete="off"
                  spellCheck={false}
                  value={privacyMode ? "" : effectiveBaseUrl}
                  disabled={privacyMode || baseUrlLocked}
                  readOnly={baseUrlLocked}
                  title={
                    !privacyMode && baseUrlLocked
                      ? "此发行版已锁定服务商接口地址，不可修改"
                      : undefined
                  }
                  placeholder={urlPlaceholder}
                  onChange={baseUrlLocked ? undefined : (e) => onField("baseUrl", e.target.value)}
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
              <ApiKeyField
                password={password}
                hasKey={hasKey}
                onKeyInput={onKeyInput}
                savedKeyHint={savedKeyHint}
                privacyMode={privacyMode}
              />
            </div>
            {isAntigravity && preset?.wireProtocol && !showProtocolSelector && !privacyMode && (
              <div className="inline-tip connection-preset-summary">
                <span>接入协议：{preset.wireProtocol === "genai" ? "Gemini 原生" : "OpenAI 兼容"}</span>
              </div>
            )}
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
      </fieldset>
    </div>
  );
}
