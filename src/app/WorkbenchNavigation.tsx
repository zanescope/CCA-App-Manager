import { memo } from "react";
import { LayersIcon, SlidersIcon, SparklesIcon, TrashIcon } from "../ui/Icons";

export type TabKey = "start" | "clean" | "portal" | "advanced";

interface WorkbenchNavigationProps {
  tab: TabKey;
  setTab: (tab: TabKey) => void;
  updateCount?: number;
  portalLabel?: string;
}

export const WorkbenchNavigation = memo(function WorkbenchNavigation({
  tab,
  setTab,
  updateCount = 0,
  portalLabel,
}: WorkbenchNavigationProps) {
  const hasPortal = Boolean(portalLabel);
  return (
    <nav className="tabs" aria-label="主导航">
      <button
        type="button"
        className={`nav-item ${tab === "start" ? "active" : ""}`}
        aria-current={tab === "start" ? "page" : undefined}
        title="开始使用（Ctrl+1）"
        onClick={() => setTab("start")}
      >
        <span className="tab-main">
          <LayersIcon size={14} />
          <span>开始使用</span>
        </span>
        {updateCount > 0 && (
          <span className="nav-count-dot" title={`发现 ${updateCount} 个客户端可更新`} aria-hidden="true" />
        )}
      </button>

      <button
        type="button"
        className={`nav-item ${tab === "clean" ? "active" : ""}`}
        aria-current={tab === "clean" ? "page" : undefined}
        title="清理与卸载（Ctrl+2）"
        onClick={() => setTab("clean")}
      >
        <span className="tab-main">
          <TrashIcon size={14} />
          <span>清理与卸载</span>
        </span>
      </button>

      {portalLabel && (
        <button
          type="button"
          className={`nav-item ${tab === "portal" ? "active" : ""}`}
          aria-current={tab === "portal" ? "page" : undefined}
          title={`${portalLabel}（Ctrl+3）`}
          onClick={() => setTab("portal")}
        >
          <span className="tab-main">
            <SparklesIcon size={14} />
            <span>{portalLabel}</span>
          </span>
        </button>
      )}

      <button
        type="button"
        className={`nav-item nav-item--quiet ${tab === "advanced" ? "active" : ""}`}
        aria-current={tab === "advanced" ? "page" : undefined}
        title={`高级工具（Ctrl+${hasPortal ? "4" : "3"}）`}
        onClick={() => setTab("advanced")}
      >
        <span className="tab-main">
          <SlidersIcon size={14} />
          <span>高级工具</span>
        </span>
      </button>
    </nav>
  );
});
