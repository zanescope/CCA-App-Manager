import { Fragment, useEffect, useRef, useState, type RefObject } from "react";
import { MoreHorizontalIcon } from "./Icons";

export interface StepMoreMenuItem {
  id: string;
  label: string;
  description?: string;
  group?: string;
  opensDialog?: boolean;
  disabled?: boolean;
  onSelect: () => void | Promise<void>;
}

export interface StepMoreMenuProps {
  ariaLabel: string;
  items: StepMoreMenuItem[];
  disabled?: boolean;
  onOpenChange?: (open: boolean) => void;
  triggerRef?: RefObject<HTMLButtonElement | null>;
}

export function StepMoreMenu({
  ariaLabel,
  items,
  disabled = false,
  onOpenChange,
  triggerRef: externalTrigger,
}: StepMoreMenuProps) {
  const [open, setOpen] = useState(false);
  const anchorRef = useRef<HTMLDivElement>(null);
  const internalTrigger = useRef<HTMLButtonElement>(null);
  const triggerRef = externalTrigger ?? internalTrigger;

  const updateOpen = (next: boolean) => {
    setOpen(next);
    onOpenChange?.(next);
  };

  useEffect(() => {
    if (!open) return;
    function onPointerDown(event: MouseEvent) {
      if (anchorRef.current && !anchorRef.current.contains(event.target as Node)) {
        updateOpen(false);
      }
    }
    function onKeyDown(event: globalThis.KeyboardEvent) {
      if (event.key === "Escape") {
        event.preventDefault();
        updateOpen(false);
        triggerRef.current?.focus();
      }
    }
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  if (items.length === 0) return null;

  return (
    <div ref={anchorRef} className={`source-menu-anchor ${open ? "source-menu-anchor--open" : ""}`}>
      <button
        ref={triggerRef}
        type="button"
        className={`btn step-inline-btn step-more-btn ${open ? "source-menu-trigger--open" : ""}`}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label={ariaLabel}
        title={ariaLabel}
        disabled={disabled}
        onClick={() => updateOpen(!open)}
      >
        <MoreHorizontalIcon size={15} />
      </button>
      {open && (
        <div role="menu" aria-label={ariaLabel} className="custom-select-menu step-more-menu">
          {items.map((item, index) => (
            <Fragment key={item.id}>
              {index > 0 && items[index - 1].group !== item.group && <div role="separator" />}
              <button
                type="button"
                role="menuitem"
                className="custom-select-option"
                title={item.description}
                aria-description={item.description}
                aria-haspopup={item.opensDialog ? "dialog" : undefined}
                disabled={disabled || item.disabled}
                onClick={() => {
                  updateOpen(false);
                  void item.onSelect();
                }}
              >
                <span className="custom-select-option-label">{item.label}</span>
              </button>
            </Fragment>
          ))}
        </div>
      )}
    </div>
  );
}
