export function ConnectionsPage() {
  return (
    <section className="card">
      <h2 className="card-title">多服务商接口配置（规划中 · 凭据仅保存在本机）</h2>
      <p className="brand-sub">
        支持官方直连、任意 OpenAI 或 Anthropic 兼容服务商，或发行版预置配置；写入前展示变更对比，并自动避免常见的鉴权冲突与历史记录丢失问题：
      </p>
      <ul className="meta-list" style={{ marginTop: 12 }}>
        <li>
          • <strong>Claude Code</strong>：自动移除 <code>ANTHROPIC_BASE_URL</code> 末尾多余的 <code>/v1</code>，清理旧服务商残留的 <code>apiKeyHelper</code> 字段，并补全 Sonnet、Opus、Haiku 与 Subagent 模型映射。
        </li>
        <li>
          • <strong>Codex Desktop / CLI</strong>：规范补全末尾 <code>/v1</code> 与 <code>wire_api = "responses"</code>；切换服务商前先备份并同步 <code>sqlite/state_5.sqlite</code> 与会话记录首行。
        </li>
        <li>
          • <strong>Claude Desktop</strong>：写入独立的第三方网关配置文件 <code>configLibrary</code>，并自动转换 <code>supports1m</code> 字段。
        </li>
      </ul>
    </section>
  );
}
