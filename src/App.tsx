import { useEffect, useState } from "react";
import {
  AllAppsScanReport,
  AsarSummary,
  AuditRecord,
  ModelsCheckReport,
  createAsarBackup,
  getAuditLogs,
  inspectAsarSummary,
  restoreAsarBackup,
  scanAllApps,
  verifyEndpointModels,
} from "./lib/ipc";

type TabKey = "localize" | "install" | "connect" | "audit";

function maskSensitive(text: string | null, privacyMode: boolean): string {
  if (!text) return "未检测到";
  if (!privacyMode) return text;
  return text
    .replace(/([A-Za-z]:\\Users\\)[^\\]+/g, "$1***")
    .replace(/(\/Users\/)[^/]+/g, "$1***")
    .replace(/https?:\/\/[^\s/]+/g, "https://***");
}

export default function App() {
  const [tab, setTab] = useState<TabKey>("localize");
  const [privacyMode, setPrivacyMode] = useState(false);
  const [scan, setScan] = useState<AllAppsScanReport | null>(null);
  const [scanning, setScanning] = useState(false);
  const [asarPreview, setAsarPreview] = useState<AsarSummary | null>(null);
  const [auditLogs, setAuditLogs] = useState<AuditRecord[]>([]);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);

  // Zero-cost verifier form state
  const [protocol, setProtocol] = useState<"openai" | "anthropic">("openai");
  const [baseUrl, setBaseUrl] = useState("https://api.openai.com/v1");
  const [apiKey, setApiKey] = useState("");
  const [checking, setChecking] = useState(false);
  const [verifyReport, setVerifyReport] = useState<ModelsCheckReport | null>(null);

  async function refreshAll() {
    setScanning(true);
    try {
      const report = await scanAllApps();
      setScan(report);
      const logs = await getAuditLogs();
      setAuditLogs(logs);
    } catch (err) {
      setStatusMessage(`扫描失败：${String(err)}`);
    } finally {
      setScanning(false);
    }
  }

  useEffect(() => {
    void refreshAll();
  }, []);

  async function handleInspectAsar(asarPath: string | null) {
    if (!asarPath) return;
    try {
      const summary = await inspectAsarSummary(asarPath);
      setAsarPreview(summary);
      setStatusMessage(`ASAR 预检通过：包含 ${summary.fileCount} 个内嵌文件、${summary.unpackedCount} 个外置文件。`);
    } catch (err) {
      setStatusMessage(`ASAR 预检失败：${String(err)}`);
    }
  }

  async function handleBackup(app: string, asarPath: string | null) {
    if (!asarPath) return;
    try {
      const rec = await createAsarBackup(app, asarPath);
      setStatusMessage(`已完成原始备份，SHA-256: ${rec.beforeSha256?.slice(0, 16)}…`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(`备份失败：${String(err)}`);
    }
  }

  async function handleRestore(app: string, asarPath: string | null) {
    if (!asarPath) return;
    try {
      const rec = await restoreAsarBackup(app, asarPath);
      setStatusMessage(`已从原始备份无损还原，SHA-256: ${rec.afterSha256?.slice(0, 16)}…`);
      await refreshAll();
    } catch (err) {
      setStatusMessage(`还原失败：${String(err)}`);
    }
  }

  async function handleVerifyModels() {
    setChecking(true);
    setVerifyReport(null);
    try {
      const rep = await verifyEndpointModels(baseUrl, apiKey, protocol);
      setVerifyReport(rep);
      setAuditLogs(await getAuditLogs());
    } catch (err) {
      setStatusMessage(`验 Key 失败：${String(err)}`);
    } finally {
      setChecking(false);
    }
  }

  return (
    <div className="app-shell">
      <header className="topbar">
        <div>
          <h1 className="brand-title">
            CCA-App-Manager
            <span className="license-pill">AGPL-3.0-only · 开源可审计</span>
          </h1>
          <p className="brand-sub">
            Codex · Claude · Antigravity 三大 AI 桌面端统一汉化、部署与模型验真工作台（零遥测 · 文件改动全量 SHA-256 留痕）
          </p>
        </div>
        <div className="topbar-actions">
          <button
            className={`btn ${privacyMode ? "btn-privacy-on" : ""}`}
            onClick={() => setPrivacyMode((v) => !v)}
          >
            {privacyMode ? "直播隐私模式：已开启" : "直播隐私模式：关"}
          </button>
          <button className="btn btn-primary" onClick={() => void refreshAll()} disabled={scanning}>
            {scanning ? "扫描中…" : "重新扫描三端"}
          </button>
        </div>
      </header>

      <nav className="tabs">
        <button
          className={`tab ${tab === "localize" ? "active" : ""}`}
          onClick={() => setTab("localize")}
        >
          ① 三端汉化总览
        </button>
        <button
          className={`tab ${tab === "install" ? "active" : ""}`}
          onClick={() => setTab("install")}
        >
          ② 安装与环境
        </button>
        <button
          className={`tab ${tab === "connect" ? "active" : ""}`}
          onClick={() => setTab("connect")}
        >
          ③ 一键接入（中立多端）
        </button>
        <button
          className={`tab ${tab === "audit" ? "active" : ""}`}
          onClick={() => setTab("audit")}
        >
          ④ 验真与审计日志 ({auditLogs.length})
        </button>
      </nav>

      {tab === "localize" && (
        <>
          <div className="grid-3">
            {/* Codex Card */}
            <section className="card">
              <div className="card-header">
                <h2 className="card-title">Codex Desktop / CLI</h2>
                <span className={`status-badge ${scan?.codex.detected ? "status-ok" : "status-missing"}`}>
                  {scan?.codex.detected ? `已探测 (${scan.codex.installKind})` : "未检测到"}
                </span>
              </div>
              <ul className="meta-list">
                <li>
                  <strong>安装路径：</strong>
                  <span className="mono">{maskSensitive(scan?.codex.installRoot ?? null, privacyMode)}</span>
                </li>
                <li>
                  <strong>ASAR 文件：</strong>
                  <span className="mono">{maskSensitive(scan?.codex.asarPath ?? null, privacyMode)}</span>
                </li>
                <li>
                  <strong>Codex CLI：</strong>
                  {scan?.codex.cliDetected ? "已在 PATH 检测到" : "未检测到"} ｜ <strong>原版备份：</strong>
                  {scan?.codex.hasBackup ? "已就绪" : "尚未备份"}
                </li>
              </ul>
              <div className="card-actions">
                <button
                  className="btn"
                  disabled={!scan?.codex.asarPath}
                  onClick={() => void handleInspectAsar(scan?.codex.asarPath ?? null)}
                >
                  预检 ASAR
                </button>
                <button
                  className="btn btn-primary"
                  disabled={!scan?.codex.asarPath || scan?.codex.portableRecommended}
                  onClick={() => void handleBackup("codex", scan?.codex.asarPath ?? null)}
                >
                  备份原版
                </button>
                <button
                  className="btn"
                  disabled={!scan?.codex.hasBackup}
                  onClick={() => void handleRestore("codex", scan?.codex.asarPath ?? null)}
                >
                  一键还原
                </button>
              </div>
              {scan?.codex.notes.map((n, i) => (
                <div className="note-box" key={i}>
                  {n}
                </div>
              ))}
            </section>

            {/* Claude Card */}
            <section className="card">
              <div className="card-header">
                <h2 className="card-title">Claude Desktop / Code</h2>
                <span className={`status-badge ${scan?.claude.detected ? "status-ok" : "status-missing"}`}>
                  {scan?.claude.detected ? `已探测 (${scan.claude.installKind})` : "未检测到"}
                </span>
              </div>
              <ul className="meta-list">
                <li>
                  <strong>安装路径：</strong>
                  <span className="mono">{maskSensitive(scan?.claude.installRoot ?? null, privacyMode)}</span>
                </li>
                <li>
                  <strong>前端包：</strong>
                  <span className="mono">
                    {maskSensitive(scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null, privacyMode)}
                  </span>
                </li>
                <li>
                  <strong>Claude Code：</strong>
                  {scan?.claude.cliDetected ? "已检测到" : "未检测到"} ｜ <strong>残留检查：</strong>
                  {scan?.claude.hasStaleApiKeyHelper ? "发现 apiKeyHelper 残留" : "正常"}
                </li>
              </ul>
              <div className="card-actions">
                <button
                  className="btn"
                  disabled={!(scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath)}
                  onClick={() =>
                    void handleInspectAsar(scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null)
                  }
                >
                  预检 ASAR
                </button>
                <button
                  className="btn btn-primary"
                  disabled={!(scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath)}
                  onClick={() =>
                    void handleBackup("claude", scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null)
                  }
                >
                  备份原版
                </button>
                <button
                  className="btn"
                  disabled={!scan?.claude.hasBackup}
                  onClick={() =>
                    void handleRestore("claude", scan?.claude.frontendAsarPath ?? scan?.claude.appAsarPath ?? null)
                  }
                >
                  一键还原
                </button>
              </div>
              {scan?.claude.notes.map((n, i) => (
                <div className="note-box" key={i}>
                  {n}
                </div>
              ))}
            </section>

            {/* Antigravity Card */}
            <section className="card">
              <div className="card-header">
                <h2 className="card-title">Antigravity Desktop</h2>
                <span className={`status-badge ${scan?.antigravity.detected ? "status-ok" : "status-missing"}`}>
                  {scan?.antigravity.detected ? `已探测 (${scan.antigravity.installKind})` : "未检测到"}
                </span>
              </div>
              <ul className="meta-list">
                <li>
                  <strong>安装路径：</strong>
                  <span className="mono">{maskSensitive(scan?.antigravity.installRoot ?? null, privacyMode)}</span>
                </li>
                <li>
                  <strong>ASAR 文件：</strong>
                  <span className="mono">{maskSensitive(scan?.antigravity.asarPath ?? null, privacyMode)}</span>
                </li>
                <li>
                  <strong>发现缓存目录：</strong>
                  {scan?.antigravity.cacheDirsFound ?? 0} 处 ｜ <strong>原版备份：</strong>
                  {scan?.antigravity.hasBackup ? "已就绪" : "尚未备份"}
                </li>
              </ul>
              <div className="card-actions">
                <button
                  className="btn"
                  disabled={!scan?.antigravity.asarPath}
                  onClick={() => void handleInspectAsar(scan?.antigravity.asarPath ?? null)}
                >
                  预检 ASAR
                </button>
                <button
                  className="btn btn-primary"
                  disabled={!scan?.antigravity.asarPath}
                  onClick={() => void handleBackup("antigravity", scan?.antigravity.asarPath ?? null)}
                >
                  备份原版
                </button>
                <button
                  className="btn"
                  disabled={!scan?.antigravity.hasBackup}
                  onClick={() => void handleRestore("antigravity", scan?.antigravity.asarPath ?? null)}
                >
                  一键还原
                </button>
              </div>
              {scan?.antigravity.notes.map((n, i) => (
                <div className="note-box" key={i}>
                  {n}
                </div>
              ))}
            </section>
          </div>

          {asarPreview && (
            <div className="banner">
              <strong>ASAR 预检快照：</strong>
              <span className="mono">{maskSensitive(asarPreview.path, privacyMode)}</span>
              <br />
              内嵌文件 <strong>{asarPreview.fileCount}</strong> · 外置 unpacked{" "}
              <strong>{asarPreview.unpackedCount}</strong> · 软链 <strong>{asarPreview.symlinkCount}</strong>
              <br />
              Header SHA-256：<span className="mono">{asarPreview.headerSha256}</span>
            </div>
          )}
        </>
      )}

      {tab === "install" && (
        <section className="card">
          <h2 className="card-title">安装与运行环境（阶段一骨架 · 镜像下载待接入）</h2>
          <p className="brand-sub">
            当前系统：{scan?.os ?? "-"} / {scan?.arch ?? "-"} · 全部安装包与热更新词库清单下载前均强制校验 SHA-256。
          </p>
          <ul className="meta-list" style={{ marginTop: 12 }}>
            <li>• <strong>Codex Desktop</strong>：优先使用便携副本模式解包（绕开 WindowsApps 权限锁与商店自动更新覆盖）。</li>
            <li>• <strong>Claude Desktop</strong>：自动区分官方安装目录与 MSIX 布局，汉化前提醒关闭 Claude.exe 与 cowork-svc.exe。</li>
            <li>• <strong>Antigravity Desktop</strong>：保留 unpacked 标记与软链，注入后自动清理多级 Electron 字节码缓存。</li>
          </ul>
        </section>
      )}

      {tab === "connect" && (
        <section className="card">
          <h2 className="card-title">中立多服务商接入规范（不锁站 · 凭据仅存本机）</h2>
          <p className="brand-sub">
            支持官方直连、任意 OpenAI / Anthropic 兼容中转站，或项目维护方预设线路；自动处理常见 401/403 与历史记录丢失坑：
          </p>
          <ul className="meta-list" style={{ marginTop: 12 }}>
            <li>• <strong>Claude Code</strong>：自动去掉 <code>ANTHROPIC_BASE_URL</code> 末尾 <code>/v1</code>、清理换站残留 <code>apiKeyHelper</code>，同步写入 Sonnet / Opus / Haiku / Subagent 映射。</li>
            <li>• <strong>Codex Desktop / CLI</strong>：自动补全末尾 <code>/v1</code> 与 <code>wire_api = "responses"</code>，切线前自动备份并同步 <code>sqlite/state_5.sqlite</code> 与会话 JSONL 首行。</li>
            <li>• <strong>Claude Desktop</strong>：写入独立 3P 网关 <code>configLibrary</code>，自动转换 <code>supports1m</code> 字段。</li>
          </ul>
        </section>
      )}

      {tab === "audit" && (
        <div style={{ display: "grid", gap: 14 }}>
          <section className="card">
            <h2 className="card-title">零成本验 Key（GET /v1/models · 不扣 Token 费用）</h2>
            <p className="brand-sub" style={{ marginBottom: 12 }}>
              可测试任意官方或第三方 API 端点；本工具绝不保存或向第三方上报你输入的 API Key。
            </p>
            <div className="form-grid">
              <div className="field">
                <label>协议类型</label>
                <select
                  value={protocol}
                  onChange={(e) => setProtocol(e.target.value as "openai" | "anthropic")}
                >
                  <option value="openai">OpenAI / Codex 兼容（自动规范 /v1）</option>
                  <option value="anthropic">Anthropic / Claude 兼容（不带 /v1）</option>
                </select>
              </div>
              <div className="field">
                <label>接口根地址（Base URL）</label>
                <input
                  value={privacyMode ? "https://***" : baseUrl}
                  onChange={(e) => setBaseUrl(e.target.value)}
                  disabled={privacyMode}
                  placeholder="https://api.openai.com/v1"
                />
              </div>
            </div>
            <div className="field" style={{ marginBottom: 12 }}>
              <label>API Key（仅本次进程内存使用）</label>
              <input
                type="password"
                value={apiKey}
                onChange={(e) => setApiKey(e.target.value)}
                placeholder="sk-..."
              />
            </div>
            <button
              className="btn btn-primary"
              disabled={checking || !apiKey.trim()}
              onClick={() => void handleVerifyModels()}
            >
              {checking ? "核验中…" : "零成本验证 Key"}
            </button>
            {verifyReport && (
              <div className="banner">
                <strong>{verifyReport.message}</strong>
                {verifyReport.sampleModels.length > 0 && (
                  <div className="mono" style={{ marginTop: 6 }}>
                    示例模型：{verifyReport.sampleModels.join(", ")}
                  </div>
                )}
              </div>
            )}
          </section>

          <section className="card">
            <h2 className="card-title">实时文件审计日志（SHA-256 留痕）</h2>
            {auditLogs.length === 0 ? (
              <p className="brand-sub" style={{ marginTop: 8 }}>
                暂无操作记录；执行扫描、备份、汉化或还原后将在此实时显示前后哈希。
              </p>
            ) : (
              <table className="audit-table">
                <thead>
                  <tr>
                    <th>时间</th>
                    <th>应用</th>
                    <th>动作</th>
                    <th>目标路径</th>
                    <th>说明 / SHA-256</th>
                  </tr>
                </thead>
                <tbody>
                  {auditLogs.map((rec, idx) => (
                    <tr key={idx}>
                      <td className="mono">{rec.timestamp.slice(11, 19)}</td>
                      <td>{rec.app}</td>
                      <td className="mono">{rec.action}</td>
                      <td className="mono">{maskSensitive(rec.targetPath, privacyMode)}</td>
                      <td>
                        {rec.note}
                        {rec.beforeSha256 && (
                          <div className="mono">before: {rec.beforeSha256.slice(0, 16)}…</div>
                        )}
                        {rec.afterSha256 && (
                          <div className="mono">after: {rec.afterSha256.slice(0, 16)}…</div>
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
        </div>
      )}

      {statusMessage && <div className="banner">{statusMessage}</div>}
    </div>
  );
}
