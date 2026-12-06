import { useState } from "react";
import { BusyButton } from "../../shared/BusyButton";
import { AuthEvidence } from "../../shared/ipc";
import { formatVerifyReportForDisplay } from "../../shared/privacy";
import { VerificationController, VerificationProtocol } from "./useVerification";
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

export function VerificationPanel({ privacyMode, verification, onAuditUpdated }: VerificationPanelProps) {
  const [deepBusy, setDeepBusy] = useState(false);
  const { protocol, setProtocol, baseUrl, setBaseUrl, apiKey, setApiKey, checking, verifyReport, handleVerifyModels } =
    verification;
  const activeSecrets = apiKey.trim() ? [apiKey.trim()] : [];
  const displayedReport = verifyReport
    ? formatVerifyReportForDisplay(verifyReport, privacyMode, activeSecrets)
    : null;

  return (
    <>
    <section className="card">
      <h2 className="card-title">L0 接口连通性与模型列表核验（不消耗对话 Token）</h2>
      <p className="brand-sub" style={{ marginBottom: 12 }}>
        可自由测试任意官方或兼容接口；远程接口强制使用 HTTPS，默认拦截所有重定向以保护密钥，且绝不保存或向第三方上报你输入的 API Key。
      </p>
      <div className="form-grid">
        <div className="field">
          <label>协议类型</label>
          <select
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
          <label>接口根地址（Base URL）</label>
          <input
            value={privacyMode ? "https://***" : baseUrl}
            onChange={(e) => setBaseUrl(e.target.value)}
            disabled={privacyMode || deepBusy}
            placeholder="https://api.openai.com/v1"
          />
        </div>
      </div>
      <div className="field" style={{ marginBottom: 12 }}>
        <label>API Key（仅在本次请求中使用，不写入配置文件）</label>
        <input
          type="password"
          disabled={deepBusy}
          value={apiKey}
          onChange={(e) => setApiKey(e.target.value)}
          placeholder="sk-..."
        />
      </div>
      <label className="field">
        <span><input type="checkbox" checked={verification.allowSameOriginRedirects}
          disabled={checking || deepBusy} onChange={(event) => verification.setAllowSameOriginRedirects(event.target.checked)} />
          允许本次核验跟随同源 HTTPS 重定向
        </span>
      </label>
      <BusyButton busyKey="VerifyModels"
        className="btn btn-primary"
        disabled={checking || deepBusy || !apiKey.trim()}
        onAction={() => handleVerifyModels()}
      >
        {checking ? "正在检查…" : "开始 L0 核验"}
      </BusyButton>
      {verifyReport && displayedReport && (
        <div className="banner">
          <strong>{displayedReport.message}</strong>
          <div className="mono" style={{ marginTop: 6 }}>
            网络可达：{verifyReport.networkReachable ? "是" : "否"} ｜ 响应结构：
            {verifyReport.responseSchemaValid ? "合法" : "无效"} ｜ 判定：
            {EVIDENCE_LABEL[verifyReport.authEvidence]} ｜ HTTP {verifyReport.statusCode}
          </div>
          <div className="mono" style={{ marginTop: 4 }}>
            最终请求地址：{displayedReport.finalUrl}
          </div>
          {displayedReport.redirectLocation && (
            <div className="mono" style={{ marginTop: 4 }}>
              重定向目标：{displayedReport.redirectLocation}
            </div>
          )}
          {displayedReport.sampleModels.length > 0 && (
            <div className="mono" style={{ marginTop: 6 }}>
              示例模型：{displayedReport.sampleModels.join(", ")}
            </div>
          )}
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
    />
    </>
  );
}
