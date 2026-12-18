import { useEffect, useId, useRef, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";

interface ConnectionDialogProps {
  title: string;
  descriptionId: string;
  trigger: RefObject<HTMLButtonElement | null>;
  onClose: () => void;
  children: ReactNode;
  actions?: ReactNode;
}

export function ConnectionDialog({ title, descriptionId, trigger, onClose, children, actions }: ConnectionDialogProps) {
  const titleId = useId();
  const dialog = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const panel = dialog.current;
    if (!panel) return;
    const opener = trigger.current;
    panel.querySelector("button")?.focus();
    const handleKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.isComposing) {
        event.preventDefault();
        onClose();
      }
      if (event.key !== "Tab") return;
      const controls = panel.querySelectorAll<HTMLElement>("button:enabled, input:enabled:not([hidden])");
      const first = controls[0];
      const last = controls[controls.length - 1];
      if (!panel.contains(document.activeElement) || document.activeElement === (event.shiftKey ? first : last)) {
        event.preventDefault();
        (event.shiftKey ? last : first)?.focus();
      }
    };
    window.addEventListener("keydown", handleKey);
    return () => {
      window.removeEventListener("keydown", handleKey);
      if (opener?.isConnected) opener.focus();
    };
  }, [onClose, trigger]);

  const content = (
    <div
      className="modal-backdrop"
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={dialog}
        className="modal-dialog"
        style={{ maxHeight: "100%", overflowY: "auto" }}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={descriptionId}
      >
        <div className="modal-header">
          <h2 className="modal-title" id={titleId}>{title}</h2>
          <button type="button" className="notice-dismiss" aria-label="关闭对话框" onClick={onClose}>×</button>
        </div>
        <div className="modal-body">{children}</div>
        {actions && <div className="modal-actions">{actions}</div>}
      </div>
    </div>
  );
  // Escape the scrolled workspace while inheriting the edition's theme.
  const shell = trigger.current?.closest(".app-shell");
  return shell ? createPortal(content, shell) : content;
}
