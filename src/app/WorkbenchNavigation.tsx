export type TabKey = "localize" | "install" | "connect" | "audit";

interface WorkbenchNavigationProps {
  tab: TabKey;
  setTab: (tab: TabKey) => void;
  auditCount: number;
}

export function WorkbenchNavigation({ tab, setTab, auditCount }: WorkbenchNavigationProps) {
  return (
    <nav className="tabs">
      <button
        className={`tab ${tab === "localize" ? "active" : ""}`}
        onClick={() => setTab("localize")}
      >
        ① 汉化与备份管理
      </button>
      <button
        className={`tab ${tab === "install" ? "active" : ""}`}
        onClick={() => setTab("install")}
      >
        ② 安装与运行环境
      </button>
      <button
        className={`tab ${tab === "connect" ? "active" : ""}`}
        onClick={() => setTab("connect")}
      >
        ③ 接口配置
      </button>
      <button
        className={`tab ${tab === "audit" ? "active" : ""}`}
        onClick={() => setTab("audit")}
      >
        ④ 模型核验与审计日志 ({auditCount})
      </button>
    </nav>
  );
}
