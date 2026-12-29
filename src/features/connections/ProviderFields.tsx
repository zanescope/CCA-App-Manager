import { useEffect, useState, type Ref } from "react";
import type { getBuildFlavor, previewConnectionSwitch } from "../../shared/ipc";
import { EyeIcon, EyeOffIcon } from "../../ui/Icons";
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

export const MIN_CODEX_CONTEXT_WINDOW = 4096;
export const MAX_CODEX_CONTEXT_WINDOW = 10_000_000;
export const CODEX_CONTEXT_PRESETS = ["1000000", "500000", "272000", "128000"] as const;

function parsePositiveWindow(trimmed: string): number | "invalid" {
  if (!/^\d+$/.test(trimmed)) return "invalid";
  const parsed = Number(trimmed);
  if (
    !Number.isSafeInteger(parsed) ||
    parsed < MIN_CODEX_CONTEXT_WINDOW ||
    parsed > MAX_CODEX_CONTEXT_WINDOW
  ) {
    return "invalid";
  }
  return parsed;
}

export function parseCodexContextWindow(raw: string): number | null | "invalid" {
  if (raw.startsWith("custom:")) {
    const custom = raw.slice("custom:".length).trim();
    if (!custom) return "invalid";
    return parsePositiveWindow(custom);
  }
  const trimmed = raw.trim();
  if (!trimmed) return null;
  return parsePositiveWindow(trimmed);
}

export type RouteFields = {
  baseUrl: string;
  model: string;
  wireProtocol: WireProtocol;
  contextWindow: string;
} & Record<keyof typeof roles, string>;

export const blankRoute: RouteFields = {
  baseUrl: "",
  model: "",
  wireProtocol: "openai",
  contextWindow: "",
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
    contextWindow: "",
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

const codexContextOptions: SelectOption[] = [
  { value: "", label: "保持默认（不修改，默认约 258K）" },
  { value: "1000000", label: "1M（1,000,000，压缩阈值 900K）" },
  { value: "500000", label: "500K（500,000，压缩阈值 450K）" },
  { value: "272000", label: "272K（272,000，常规档上限）" },
  { value: "128000", label: "128K（128,000，提前压缩省费）" },
  { value: "custom", label: "自定义 Token 数…" },
];

type Props = {
  client: Client;
  flavor: Flavor;
  presetId: string;
  onPreset: (id: string) => void;
  route: RouteFields;
  onField: (key: keyof RouteFields, value: string) => void;
  onAddressBlur: () => void;
  password: Ref<HTMLInputElement>;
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
            savedKeyHint && !privacyMode && !maskSavedHint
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
          {visible ? <EyeOffIcon size={16} /> : <EyeIcon size={16} />}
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
  onAddressBlur,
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
  const isCodex = client === "codex";
  const isAntigravity = client === "antigravity";
  const isPresetContext =
    !route.contextWindow.startsWith("custom:") &&
    (route.contextWindow === "" ||
      (CODEX_CONTEXT_PRESETS as readonly string[]).includes(route.contextWindow));
  const isCustomContext = isCodex && !isPresetContext;
  const customContextDigits = route.contextWindow.startsWith("custom:")
    ? route.contextWindow.slice("custom:".length)
    : isCustomContext
      ? route.contextWindow
      : "";
  const parsedContextWindow = isCodex ? parseCodexContextWindow(route.contextWindow) : null;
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
                <label htmlFor="connection-url">{baseUrlLocked ? "HTTPS 接口地址" : "接口地址"}</label>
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
                  onBlur={onAddressBlur}
                />
                {!baseUrlLocked && !privacyMode && /^http:/i.test(effectiveBaseUrl.trim()) && (
                  <span className="hint">本机网关（余额不可用）。建议填写 127.0.0.1 或 [::1]，确保连接到指定服务。</span>
                )}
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
                disabled={disabled}
              />
            </div>
            {isAntigravity && preset?.wireProtocol && !showProtocolSelector && !privacyMode && (
              <div className="inline-tip connection-preset-summary">
                <span>接入协议：{preset.wireProtocol === "genai" ? "Gemini 原生" : "OpenAI 兼容"}</span>
              </div>
            )}
            {isCodex && (
              <div className="connection-model-options">
                <div
                  className={`connection-codex-context-grid ${isCustomContext ? "connection-codex-context-grid--custom" : ""}`}
                >
                  <div className="field">
                    <label htmlFor="connection-context-window">上下文窗口（可选）</label>
                    <Select
                      id="connection-context-window"
                      ariaLabel="上下文窗口（可选）"
                      value={privacyMode ? "" : isCustomContext ? "custom" : route.contextWindow}
                      disabled={disabled || privacyMode}
                      options={codexContextOptions}
                      onChange={(value) =>
                        onField(
                          "contextWindow",
                          value === "custom" ? `custom:${customContextDigits}` : value,
                        )
                      }
                    />
                  </div>
                  {isCustomContext && (
                    <div className="field">
                      <label htmlFor="connection-context-window-custom">自定义窗口（Token）</label>
                      <input
                        id="connection-context-window-custom"
                        inputMode="numeric"
                        value={privacyMode ? "" : customContextDigits}
                        disabled={privacyMode}
                        placeholder={
                          privacyMode ? "隐私模式已隐藏配置" : "4096 – 10000000（如 1048576）"
                        }
                        spellCheck={false}
                        autoComplete="off"
                        onChange={(e) => onField("contextWindow", `custom:${e.target.value}`)}
                      />
                    </div>
                  )}
                </div>
                {!privacyMode &&
                  parsedContextWindow !== null &&
                  parsedContextWindow !== "invalid" && (
                    <span className="hint">
                      应用后写入 config.toml 顶层 model_context_window = {parsedContextWindow}
                      （自动压缩阈值 {Math.floor((parsedContextWindow * 9) / 10)}
                      ）；无损还原时恢复原值。
                    </span>
                  )}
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
          <ApiKeyField
            password={password}
            hasKey={hasKey}
            onKeyInput={onKeyInput}
            savedKeyHint={savedKeyHint}
            privacyMode={privacyMode}
            disabled={disabled}
          />
        )}
      </fieldset>
    </div>
  );
}
