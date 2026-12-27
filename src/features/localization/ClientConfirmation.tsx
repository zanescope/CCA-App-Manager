import { useId, useRef, type ReactNode } from "react";
import { ClientBrandLogo } from "../../ui/Icons";
import { ModalDialog } from "../../ui/ModalDialog";
import type { ClientKey } from "./clientMetadata";

export function ClientConfirmation({ client, busy, title, lead, tip, confirmLabel, pendingLabel, confirmDisabled,
  onCancel, onConfirm, children }: {
  client: ClientKey;
  busy: boolean;
  title: string;
  lead: string;
  tip: string;
  confirmLabel: string;
  pendingLabel: string;
  confirmDisabled?: boolean;
  onCancel: () => void;
  onConfirm: () => Promise<void>;
  children: ReactNode;
}) {
  const description = useId();
  const confirm = useRef<HTMLButtonElement>(null);
  return (
    <ModalDialog
      role="alertdialog"
      title={title}
      emblem={<ClientBrandLogo client={client} size={18} />}
      initialFocusRef={confirm}
      bodyId={description}
      descriptionId={description}
      closable={!busy}
      onClose={onCancel}
      actions={<>
        <button type="button" ref={confirmDisabled ? confirm : undefined} className="btn" disabled={busy} onClick={onCancel}>取消</button>
        <button type="button" ref={confirmDisabled ? undefined : confirm} className="btn btn-primary"
          disabled={busy || confirmDisabled} aria-busy={busy} onClick={() => void onConfirm()}>
          {busy && <span className="btn-spinner" aria-hidden="true" />}
          {busy ? pendingLabel : confirmLabel}
        </button>
      </>}
    >
      <p className="modal-lead">{lead}</p>
      {children}
      <p className="inline-tip m-0">{tip}</p>
    </ModalDialog>
  );
}
