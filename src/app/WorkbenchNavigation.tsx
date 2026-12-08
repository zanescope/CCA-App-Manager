import { memo } from "react";
import { ActivityIcon, FileTextIcon, LayersIcon, PlugIcon, SparklesIcon } from "../ui/Icons";

export type TabKey = "localize" | "connect" | "verify" | "audit" | "portal";

interface WorkbenchNavigationProps {
  tab: TabKey;
  setTab: (tab: TabKey) => void;
  auditCount: number;
  updateCount?: number;
  portalLabel?: string;
}

export const WorkbenchNavigation = memo(function WorkbenchNavigation({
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
        aria-current={tab === "localize" ? "page" : undefined}
        title="应用管理（Ctrl+1）"
        onClick={() => setTab("localize")}
      >
        <span className="tab-main">
          <LayersIcon size={15} />
          <span>应用管理</span>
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
        aria-current={tab === "connect" ? "page" : undefined}
        title="接口配置（Ctrl+2）"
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
        aria-current={tab === "verify" ? "page" : undefined}
        title="模型核验（Ctrl+3）"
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
        aria-current={tab === "audit" ? "page" : undefined}
        title="日志与词库（Ctrl+4）"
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
          aria-current={tab === "portal" ? "page" : undefined}
          title={`${portalLabel}（Ctrl+5）`}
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
});
