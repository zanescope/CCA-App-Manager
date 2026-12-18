import { useEffect, useId, useLayoutEffect, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { Select } from "../../ui/Select";
import { listConnectionProfiles, type AuthEvidence, type SavedConnectionProfile, type VerificationProfileRef } from "../../shared/ipc";
import { formatVerifyReportForDisplay } from "../../shared/privacy";
import { DEFAULT_VERIFICATION_URLS, VerificationController, VerificationProtocol } from "./useVerification";
import { DeepVerificationPanel } from "./DeepVerificationPanel";

const clients = [
  ["claude-desktop", "Claude Desktop"],
  ["claude-code", "Claude Code"],
  ["codex", "Codex"],
  ["antigravity", "Antigravity"],
] as const;

type Shortcut = {
  value: string;
  label: string;
  ref: VerificationProfileRef;
  keyHint: SavedConnectionProfile["keyHint"];
  protocol: VerificationProtocol;
  profile: SavedConnectionProfile["profile"];
};

function matchesSavedProfile(current: Shortcut, item: Shortcut) {
  return item.value === current.value && item.protocol === current.protocol &&
    item.profile.base_url === current.profile.base_url && item.profile.model === current.profile.model &&
    item.ref.profileRevision === current.ref.profileRevision && item.keyHint === current.keyHint;
}

interface VerificationPanelProps {
  active?: boolean;
  privacyMode: boolean;
  verification: VerificationController;
  onAuditUpdated?: () => void;
}

const EVIDENCE_LABEL: Record<AuthEvidence, string> = {
  "valid-model-list": "模型清单有效",
  "empty-model-list": "模型清单为空",
  "auth-rejected": "鉴权被拒绝",
  "redirect-blocked": "已拦截重定向",
  "invalid-payload": "响应结构无效",
  "http-error": "HTTP 状态异常",
};

const EVIDENCE_LEVEL: Record<AuthEvidence, "info" | "warning" | "error"> = {
  "valid-model-list": "info",
  "empty-model-list": "warning",
  "auth-rejected": "error",
  "redirect-blocked": "warning",
  "invalid-payload": "error",
  "http-error": "error",
};

export function VerificationPanel({ active = true, privacyMode, verification, onAuditUpdated }: VerificationPanelProps) {
  const uid = useId();
  const [shortcuts, setShortcuts] = useState<Shortcut[]>([]);
  const [shortcut, setShortcut] = useState<Shortcut>();
  const [profilesReady, setProfilesReady] = useState(false);
  const [profileChanged, setProfileChanged] = useState(false);
  useEffect(() => {
    if (!active) {
      setProfilesReady(false);
      return;
    }
    let disposed = false;
    void Promise.all(clients.map(async ([client, title]) => {
      try {
        const entries = await listConnectionProfiles(client);
        return entries.map<Shortcut>(({ id, name, profile, keyHint, verificationRevision }) => ({
          value: client + ":" + id,
          label: title + " · " + name,
          ref: {
            profileClient: client, profileId: id,
            ...(verificationRevision ? { profileRevision: verificationRevision } : {}),
          },
          keyHint,
          protocol: client === "claude-desktop" || client === "claude-code" ? "anthropic"
            : client === "antigravity" && profile.wire_protocol === "genai" ? "gemini" : "openai",
          profile,
        }));
      } catch {
        // An unavailable client must not block other clients or manual entry.
        return [];
      }
    })).then(groups => {
      if (disposed) return;
      setShortcuts(groups.flat());
      setProfilesReady(true);
    });
    return () => { disposed = true; };
  }, [active]);

  const checkingProfile = Boolean(shortcut && !profilesReady);
  useLayoutEffect(() => {
    if (!profilesReady || !shortcut || shortcuts.some(item => matchesSavedProfile(shortcut, item))) return;
    // Detach even when only the credential changed. The user must choose the new profile.
    setShortcut(undefined);
    setProfileChanged(true);
    verification.fillEndpoint(verification.protocol, verification.baseUrl);
  }, [profilesReady, shortcut, shortcuts, verification]);

  function clearShortcut() {
    setShortcut(undefined);
    setProfileChanged(false);
  }

  function chooseShortcut(value: string) {
    const item = shortcuts.find(option => option.value === value);
    setProfileChanged(false);
    setShortcut(item);
    verification.fillEndpoint(item?.protocol ?? "openai", item?.profile.base_url ?? DEFAULT_VERIFICATION_URLS.openai);
    setSuggestedModel(prev => ({ value: item?.profile.model ?? "", seq: (prev?.seq ?? 0) + 1 }));
  }

  const [deepBusy, setDeepBusy] = useState(false);
  const [suggestedModel, setSuggestedModel] = useState<{ value: string; seq: number } | null>(null);
  const { protocol, setProtocol, baseUrl, setBaseUrl, apiKey, setApiKey, checking, verifyReport, handleVerifyModels } =
    verification;
  const activeSecrets = apiKey.trim() ? [apiKey.trim()] : [];
  const displayedReport = verifyReport
    ? formatVerifyReportForDisplay(verifyReport, privacyMode, activeSecrets)
    : null;

  return (
    <section className="card card-compact verify-unified-card">
      <div className="verify-section">
        <div className="verify-section-head">
          <h2 className="card-title">接口连通性与模型列表核验</h2>
          {shortcuts.length > 0 && (
            <Select
              id={uid + "-shortcut"}
              className="verify-shortcut"
              ariaLabel="快捷填入已保存的配置"
              size="sm"
              disabled={checking || deepBusy || privacyMode || !profilesReady}
              value={privacyMode ? "" : shortcut?.value ?? ""}
              options={[
                { value: "", label: shortcut && !privacyMode ? "手动填写" : "快捷填入" },
                ...(privacyMode ? [] : shortcuts.map(({ value, label }) => ({ value, label }))),
              ]}
              onChange={chooseShortcut}
            />
          )}
          <div className="verify-head-controls">
            <label className="checkbox-row verify-inline-check" title="允许跟随同源 HTTPS 重定向">
              <input
                type="checkbox"
                checked={verification.allowSameOriginRedirects}
                disabled={checking || deepBusy}
                onChange={(event) => verification.setAllowSameOriginRedirects(event.target.checked)}
              />
              <span>允许同源重定向</span>
            </label>
            <BusyButton
              busyKey="VerifyModels"
              className="btn btn-primary btn-sm"
              disabled={checking || checkingProfile || deepBusy || (!shortcut && !apiKey.trim())}
              onAction={() => handleVerifyModels(shortcut?.ref)}
            >
              {checking ? "正在检查…" : "开始核验"}
            </BusyButton>
          </div>
        </div>

        {privacyMode && (
          <p className="inline-tip mb-xs">关闭隐私遮罩后可编辑接口地址。</p>
        )}
        {checkingProfile && <p className="inline-tip mb-xs" role="status">正在核对已保存的配置…</p>}
        {profileChanged && (
          <p className="inline-tip mb-xs" role="status">
            已保存的配置或密钥已变更，或配置暂不可用。请重新选择配置，或核对接口地址后手动填写 API Key。
          </p>
        )}

        <div className="verify-endpoint-grid">
          <div className="field">
            <label htmlFor={`${uid}-protocol`}>协议类型</label>
            <Select
              id={`${uid}-protocol`}
              ariaLabel="协议类型"
              size="sm"
              disabled={deepBusy}
              value={protocol}
              options={[
                { value: "openai", label: "OpenAI / Codex（/v1/models）" },
                { value: "anthropic", label: "Anthropic / Claude（/v1/models）" },
                { value: "gemini", label: "Gemini（/v1beta/models）" },
              ]}
              onChange={(next) => { if (next !== protocol) clearShortcut(); setProtocol(next as VerificationProtocol); }}
            />
          </div>
          <div className="field">
            <label htmlFor={`${uid}-base-url`}>接口地址（Base URL）</label>
            <input
              id={`${uid}-base-url`}
              className="verify-input-sm"
              value={privacyMode ? "https://***" : baseUrl}
              onChange={(e) => { clearShortcut(); setBaseUrl(e.target.value); }}
              disabled={privacyMode || deepBusy}
              placeholder={DEFAULT_VERIFICATION_URLS[protocol]}
            />
          </div>
          <div className="field">
            <label htmlFor={`${uid}-api-key`}>API Key</label>
            <input
              id={`${uid}-api-key`}
              className="verify-input-sm"
              type="password"
              disabled={deepBusy}
              value={apiKey}
              onChange={(e) => { clearShortcut(); setApiKey(e.target.value); }}
              autoComplete="off"
              placeholder={shortcut ? "使用已保存的密钥" : "sk-..."}
            />
          </div>
        </div>

        {protocol === "anthropic" && (
          <p className="inline-tip mb-xs">
            {shortcut
              ? "当前 Claude 配置使用 Bearer 鉴权。手动填写的基线密钥使用 x-api-key。"
              : "手动填写的目标和基线密钥均使用 x-api-key。如需 Bearer 鉴权，请选择已保存的 Claude 配置。"}
          </p>
        )}

        {verifyReport && displayedReport && (
          <div className="banner mt-sm stack-xs" data-level={EVIDENCE_LEVEL[verifyReport.authEvidence]}>
            <strong>{displayedReport.message}</strong>
            <div className="asar-kpi-grid">
              <div className="kpi-cell">
                <span className="kpi-label">网络可达</span>
                <span className="kpi-value">{verifyReport.networkReachable ? "是" : "否"}</span>
              </div>
              <div className="kpi-cell">
                <span className="kpi-label">响应结构</span>
                <span className="kpi-value">{verifyReport.responseSchemaValid ? "合法" : "无效"}</span>
              </div>
              <div className="kpi-cell">
                <span className="kpi-label">鉴权结果</span>
                <span className="kpi-value">{EVIDENCE_LABEL[verifyReport.authEvidence]}</span>
              </div>
              <div className="kpi-cell">
                <span className="kpi-label">HTTP 状态</span>
                <span className="kpi-value">HTTP {verifyReport.statusCode}</span>
              </div>
            </div>
            <div className="mono stack-xs">
              <div>最终请求地址：{displayedReport.finalUrl}</div>
              {displayedReport.redirectLocation && <div>重定向目标：{displayedReport.redirectLocation}</div>}
              {displayedReport.sampleModels.length > 0 && (
                <div>
                  <div>可用模型{privacyMode ? "" : "（点击填入下方深度核验）"}：</div>
                  {privacyMode ? (
                    <div>{displayedReport.sampleModels.join(", ")}</div>
                  ) : (
                    <div className="model-chip-list">
                      {displayedReport.sampleModels.map((modelName) => (
                        <button
                          key={modelName}
                          type="button"
                          className="model-chip"
                          disabled={deepBusy}
                          title={`填入模型：${modelName}`}
                          onClick={() =>
                            setSuggestedModel((prev) => ({ value: modelName, seq: (prev?.seq ?? 0) + 1 }))
                          }
                        >
                          {modelName}
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              )}
            </div>
          </div>
        )}
      </div>

      <div className="verify-divider" role="separator" />

      <DeepVerificationPanel
        embedded
        protocol={protocol === "openai" ? "open-ai" : protocol}
        baseUrl={baseUrl}
        apiKey={apiKey}
        profile={shortcut?.ref}
        clearApiKey={() => setApiKey("")}
        privacyMode={privacyMode}
        blocked={checking || checkingProfile}
        onBusy={setDeepBusy}
        onApplied={onAuditUpdated}
        suggestedModel={suggestedModel}
      />
    </section>
  );
}
