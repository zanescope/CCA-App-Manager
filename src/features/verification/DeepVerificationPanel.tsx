import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { formatFailureBanner, parseStatusBanner } from "../../shared/errorCopy";
import { maskSensitive } from "../../shared/privacy";
import {
  invokeCommand, type VerificationProfileRef, type ApiProtocol, type BaselineConclusion, type ContextLength,
  type CountFailure, type ProbeCheck, type ProbeReport, type ProbeVerdict, type ToolNegativeResult,
  type VerificationEstimate, type VerificationEvidence, type VerificationSelection,
} from "../../shared/ipc";
import { Select } from "../../ui/Select";
import { changesCredentialOrigin } from "./useVerification";

const labels: Record<ProbeCheck, string> = {
  thinkingSignature: "L1 · 思考块签名回传",
  promptCache: "L1 · 提示词缓存",
  tokenCount: "L1 · Token 计量",
  nativeTools: "L1 · 工具调用与错误格式",
  longContext: "L2 · 三层长上下文",
  baseline: "L3 · 独立基线对照",
};

const probeDescriptions: Record<ProbeCheck, string> = {
  thinkingSignature: "在同一工具轮次对照原始签名与修改后的签名",
  promptCache: "检测连续请求前缀是否真实命中缓存",
  tokenCount: "比对独立计数和生成请求报告的总输入",
  nativeTools: "分别检查正常工具调用、错误工具定义和通用请求错误",
  longContext: "检查长文本开头、中部和尾部的标记能否被找回",
  baseline: "与指定可信参考接口对照采样比对",
};

const verdictBadgeClass: Record<ProbeVerdict, string> = {
  observed: "status-ok",
  mismatch: "status-danger",
  inconclusive: "status-warn",
};

const conclusionBadgeClass: Record<BaselineConclusion, string> = {
  noSignificantDivergence: "status-ok",
  divergenceDetected: "status-danger",
  insufficientEvidence: "status-warn",
};

const verdicts: Record<ProbeVerdict, string> = {
  observed: "观察到预期证据",
  mismatch: "观察到差异",
  inconclusive: "证据不足",
};

const conclusions: Record<BaselineConclusion, string> = {
  divergenceDetected: "检测到显著差异",
  noSignificantDivergence: "未检出显著差异",
  insufficientEvidence: "证据不足",
};

const protocolNames: Record<ApiProtocol, string> = {
  "open-ai": "OpenAI Responses",
  anthropic: "Anthropic Messages",
  gemini: "Gemini",
};

const modelPlaceholders: Record<ApiProtocol, string> = {
  "open-ai": "例如：gpt-6.3-astra / gpt-6.2-sol",
  anthropic: "例如：claude-sonnet-5-5 / claude-opus-5-5",
  gemini: "例如：gemini-4-carbon / gemini-4-neon",
};

const number = (value: number | null) => value === null ? "未知" : value.toLocaleString("zh-CN");

// The engine records requests in execution order, including attempts without a response.
function requestRole(check: ProbeCheck, index: number): string {
  switch (check) {
    case "thinkingSignature": return ["首轮工具调用", "原样回传", "改动签名后回传"][index];
    case "promptCache": return index === 0 ? "首次请求" : "复用前缀";
    case "tokenCount": return index === 0 ? "独立计数" : "短生成";
    case "nativeTools": return ["正常工具调用", "错误工具定义", "错误输入类型"][index];
    case "longContext": return "长文本检索第 " + (index + 1) + " 轮";
    case "baseline": return (index % 2 === 0 ? "封闭题" : "开放采样") + "第 " + (Math.floor(index / 4) + 1) + " 轮";
  }
}

const httpStatus = (status: number | null) => status ? "HTTP " + status : "无 HTTP 响应";

const countFailures: Record<CountFailure, string> = {
  authorization: "独立计数请求未获授权，请检查密钥和线路权限。",
  modelUnavailable: "计数接口报告该模型不可用或不支持计数。",
  endpointUnavailable: "当前线路的独立计数接口不可用，生成用量仅供参考。",
  notFound: "计数请求返回 404，无法确定缺少的是接口还是模型。",
  unknown: "无法从计数响应中确认原因。",
};

