import { useEffect, useId, useRef, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";

const FOCUSABLE_SELECTOR =
  'button:not([disabled]), input:not([disabled]):not([hidden]), select:not([disabled]), textarea:not([disabled]), a[href], summary, [tabindex]:not([tabindex="-1"])';

interface ModalDialogProps {
  title: string;
  emblem?: ReactNode;
  badge?: ReactNode;
  bodyId?: string;
  splitActions?: boolean;
  descriptionId?: string;
  className?: string;
  trigger?: RefObject<HTMLButtonElement | null>;
  initialFocusRef?: RefObject<HTMLElement | null>;
  role?: "dialog" | "alertdialog";
  closable?: boolean;
  onClose: () => void;
  children: ReactNode;
  actions?: ReactNode;
}

type FocusOptions = Pick<ModalDialogProps, "trigger" | "initialFocusRef" | "closable" | "onClose">;

export function useModalFocus(
  dialog: RefObject<HTMLElement | null>,
  { trigger, initialFocusRef, closable = true, onClose }: FocusOptions,
) {
  const closableRef = useRef(closable);
  closableRef.current = closable;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    const panel = dialog.current;
    if (!panel) return;
    const opener = trigger?.current ?? (document.activeElement instanceof HTMLElement ? document.activeElement : null);
    const stack = openDialogs;
    stack.push(panel);
    (initialFocusRef?.current ?? panel.querySelector<HTMLElement>(FOCUSABLE_SELECTOR) ?? panel).focus();
    const handleKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || stack.at(-1) !== panel) return;
      if (event.key === "Escape" && !event.isComposing && event.keyCode !== 229 && closableRef.current) {
        event.preventDefault();
        onCloseRef.current();
      }
      if (event.key !== "Tab") return;
      const controls = panel.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR);
      if (panel.classList.contains("installer-version-dialog")) {
        const transferButtons = document.querySelectorAll<HTMLButtonElement>(".op-progress-toast button:not([disabled]), .op-tasks-toggle");
        if (transferButtons.length > 0) {
          const cycle = [...controls, ...transferButtons];
          const current = cycle.findIndex(el => el === document.activeElement);
          if (current >= 0) {
            event.preventDefault();
            cycle[(current + (event.shiftKey ? -1 : 1) + cycle.length) % cycle.length].focus();
            return;
          }
        }
      }
      const first = controls[0];
      const last = controls[controls.length - 1];
      if (!first || !last) {
        event.preventDefault();
        panel.focus();
        return;
      }
      if (!panel.contains(document.activeElement) || document.activeElement === (event.shiftKey ? first : last)) {
        event.preventDefault();
        (event.shiftKey ? last : first)?.focus();
      }
    };
    window.addEventListener("keydown", handleKey);
    return () => {
      window.removeEventListener("keydown", handleKey);
      const index = stack.lastIndexOf(panel);
      const wasTop = index === stack.length - 1;
      if (index !== -1) stack.splice(index, 1);
      if (wasTop && opener?.isConnected) opener.focus();
    };
  }, [dialog, initialFocusRef, trigger]);
}

export function ModalDialog({
  title,
  emblem,
  badge,
  bodyId,
  splitActions,
  descriptionId,
  className,
  trigger,
  initialFocusRef,
  role = "dialog",
  closable = true,
  onClose,
  children,
  actions,
}: ModalDialogProps) {
  const titleId = useId();
  const dialog = useRef<HTMLDivElement>(null);
  useModalFocus(dialog, { trigger, initialFocusRef, closable, onClose });

  const content = (
    <div
      className="modal-backdrop"
      onClick={(event) => {
        if (event.target === event.currentTarget && closable) onClose();
      }}
    >
      <div
        ref={dialog}
        tabIndex={-1}
        className={className ? "modal-dialog " + className : "modal-dialog"}
        role={role}
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={descriptionId}
      >
        <div className="modal-header">
          <div className="modal-title-group">
            {emblem && <span className="modal-emblem" aria-hidden="true">{emblem}</span>}
            <h2 className="modal-title" id={titleId}>{title}</h2>
            {badge}
          </div>
          <button
            type="button"
            className="notice-dismiss"
            disabled={!closable}
            aria-label="关闭对话框"
            onClick={onClose}
          >
            ×
          </button>
        </div>
        <div className="modal-body" id={bodyId}>{children}</div>
        {actions && <div className={splitActions ? "modal-actions modal-actions--split" : "modal-actions"}>{actions}</div>}
      </div>
    </div>
  );
  // Escape the scrolled workspace while inheriting the edition's theme.
  const shell = trigger?.current?.closest(".app-shell") ?? (typeof document !== "undefined" && document.querySelector(".app-shell"));
  return shell ? createPortal(content, shell) : content;
}

const openDialogs: HTMLElement[] = [];
