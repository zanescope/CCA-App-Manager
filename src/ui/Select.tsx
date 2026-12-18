import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { CheckIcon, ChevronDownIcon } from "./Icons";

export interface SelectOption {
  value: string;
  label: string;
  group?: string;
  badge?: string;
  disabled?: boolean;
}

export interface SelectProps {
  id?: string;
  value: string;
  options: SelectOption[];
  onChange: (value: string) => void;
  disabled?: boolean;
  ariaLabel?: string;
  placeholder?: string;
  size?: "md" | "sm";
  className?: string;
}

export function Select({
  id,
  value,
  options,
  onChange,
  disabled = false,
  ariaLabel,
  placeholder = "请选择",
  size = "md",
  className = "",
}: SelectProps) {
  const uid = useId();
  const listboxId = `${uid}-listbox`;
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  const [open, setOpen] = useState(false);
  const [openUpward, setOpenUpward] = useState(false);
  const [highlightedIndex, setHighlightedIndex] = useState(-1);
  const highlightedRef = useRef(-1);

  function updateHighlighted(next: number) {
    highlightedRef.current = next;
    setHighlightedIndex(next);
  }

  const selectedIndex = useMemo(
    () => options.findIndex((opt) => opt.value === value),
    [options, value],
  );
  const selectedOption = selectedIndex >= 0 ? options[selectedIndex] : options[0] ?? null;

  useEffect(() => {
    if (disabled && open) {
      setOpen(false);
    }
  }, [disabled, open]);

  useEffect(() => {
    if (!open) return;
    function handleOutsidePointer(event: MouseEvent) {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) {
        setOpen(false);
      }
    }
    document.addEventListener("mousedown", handleOutsidePointer);
    return () => document.removeEventListener("mousedown", handleOutsidePointer);
  }, [open]);

  useLayoutEffect(() => {
    if (!open || !triggerRef.current) return;
    const rect = triggerRef.current.getBoundingClientRect();
    const estimatedHeight = Math.min(264, options.length * 38 + 20);
    const spaceBelow = window.innerHeight - rect.bottom - 12;
    const spaceAbove = rect.top - 12;
    setOpenUpward(spaceBelow < estimatedHeight && spaceAbove > spaceBelow);
  }, [open, options.length]);

  useEffect(() => {
    if (!open || highlightedIndex < 0 || !menuRef.current) return;
    const target = menuRef.current.querySelector<HTMLElement>(`[data-option-index="${highlightedIndex}"]`);
    target?.scrollIntoView?.({ block: "nearest" });
  }, [open, highlightedIndex]);

  function findNextEnabled(start: number, delta: 1 | -1): number {
    if (options.length === 0) return -1;
    for (let step = 1; step <= options.length; step++) {
      const idx = (start + delta * step + options.length) % options.length;
      if (!options[idx].disabled) return idx;
    }
    return -1;
  }

  function firstEnabledIndex(): number {
    return options.findIndex((opt) => !opt.disabled);
  }

  function lastEnabledIndex(): number {
    for (let i = options.length - 1; i >= 0; i--) {
      if (!options[i].disabled) return i;
    }
    return -1;
  }

  function openMenu() {
    if (disabled || options.length === 0) return;
    const initial =
      selectedIndex >= 0 && !options[selectedIndex]?.disabled ? selectedIndex : firstEnabledIndex();
    updateHighlighted(initial);
    setOpen(true);
  }

  function commitSelection(option: SelectOption) {
    if (option.disabled) return;
    setOpen(false);
    if (option.value !== value) {
      onChange(option.value);
    }
    triggerRef.current?.focus();
  }

  function handleKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (disabled) return;
    if (!open) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        openMenu();
      }
      return;
    }

    if (event.key === "Escape") {
      event.preventDefault();
      setOpen(false);
      triggerRef.current?.focus();
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      updateHighlighted(findNextEnabled(highlightedRef.current < 0 ? -1 : highlightedRef.current, 1));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      updateHighlighted(findNextEnabled(highlightedRef.current < 0 ? 0 : highlightedRef.current, -1));
    } else if (event.key === "Home") {
      event.preventDefault();
      updateHighlighted(firstEnabledIndex());
    } else if (event.key === "End") {
      event.preventDefault();
      updateHighlighted(lastEnabledIndex());
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      const idx = highlightedRef.current;
      if (idx >= 0 && options[idx]) {
        commitSelection(options[idx]);
      } else {
        setOpen(false);
      }
    } else if (event.key === "Tab") {
      setOpen(false);
    }
  }

  // Group contiguous options by `group` while preserving original order.
  const renderedRows: Array<
    | { kind: "group"; label: string; key: string; hasDivider: boolean }
    | { kind: "option"; option: SelectOption; index: number }
  > = [];
  let lastGroup: string | undefined;
  options.forEach((option, index) => {
    const group = option.group?.trim() || undefined;
    if (group && group !== lastGroup) {
      renderedRows.push({
        kind: "group",
        label: group,
        key: `group-${index}-${group}`,
        hasDivider: renderedRows.length > 0,
      });
    }
    lastGroup = group;
    renderedRows.push({ kind: "option", option, index });
  });

  const activeDescendantId =
    open && highlightedIndex >= 0 ? `${uid}-opt-${highlightedIndex}` : undefined;

  return (
    <div
      ref={rootRef}
      className={`custom-select custom-select--${size} ${open ? "custom-select--open" : ""} ${className}`.trim()}
    >
      <button
        ref={triggerRef}
        id={id}
        type="button"
        role="combobox"
        aria-label={ariaLabel}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listboxId : undefined}
        aria-activedescendant={activeDescendantId}
        data-value={selectedOption ? selectedOption.value : value}
        className="custom-select-trigger"
        disabled={disabled}
        onClick={() => (open ? setOpen(false) : openMenu())}
        onKeyDown={handleKeyDown}
      >
        <span className="custom-select-label">{selectedOption ? selectedOption.label : placeholder}</span>
        <ChevronDownIcon
          size={size === "sm" ? 13 : 14}
          className={`custom-select-chevron ${open ? "open" : ""}`}
        />
      </button>

      {open && (
        <div
          ref={menuRef}
          id={listboxId}
          role="listbox"
          aria-label={ariaLabel}
          className={`custom-select-menu ${openUpward ? "custom-select-menu--up" : ""}`}
        >
          {renderedRows.map((row) => {
            if (row.kind === "group") {
              return (
                <div
                  key={row.key}
                  className={`custom-select-group-label ${row.hasDivider ? "has-divider" : ""}`}
                  role="presentation"
                >
                  {row.label}
                </div>
              );
            }
            const { option, index } = row;
            const isSelected = option.value === value;
            const isHighlighted = index === highlightedIndex;
            return (
              <button
                key={`${option.value}-${index}`}
                id={`${uid}-opt-${index}`}
                type="button"
                role="option"
                aria-selected={isSelected}
                data-value={option.value}
                data-option-index={index}
                disabled={option.disabled}
                className={`custom-select-option ${isSelected ? "selected" : ""} ${isHighlighted ? "highlighted" : ""}`}
                onMouseEnter={() => {
                  if (!option.disabled) updateHighlighted(index);
                }}
                onMouseDown={(event) => {
                  // Prevent trigger blur flicker before selection commits
                  event.preventDefault();
                }}
                onClick={() => commitSelection(option)}
              >
                <span className="custom-select-option-label">{option.label}</span>
                {option.badge && <span className="custom-select-badge">{option.badge}</span>}
                {isSelected && <CheckIcon size={14} className="custom-select-check" />}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