const negativeResults: Record<ToolNegativeResult, string> = {
  native: "已拒绝，错误格式符合原生协议",
  gateway: "已拒绝，返回网关错误格式",
  other: "已拒绝，返回其他结构化错误",
  accepted: "返回成功响应，未观察到拒绝",
  unknown: "无法确认拒绝原因或错误格式",
};

function details({ detail, requests, verdict }: ProbeReport) {
  switch (detail.kind) {
    case "thinkingSignature": {
      if (!detail.captured) return "未捕获可在同一工具轮次对照的思考块签名，无法核验回传行为。";
      if (!detail.originalAccepted) return "已捕获签名，但未确认原样回传成功并返回预期结果 398，已停止对照。";
      const outcome = detail.modifiedRejected
        ? "改动一字节后，接口明确拒绝了签名。"
        : verdict === "mismatch"
          ? "改动一字节后，接口仍返回成功响应和正确结果 398，未观察到预期的签名拒绝。"
          : "无法确认接口是否因签名改动而拒绝请求。";
      return "同一工具轮次内原样回传得到预期结果 398。" + outcome;
    }
    case "promptCache":
      return "首次读缓存 " + number(detail.first) + "，复用读缓存 " + number(detail.second) +
        "，首次写缓存 " + number(detail.cacheWrite) + "，两次总输入 " + number(detail.firstTotal) + " / " + number(detail.secondTotal);
    case "tokenCount": {
      const count = detail.counted === null ? "未取得独立计数" : "独立计数 " + number(detail.counted) + " Token";
      const actual = detail.observed === null ? "未取得生成总输入" : "生成总输入 " + number(detail.observed) + " Token";
      const comparison = detail.counted === 0 || detail.observed === 0
        ? "非空提示的输入计数为 0，无法判断计量是否一致。"
        : detail.counted === null || detail.observed === null || detail.tolerance === null
          ? "缺少可比数据，无法判断计量是否一致。"
          : "允许差值 " + number(detail.tolerance) + " Token。";
      const unavailable = detail.counted === null && detail.countFailure ? countFailures[detail.countFailure] : "";
      return count + "，" + actual + "。" + comparison + unavailable;
    }
    case "nativeTools": {
      const response = requests[0]?.statusCode;
      const tool = detail.schemaValid
        ? "工具调用成功，参数符合预期。"
        : response === 400 || response === 422
          ? "正常工具请求被拒绝，无法确认工具调用能力。"
          : "无法确认工具调用已完成且参数符合预期。";
      const error = "错误工具定义" + negativeResults[detail.toolError] +
        "。错误输入类型" + negativeResults[detail.requestError] + "。";
      const metadata = response === 200
        ? "指纹字段" + (detail.fingerprintPresent ? "可见" : "未返回") + "，服务等级字段" + (detail.serviceTierPresent ? "可见" : "未返回") + "。"
        : "";
      return tool + error + metadata;
    }
    case "longContext":
      return "每次约 " + number(detail.charsPerRequest) + " 字符，开头／中部／尾部命中 " +
        detail.recovered.join(" / ") + "，计量相符 " + detail.comparableUsage + " 次";
    case "baseline":
      return "每组计划 " + detail.samplesPerGroup + " 道封闭题和 " + detail.samplesPerGroup + " 次开放采样。目标／基线答对 " +
        detail.candidateCorrect + "/" + detail.candidateClosedSamples + " 与 " + detail.baselineCorrect + "/" +
        detail.baselineClosedSamples + "，有效开放样本 " + detail.candidateOpenSamples + " / " + detail.baselineOpenSamples +
        "。显著性水平 " + detail.alpha + "，两项校正阈值 " + detail.alpha / 2 + "，单侧比例检验（目标低于基线）p " +
        (detail.proportionsP?.toFixed(4) ?? "待核验") + "，MMD " + (detail.mmd?.toFixed(4) ?? "待核验") +
        "，置换检验 p " + (detail.mmdP?.toFixed(4) ?? "待核验") + "。";
  }
}

