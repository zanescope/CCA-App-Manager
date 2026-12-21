import type { KeyboardEvent } from "react";

export function handleTabListKeyDown<T extends string>(
  event: KeyboardEvent<HTMLElement>,
  order: readonly T[],
  current: T,
  onSelect: (next: T) => void,
) {
  const idx = order.indexOf(current);
  if (idx < 0) return;
  let nextIdx: number;
  switch (event.key) {
    case "ArrowRight": nextIdx = (idx + 1) % order.length; break;
    case "ArrowLeft": nextIdx = (idx - 1 + order.length) % order.length; break;
    case "Home": nextIdx = 0; break;
    case "End": nextIdx = order.length - 1; break;
    default: return;
  }
  event.preventDefault();
  onSelect(order[nextIdx]);
  event.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')[nextIdx]?.focus();
}
