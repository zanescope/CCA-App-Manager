import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { CheckIcon, GlobeIcon } from "../../ui/Icons";
import { downloadSourceLabel, type DownloadSourceProfile } from "./catalogSources";

export interface SourceRouteMenuProps {
  sources: DownloadSourceProfile[];
  activeSourceId: string;
  autoRoute?: boolean;
  activeSourceLabel: string | null;
  privacyMode: boolean;
  disabled?: boolean;
  variant?: "icon" | "button";
  buttonClassName?: string;
  open?: boolean;
  onOpenChange?: (next: boolean) => void;
  onSelect: (id: string) => void;
}

export function SourceRouteMenu({
  sources,
  activeSourceId,
  autoRoute,
  activeSourceLabel,
  privacyMode,
  disabled = false,
  variant = "button",
  buttonClassName,
  open: controlledOpen,
  onOpenChange,
  onSelect,
}: SourceRouteMenuProps) {
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false);
  const [openUpward, setOpenUpward] = useState(false);
  const open = controlledOpen ?? uncontrolledOpen;
  const onOpenChangeRef = useRef(onOpenChange);
  onOpenChangeRef.current = onOpenChange;
  const setOpen = useCallback(
    (next: boolean) => {
      if (controlledOpen === undefined) setUncontrolledOpen(next);
      onOpenChangeRef.current?.(next);
    },
    [controlledOpen],
  );

  const anchorRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (disabled && open) setOpen(false);
  }, [disabled, open, setOpen]);

  useLayoutEffect(() => {
    if (!open || !triggerRef.current) return;
    const rect = triggerRef.current.getBoundingClientRect();
    const estimatedHeight = Math.min(264, sources.length * 36 + 40);
    const spaceBelow = window.innerHeight - rect.bottom - 12;
    const spaceAbove = rect.top - 12;
    setOpenUpward(spaceBelow < estimatedHeight && spaceAbove > spaceBelow);
  }, [open, sources.length]);

  useEffect(() => {
    if (!open) return;
    function onPointerDown(event: MouseEvent) {
      if (anchorRef.current && !anchorRef.current.contains(event.target as Node)) {
        setOpen(false);
      }
    }
    function onKeyDown(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        event.preventDefault();
        setOpen(false);
        triggerRef.current?.focus();
      }
    }
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open, setOpen]);

  if (sources.length < 2) return null;

  const tooltip = autoRoute ? "自动选择下载线路，网络中断时重试并尝试备用节点" : activeSourceLabel ? `切换下载线路（当前：${activeSourceLabel}）` : "切换下载线路";

  return (
    <div ref={anchorRef} className={`source-menu-anchor ${open ? "source-menu-anchor--open" : ""}`}>
      <button
        ref={triggerRef}
        type="button"
        className={
          variant === "icon"
            ? `utility-icon-btn ${open ? "utility-icon-btn--open" : ""}`
            : `${buttonClassName ?? "btn step-inline-btn"} ${open ? "source-menu-trigger--open" : ""}`
        }
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label="切换下载线路"
        title={tooltip}
        disabled={disabled}
        onClick={() => setOpen(!open)}
      >
        {variant === "icon" ? <GlobeIcon size={15} /> : "切换线路"}
      </button>
      {open && (
        <div
          role="menu"
          aria-label="切换下载线路"
          className={`custom-select-menu source-menu${openUpward ? " custom-select-menu--up" : ""}`}
        >
          <div className="custom-select-group-label" role="presentation">
            下载线路 · 三端共用
          </div>
          {autoRoute !== undefined && (
            <button type="button" role="menuitemradio" aria-checked={autoRoute}
              className={`custom-select-option ${autoRoute ? "selected" : ""}`}
              onClick={() => { onSelect(""); setOpen(false); triggerRef.current?.focus(); }}>
              <span className="custom-select-option-label">自动选择 · 失败时切换</span>
              {autoRoute && <span className="custom-select-check" aria-hidden="true"><CheckIcon size={13} /></span>}
            </button>
          )}
          {sources.map((src, index) => {
            const label = downloadSourceLabel(src, privacyMode, index);
            const selected = !autoRoute && src.id === activeSourceId;
            return (
              <button
                key={src.id}
                type="button"
                role="menuitemradio"
                aria-checked={selected}
                className={`custom-select-option ${selected ? "selected" : ""}`}
                onClick={() => {
                  onSelect(src.id);
                  setOpen(false);
                  triggerRef.current?.focus();
                }}
              >
                <span className="custom-select-option-label">{label}</span>
                {selected && (
                  <span className="custom-select-check" aria-hidden="true">
                    <CheckIcon size={13} />
                  </span>
                )}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