type Props = {
  protocol: ApiProtocol;
  baseUrl: string;
  apiKey: string;
  profile?: VerificationProfileRef;
  clearApiKey: () => void;
  privacyMode: boolean;
  blocked: boolean;
  onBusy: (busy: boolean) => void;
  onApplied?: () => void;
  suggestedModel?: { value: string; seq: number } | null;
  embedded?: boolean;
};

export function DeepVerificationPanel({ protocol, baseUrl, apiKey, profile, clearApiKey, privacyMode, blocked, onBusy, onApplied, suggestedModel, embedded = false }: Props) {
  const uid = useId();
  const [model, setModel] = useState("");
  const [checks, setChecks] = useState<ProbeCheck[]>([]);
  const [contextLength, setContextLength] = useState<ContextLength>("standard");
  const [baselineUrl, setBaselineUrl] = useState("");
  const [baselineModel, setBaselineModel] = useState("");
  const [baselineApiKey, setBaselineApiKey] = useState("");
  const [samplesPerGroup, setSamples] = useState(12);
  const [quote, setQuote] = useState<{
    input: string;
    estimate: VerificationEstimate;
    hadTargetKey: boolean;
    hadBaselineKey: boolean;
  } | null>(null);
  const [report, setReport] = useState<VerificationEvidence | null>(null);
  const [error, setError] = useState("");
  const [phase, setPhase] = useState<"idle" | "review" | "running">("idle");
  const mounted = useRef(false);
  const inFlight = useRef(false);
  const lastSuggestionSeq = useRef(0);
  const generation = useRef(0);
  const hadManualKey = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  useEffect(() => {
    if (suggestedModel && suggestedModel.seq !== lastSuggestionSeq.current && !privacyMode) {
      lastSuggestionSeq.current = suggestedModel.seq;
      setModel(suggestedModel.value);
      setQuote(null);
      setReport(null);
      setError("");
    }
  }, [suggestedModel, privacyMode]);

  const hasKey = Boolean(profile || apiKey.trim());
  const usesBaseline = checks.includes("baseline");
  const selection: VerificationSelection = {
    protocol, baseUrl, model: model.trim(), contextLength, samplesPerGroup,
    checks: checks.filter(check => protocol === "anthropic" || check !== "thinkingSignature"),
    baseline: usesBaseline ? { baseUrl: baselineUrl.trim(), model: baselineModel.trim() } : null,
  };
  const input = JSON.stringify([selection, profile]);
  const estimate = quote?.input === input ? quote.estimate : null;
  const busy = phase !== "idle";
  const activeSecrets = [apiKey.trim(), baselineApiKey.trim()].filter(Boolean);
  const parsedError = error ? parseStatusBanner(error) : null;

  // Invalidate even if the user changes A → B → A while a quote is pending.
  useLayoutEffect(() => {
    generation.current += 1;
    setQuote(null);
    setReport(null);
    setError("");
  }, [protocol, baseUrl, profile?.profileClient, profile?.profileId, profile?.profileRevision]);

  useLayoutEffect(() => {
    // A quote may precede initial entry. Do not keep a previous key in the quote.
    setQuote(previous => previous?.hadTargetKey ? null : previous);
    if (hadManualKey.current && phase === "review") generation.current += 1;
    hadManualKey.current = Boolean(apiKey.trim());
    if (hadManualKey.current) {
      setReport(null);
      setError("");
    }
  }, [apiKey]);

  function edit(editField: () => void) {
    editField();
    setQuote(null);
    setReport(null);
    setError("");
  }

  async function review() {
    if (blocked || inFlight.current) return;
    const current = generation.current;
    inFlight.current = true;
    setPhase("review");
    setError("");
    setQuote(null);
    setReport(null);
    try {
      const estimate = await invokeCommand("estimate_model_verification", { selection });
      if (mounted.current && current === generation.current) {
        setQuote({ input, estimate, hadTargetKey: Boolean(apiKey.trim()), hadBaselineKey: Boolean(baselineApiKey.trim()) });
      }
    } catch (cause) {
      if (mounted.current && current === generation.current) setError(formatFailureBanner("读取核验预算失败", cause));
    } finally {
      inFlight.current = false;
      if (mounted.current) setPhase("idle");
    }
  }

  async function run() {
    if (blocked || !estimate || inFlight.current || !hasKey || (usesBaseline && !baselineApiKey.trim())) return;
    const current = generation.current;
    inFlight.current = true;
    setPhase("running");
    onBusy(true);
    setError("");
    setQuote(null);
    setReport(null);
    const key = apiKey;
    const controlKey = usesBaseline ? baselineApiKey : null;
    if (!profile) clearApiKey();
    setBaselineApiKey("");
    try {
      const evidence = await invokeCommand("run_model_verification", {
        selection, apiKey: profile ? "" : key, ...profile, baselineApiKey: controlKey, planId: estimate.planId,
      });
      if (mounted.current) {
        if (current === generation.current) setReport(evidence);
        onApplied?.();
      }
    } catch (cause) {
      if (mounted.current && current === generation.current) setError(formatFailureBanner("深度核验失败", cause));
    } finally {
      inFlight.current = false;
      if (mounted.current) setPhase("idle");
      onBusy(false);
    }
  }

  const content = (
    <div className="verify-section">
      <div className="verify-section-head">
        <div className="row-wrap">
          <h2 className="card-title">深度协议与模型核验</h2>
          <span className="status-badge status-missing">已选 {selection.checks.length} 项</span>
        </div>
        <div className="card-actions mt-0">
          <button
            type="button"
            className="btn btn-sm"
            disabled={busy || blocked}
            onClick={() =>
              edit(() =>
                setChecks(
                  protocol === "anthropic"
                    ? ["thinkingSignature", "promptCache", "tokenCount", "nativeTools"]
                    : ["promptCache", "tokenCount", "nativeTools"],
                ),
              )
            }
          >
            全选基础检测（L1）
          </button>
          {selection.checks.length > 0 && (
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              disabled={busy || blocked}
              onClick={() => edit(() => setChecks([]))}
            >
              清空
            </button>
          )}
        </div>
      </div>

      {privacyMode && (
        <p className="inline-tip mb-xs">
          隐私模式已开启：关闭隐私模式后可编辑模型标识与基线地址。
        </p>
      )}

      <fieldset disabled={busy || blocked} className="clean-fieldset verify-fieldset">
        <div className="verify-model-row">
          <label className="verify-model-field">
            <span className="verify-model-label">模型标识</span>
            <input
              className="verify-input-sm"
              value={privacyMode ? "***" : model}
              disabled={privacyMode}
              placeholder={modelPlaceholders[protocol]}
              onChange={e => edit(() => setModel(e.target.value))}
            />
          </label>
          {checks.includes("longContext") && (
            <div className="verify-context-inline">
              <label htmlFor={`${uid}-context-length`} className="verify-model-label">
                上下文档位
              </label>
              <Select
                id={`${uid}-context-length`}
                ariaLabel="长上下文档位"
                size="sm"
                className="verify-context-select"
                value={contextLength}
                options={[
                  { value: "standard", label: "32K 字符" },
                  { value: "long", label: "128K 字符" },
                  { value: "extended", label: "210K 字符" },
                ]}
                onChange={(next) => edit(() => setContextLength(next as ContextLength))}
              />
            </div>
          )}
        </div>

        <div className="probe-grid verify-probe-grid">
          {(Object.keys(labels) as ProbeCheck[]).map(check => {
            const disabledCheck = check === "thinkingSignature" && protocol !== "anthropic";
            const checked = selection.checks.includes(check);
            return (
              <label key={check} className={`probe-option verify-probe-option ${checked ? "checked" : ""} ${disabledCheck ? "disabled" : ""}`}>
                <input
                  type="checkbox"
                  checked={checked}
                  disabled={disabledCheck}
                  onChange={e => edit(() => setChecks(previous => e.target.checked ? [...previous, check] : previous.filter(item => item !== check)))}
                />
                <span className="probe-option-text">
                  <span className="verify-probe-title">{labels[check]}</span>
                  <span className="probe-option-desc">
                    {disabledCheck ? "仅 Anthropic 协议可用" : probeDescriptions[check]}
                  </span>
                </span>
              </label>
            );
          })}
        </div>

        {usesBaseline && (
          <div className="verify-baseline-grid">
            <label className="field">
              可信基线地址
              <input
                className="verify-input-sm"
                value={privacyMode ? "https://***" : baselineUrl}
                disabled={privacyMode}
                placeholder="https://api.example.com/v1"
                onChange={e => edit(() => {
                  const next = e.target.value;
                  if (changesCredentialOrigin(baselineUrl, next)) setBaselineApiKey("");
                  setBaselineUrl(next);
                })}
              />
            </label>
            <label className="field">
              基线模型标识
              <input
                className="verify-input-sm"
                value={privacyMode ? "***" : baselineModel}
                disabled={privacyMode}
                onChange={e => edit(() => setBaselineModel(e.target.value))}
              />
            </label>
            <label className="field">
              基线 API Key
              <input
                className="verify-input-sm"
                type="password"
                autoComplete="off"
                value={baselineApiKey}
                onChange={e => {
                  if (quote?.hadBaselineKey) setQuote(null);
                  setReport(null);
                  setError("");
                  setBaselineApiKey(e.target.value);
                }}
              />
            </label>
            <div className="field">
              <label htmlFor={`${uid}-samples`}>每组样本数</label>
              <Select
                id={`${uid}-samples`}
                ariaLabel="每组样本数"
                size="sm"
                value={String(samplesPerGroup)}
                options={[8, 12, 16, 24].map((size) => ({ value: String(size), label: String(size) }))}
                onChange={(next) => edit(() => setSamples(Number(next)))}
              />
            </div>
          </div>
        )}

        <div className="verify-action-row">
          <button
            type="button"
            className="btn btn-sm"
            disabled={!selection.checks.length || !selection.model}
            onClick={() => void review()}
          >
            查看请求预算
          </button>
          <span className="inline-tip">
            {!selection.model && !selection.checks.length
              ? "填写模型名称并勾选检测项，确认预算后再发请求"
              : !selection.model
                ? "请先填写模型名称"
                : !selection.checks.length
                  ? "请至少勾选 1 个检测项"
                  : "先核对请求预算，确认后再发送实际测试请求"}
          </span>
        </div>
      </fieldset>

      {estimate && (
        <section className="banner" data-level="warning" aria-label="深度核验请求预算" style={{ marginTop: 10 }}>
          <h3 style={{ margin: "0 0 6px", fontSize: 13.5 }}>确认运行预算</h3>
          <p style={{ margin: "0 0 4px" }}>
            最多 {estimate.maxRequests} 次请求，预估输入 {number(estimate.estimatedInputTokens)} Token，输出上限 {number(estimate.maxOutputTokens)} Token。
          </p>
          <p className="brand-sub" style={{ margin: "0 0 8px" }}>
            输入预估不构成费用上限。网关附加内容和分词方式可能增加实际输入。生成和缓存写入可能产生费用，请以服务商账单为准。
          </p>
          <ul className="meta-list" style={{ marginBottom: 10 }}>
            {estimate.checks.map(check => (
              <li key={check.check}>
                {labels[check.check]} · 最多 {check.maxRequests} 次请求，预估输入 {number(check.estimatedInputTokens)} Token，
                输出上限 {number(check.maxOutputTokens)} Token
              </li>
            ))}
          </ul>
          <div className="card-actions" style={{ marginTop: 0 }}>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={blocked || busy || !hasKey || (usesBaseline && !baselineApiKey.trim())}
              onClick={() => void run()}
            >
              确认预算并核验
            </button>
            <button type="button" className="btn btn-sm" onClick={() => setQuote(null)}>取消预算</button>
            {(!hasKey || (usesBaseline && !baselineApiKey.trim())) && (
              <span className="brand-sub">
                {!hasKey ? "请先在上方填写 API Key" : "请先填写基线 API Key"}
              </span>
            )}
          </div>
        </section>
      )}

      {phase === "running" && <p role="status" className="banner" style={{ marginTop: 10 }}>正在核验。可从操作进度栏取消。</p>}

      {parsedError && (
        <div className="banner" data-level="error" role="alert" style={{ marginTop: 10 }}>
          <div>{maskSensitive(parsedError.primary, privacyMode, activeSecrets)}</div>
          {parsedError.detail && (
            <details style={{ marginTop: 6 }}>
              <summary style={{ cursor: "pointer", fontSize: 12 }}>查看技术详情</summary>
              <div className="mono" style={{ marginTop: 4, fontSize: 12 }}>
                {maskSensitive(parsedError.detail, privacyMode, activeSecrets)}
              </div>
            </details>
          )}
        </div>
      )}

      {report && (
        <section aria-label="深度核验结果" className="banner" style={{ marginTop: 12 }}>
          <h3 style={{ margin: "0 0 6px", fontSize: 13.5 }}>观测证据</h3>
          <p style={{ margin: "0 0 4px" }}>
            {protocolNames[report.protocol]} · 计划最多 {report.plannedRequests} 次请求，尝试 {report.attemptedRequests} 次，
            收到 {report.completedRequests} 次 HTTP 响应。
          </p>
          {report.completedRequests === 0 && report.attemptedRequests > 0 && (
            <p className="brand-sub">本轮未收到 HTTP 响应，用量未知。请查看服务商账单确认是否计费。</p>
          )}
          {!privacyMode && (
            <p className="brand-sub" style={{ margin: "0 0 8px" }}>
              模型 {report.model}
              {report.baselineOrigin && <span> · 用户指定基线 {report.baselineOrigin} · {report.baselineModel}</span>}
            </p>
          )}
          <ul className="meta-list" style={{ gap: 10 }}>
            {report.probeReports.map(probe => {
              const badgeClass =
                probe.detail.kind === "baseline"
                  ? conclusionBadgeClass[probe.detail.conclusion]
                  : verdictBadgeClass[probe.verdict];
              const badgeLabel =
                probe.detail.kind === "baseline"
                  ? conclusions[probe.detail.conclusion]
                  : verdicts[probe.verdict];
              return (
                <li key={probe.check} className="surface-muted">
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", flexWrap: "wrap", gap: 6 }}>
                    <strong>{labels[probe.check]}</strong>
                    <span className={`status-badge ${badgeClass}`}>{badgeLabel}</span>
                  </div>
                  <p style={{ margin: "6px 0 4px" }}>{details(probe)}</p>
                  {probe.verdict !== "observed" && probe.check !== "baseline" && probe.requests.length > 0 && (
                    <p className="brand-sub" style={{ margin: "0 0 4px" }}>
                      {probe.requests.map((request, index) =>
                        requestRole(probe.check, index) + " " + httpStatus(request.statusCode)
                      ).join(" · ")}
                    </p>
                  )}
                  <details>
                    <summary style={{ cursor: "pointer" }}>请求与计量记录</summary>
                    <ol style={{ marginTop: 6, paddingLeft: 18 }}>
                      {probe.requests.map((request, index) => (
                        <li key={index} style={{ marginBottom: 4 }}>
                          {request.baseline ? "基线" : "目标"} · {requestRole(probe.check, index)} · {httpStatus(request.statusCode)} · {request.latencyMs} ms
                          {request.usage ? " · 输入 " + number(request.usage.inputTokens) + "／输出 " + number(request.usage.outputTokens) : " · 用量未知"}
                          {!privacyMode && <><br /><code>{request.requestedUrl}</code></>}
                        </li>
                      ))}
                    </ol>
                  </details>
                </li>
              );
            })}
          </ul>
          <p className="brand-sub" style={{ marginTop: 10 }}>
            同一网关的签名回传无法证明上游来源。统计结论只适用于本次样本，即使未发现显著差异，也不能证明模型身份或所有请求都使用同一模型。
            黑盒测试难以可靠识别低比例混用或轻微量化。
          </p>
        </section>
      )}
    </div>
  );

  if (embedded) return content;
  return <section className="card card-compact">{content}</section>;
}
