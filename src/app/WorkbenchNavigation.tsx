import { ActivityIcon, FileTextIcon, LayersIcon, PackageIcon, PlugIcon, SparklesIcon } from "../ui/Icons";

export type TabKey = "localize" | "install" | "connect" | "verify" | "audit" | "portal";

interface WorkbenchNavigationProps {
  tab: TabKey;
  setTab: (tab: TabKey) => void;
  auditCount: number;
  updateCount?: number;
  portalLabel?: string;
}

export function WorkbenchNavigation({
  tab,
  setTab,
  auditCount,
  updateCount = 0,
  portalLabel,
}: WorkbenchNavigationProps) {
  return (
    <nav className="tabs" aria-label="主导航">
      <button
        type="button"
        className={`tab ${tab === "localize" ? "active" : ""}`}
        onClick={() => setTab("localize")}
      >
        <span className="tab-main">
          <LayersIcon size={15} />
          <span>汉化与备份</span>
        </span>
      </button>
      <button
        type="button"
        className={`tab ${tab === "install" ? "active" : ""}`}
        onClick={() => setTab("install")}
      >
        <span className="tab-main">
          <PackageIcon size={15} />
          <span>安装与更新</span>
        </span>
        {updateCount > 0 && (
          <span className="nav-badge nav-badge-warn" title={`发现 ${updateCount} 个客户端可更新`}>
            {updateCount}
          </span>
        )}
      </button>
      <button
        type="button"
        className={`tab ${tab === "connect" ? "active" : ""}`}
        onClick={() => setTab("connect")}
      >
        <span className="tab-main">
          <PlugIcon size={15} />
          <span>接口配置</span>
        </span>
      </button>
      <button
        type="button"
        className={`tab ${tab === "verify" ? "active" : ""}`}
        onClick={() => setTab("verify")}
      >
        <span className="tab-main">
          <ActivityIcon size={15} />
          <span>模型核验</span>
        </span>
      </button>
      <button
        type="button"
        className={`tab ${tab === "audit" ? "active" : ""}`}
        onClick={() => setTab("audit")}
      >
        <span className="tab-main">
          <FileTextIcon size={15} />
          <span>日志与词库</span>
        </span>
        {auditCount > 0 && <span className="nav-badge">{auditCount > 99 ? "99+" : auditCount}</span>}
      </button>
      {portalLabel && (
        <button
          type="button"
          className={`tab tab-portal ${tab === "portal" ? "active" : ""}`}
          onClick={() => setTab("portal")}
        >
          <span className="tab-main">
            <SparklesIcon size={15} />
            <span>{portalLabel}</span>
          </span>
        </button>
      )}
    </nav>
  );
}
