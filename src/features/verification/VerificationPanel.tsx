import { useId, useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { AuthEvidence } from "../../shared/ipc";
import { formatVerifyReportForDisplay } from "../../shared/privacy";
import { ActivityIcon } from "../../ui/Icons";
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
    <>
      <section className="card">
        <div className="card-header">
          <div>
            <h2 className="card-title">
              <ActivityIcon size={15} />
              <span>L0 接口连通性与模型列表核验（不消耗对话 Token）</span>
            </h2>
            <p className="brand-sub mt-xxs">
              支持检测任意官方或兼容接口；远程地址强制使用 HTTPS，默认拦截重定向以保护密钥安全，且绝不保存或向第三方发送你输入的 API Key。
            </p>
          </div>
        </div>

        {privacyMode && (
          <p className="brand-sub" style={{ marginBottom: 10 }}>
            隐私模式已开启：关闭隐私模式后可编辑接口根地址。
          </p>
        )}

        <div className="form-grid">
          <div className="field">
            <label htmlFor={`${uid}-protocol`}>协议类型</label>
            <select
              id={`${uid}-protocol`}
              disabled={deepBusy}
              value={protocol}
              onChange={(e) => setProtocol(e.target.value as VerificationProtocol)}
            >
              <option value="openai">OpenAI / Codex 兼容（GET /v1/models）</option>
              <option value="anthropic">Anthropic / Claude 兼容（GET /v1/models）</option>
              <option value="gemini">Gemini 原生接口（GET /v1beta/models）</option>
            </select>
          </div>
          <div className="field">
            <label htmlFor={`${uid}-base-url`}>接口根地址（Base URL）</label>
            <input
              id={`${uid}-base-url`}
              value={privacyMode ? "https://***" : baseUrl}
              onChange={(e) => setBaseUrl(e.target.value)}
              disabled={privacyMode || deepBusy}
              placeholder={DEFAULT_VERIFICATION_URLS[protocol]}
            />
          </div>
        </div>

        <div className="field" style={{ marginBottom: 12 }}>
          <label htmlFor={`${uid}-api-key`}>API Key（仅在本次请求中使用，不写入配置文件）</label>
          <input
            id={`${uid}-api-key`}
            type="password"
            disabled={deepBusy}
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
            placeholder="sk-..."
          />
        </div>

        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 10 }}>
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={verification.allowSameOriginRedirects}
              disabled={checking || deepBusy}
              onChange={(event) => verification.setAllowSameOriginRedirects(event.target.checked)}
            />
            <span>允许本次核验跟随同源 HTTPS 重定向</span>
          </label>
          <BusyButton
            busyKey="VerifyModels"
            className="btn btn-primary"
            disabled={checking || deepBusy || !apiKey.trim()}
            onAction={() => handleVerifyModels()}
          >
            {checking ? "正在检查…" : "开始 L0 核验"}
          </BusyButton>
        </div>

        {verifyReport && displayedReport && (
          <div
            className="banner"
            data-level={EVIDENCE_LEVEL[verifyReport.authEvidence]}
            style={{ marginTop: 14, display: "flex", flexDirection: "column", gap: 10 }}
          >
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
                <span className="kpi-label">鉴权判定</span>
                <span className="kpi-value">{EVIDENCE_LABEL[verifyReport.authEvidence]}</span>
              </div>
              <div className="kpi-cell">
                <span className="kpi-label">HTTP 状态</span>
                <span className="kpi-value">HTTP {verifyReport.statusCode}</span>
              </div>
            </div>
            <div className="mono" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <div>最终请求地址：{displayedReport.finalUrl}</div>
              {displayedReport.redirectLocation && (
                <div>重定向目标：{displayedReport.redirectLocation}</div>
              )}
              {displayedReport.sampleModels.length > 0 && (
                <div>
                  <div>示例模型{privacyMode ? "" : "（点击直接填入下方深度核验）"}：</div>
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
                          title={`填入深度核验模型：${modelName}`}
                          onClick={() => setSuggestedModel((prev) => ({ value: modelName, seq: (prev?.seq ?? 0) + 1 }))}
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
      </section>
      <DeepVerificationPanel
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
    </>
  );
}
