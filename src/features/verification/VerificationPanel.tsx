import { useId, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { Select } from "../../ui/Select";
import { AuthEvidence } from "../../shared/ipc";
import { formatVerifyReportForDisplay } from "../../shared/privacy";
import { DEFAULT_VERIFICATION_URLS, VerificationController, VerificationProtocol } from "./useVerification";
import { DeepVerificationPanel } from "./DeepVerificationPanel";

interface VerificationPanelProps {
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

export function VerificationPanel({ privacyMode, verification, onAuditUpdated }: VerificationPanelProps) {
  const uid = useId();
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
              disabled={checking || deepBusy || !apiKey.trim()}
              onAction={() => handleVerifyModels()}
            >
              {checking ? "正在检查…" : "开始核验"}
            </BusyButton>
          </div>
        </div>

        {privacyMode && (
          <p className="inline-tip mb-xs">关闭隐私遮罩后可编辑接口地址。</p>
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
              onChange={(next) => setProtocol(next as VerificationProtocol)}
            />
          </div>
          <div className="field">
            <label htmlFor={`${uid}-base-url`}>接口地址（Base URL）</label>
            <input
              id={`${uid}-base-url`}
              className="verify-input-sm"
              value={privacyMode ? "https://***" : baseUrl}
              onChange={(e) => setBaseUrl(e.target.value)}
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
              onChange={(e) => setApiKey(e.target.value)}
              placeholder="sk-..."
            />
          </div>
        </div>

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
        clearApiKey={() => setApiKey("")}
        privacyMode={privacyMode}
        blocked={checking}
        onBusy={setDeepBusy}
        onApplied={onAuditUpdated}
        suggestedModel={suggestedModel}
      />
    </section>
  );
}
