import { useLayoutEffect, useRef, useState } from "react";
import { useBusyAction } from "../../shared/BusyButton";
import { resolveFailure } from "../../shared/errorCopy";
import {
  confirmConnectionSwitch, discardConnectionPreview, previewClaudeSessionRepair,
  type ConnectionStatus, type SwitchPreview,
} from "../../shared/ipc";
import { ModalDialog } from "../../ui/ModalDialog";
import type { StepMoreMenuItem } from "../../ui/StepMoreMenu";
import { ClaudeSessionPicker, useSessionTicket } from "./ClaudeSessionPicker";

// Mirror PREVIEW_LIFETIME in src-tauri/src/connections.rs. The native
// confirmation remains authoritative even if the local clock changes.
const lifetime = 300_000;
type Repair = {
  owner: string;
  expires: number;
  timer: number;
  release: () => void;
  writing: boolean;
  preview?: SwitchPreview;
};
type Options = {
  available: boolean;
  installationKey?: string;
  status: ConnectionStatus | null;
  busyKey: string;
  privacyMode: boolean;
  onApplied?: () => void;
};

function discard(preview?: SwitchPreview) {
  if (preview?.confirmation) void discardConnectionPreview(preview.confirmation).catch(() => {});
}

export function useClaudeSessionRepair({
  available, installationKey, status, busyKey, privacyMode, onApplied,
}: Options) {
  const slot = status?.slot;
  const owner = available && status?.hasSavedProvider === true && status.recoveryPending === false &&
    (slot === "Official" || slot === "Provider")
    ? JSON.stringify([installationKey, slot, status.savedProfileId, status.savedKeyHint, status.activeModel])
    : null;
  const busy = useBusyAction(busyKey);
  const active = useRef<Repair | null>(null);
  const [view, setView] = useState<Repair | null>(null);
  const [notice, setNotice] = useState<{ text: string; error: boolean } | null>(null);
  const current = view?.owner === owner ? view : null;
  const selection = useSessionTicket(current?.preview);

  useLayoutEffect(() => {
    setView(null);
    setNotice(null);
    return () => {
      const request = active.current;
      active.current = null;
      if (request && !request.writing) {
        window.clearTimeout(request.timer);
        discard(request.preview);
        request.release();
      }
    };
  }, [owner]);

  function close(request: Repair, message?: string) {
    if (active.current !== request || request.writing) return;
    active.current = null;
    window.clearTimeout(request.timer);
    discard(request.preview);
    request.release();
    setView(null);
    if (message) setNotice({ text: message, error: true });
  }

  async function prepare(request: Repair) {
    try {
      const preview = await previewClaudeSessionRepair();
      if (active.current !== request) {
        discard(preview);
        return;
      }
      request.preview = preview;
      if (Date.now() >= request.expires || preview.from !== slot || preview.to !== slot ||
          preview.synchronizeHistory !== true || preview.providerHost !== null ||
          preview.files.length !== 0 || preview.fields.length !== 0 ||
          !preview.confirmation || !preview.claudeSessions?.source.length || !preview.claudeSessions.target.length) {
        close(request, "会话范围或当前线路已变化，请重新预览会话同步。");
        return;
      }
      setView({ ...request });
    } catch {
      close(request, "无法读取会话同步范围，请核对当前线路和登录状态后重新预览。");
    }
  }

  function open() {
    if (!owner || active.current) return;
    // Reserve the same operation key as ordinary switching through the
    // entire preview, including bucket selection and explicit cancellation.
    return busy.run(() => new Promise<void>(release => {
      const request: Repair = {
        owner, release, writing: false, expires: Date.now() + lifetime,
        timer: window.setTimeout(() => close(request, "会话同步预览已过期，请重新预览。"), lifetime),
      };
      active.current = request;
      setNotice(null);
      setView({ ...request });
      void prepare(request);
    }));
  }

  async function confirm() {
    const request = active.current;
    if (!request || request.writing || request.owner !== owner || !request.preview ||
        request.preview !== current?.preview || !selection.ticket) return;
    if (Date.now() >= request.expires) {
      close(request, "会话同步预览已过期，请重新预览。");
      return;
    }
    request.writing = true;
    window.clearTimeout(request.timer);
    setView({ ...request });
    try {
      const result = await confirmConnectionSwitch("claude-desktop", selection.ticket);
      if (active.current !== request) return;
      if (result !== slot) {
        setNotice({ text: "当前线路已变化，请重新预览会话同步。", error: true });
        return;
      }
      setNotice({ text: "已同步所选 Claude Code 会话，当前线路保持不变。", error: false });
      onApplied?.();
    } catch (error) {
      discard(request.preview);
      if (active.current !== request) return;
      const text = resolveFailure(error).code === "process_running"
        ? "请先退出 Claude Desktop 和 Claude Code，再重新预览会话同步。"
        : "会话同步未完成，请核对当前线路和会话目录后重新预览。";
      setNotice({ text, error: true });
    } finally {
      request.release();
      if (active.current === request) {
        active.current = null;
        setView(null);
      }
    }
  }

  const item: StepMoreMenuItem | null = owner && !busy.pending ? {
    id: "claude-session-repair", label: "重新预览会话同步", opensDialog: true,
    description: "将另一条线路的 Claude Code 会话同步到当前线路", onSelect: open,
  } : null;
  const cancel = () => {
    const request = active.current;
    if (request && request.release === current?.release) close(request);
  };
  return {
    item,
    open: Boolean(current),
    notice: notice && <div className="banner" role={notice.error ? "alert" : "status"}
      data-level={notice.error ? "error" : "info"}>{notice.text}</div>,
    dialog: current && (
      <ModalDialog title="同步 Claude Code 会话" onClose={cancel} closable={!current.writing} actions={<>
        <button type="button" className="btn" disabled={current.writing} onClick={cancel}>取消预览</button>
        {current.preview && <button type="button" className="btn btn-primary"
          disabled={!selection.ticket || current.writing} aria-busy={current.writing}
          onClick={() => void confirm()}>{current.writing ? "正在同步…" : "确认同步会话"}</button>}
      </>}>
        {current.preview?.claudeSessions ? <>
          <p><strong>同步方向　{slot === "Official" ? "服务商 → 官方" : "官方 → 服务商"}</strong></p>
          <p>本次只同步会话，不切换线路，也不修改密钥。请先退出 Claude Desktop 和 Claude Code。</p>
          <ClaudeSessionPicker options={current.preview.claudeSessions} selection={selection} hidden={privacyMode} />
        </> : <p role="status">正在核对当前线路和会话范围…</p>}
      </ModalDialog>
    ),
  };
}
