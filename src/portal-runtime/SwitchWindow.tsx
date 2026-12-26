import { useEffect, useRef, useState } from "react";
import type { ConnectionSlot, SwitchPreview } from "../shared/ipc/generated";
import { ConnectionPreviewDetails, slotNames } from "../features/connections/ConnectionPreviewDetails";
import { operationError } from "../features/connections/operationError";
import { localPortal, type LocalPortalContext } from "./ipc";
import { ClaudeSessionPicker, useSessionTicket } from "../features/connections/ClaudeSessionPicker";

function discard(preview: SwitchPreview) {
  void localPortal.discard(preview.confirmation).catch(() => {});
}

export function SwitchWindow({ context, clientName, revision, ready, hidden }: {
  context: LocalPortalContext; clientName: string; revision: number; ready: boolean; hidden: boolean;
}) {
  const [preview, setPreview] = useState<{ plan: SwitchPreview; revision: number; hidden: boolean } | null>(null);
  const [error, setError] = useState("");
  const [stage, setStage] = useState<"preview" | "confirming" | "cancelled" | "applied" | "failed">("preview");
  const ticket = useRef<SwitchPreview | null>(null);
  const selection = useSessionTicket(preview?.plan);
  const mounted = useRef(false);
  const target: ConnectionSlot = context.action === "switch_saved_provider" ? "Provider" : "Official";

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  useEffect(() => {
    if (!ready || stage !== "preview") return;
    let active = true;
    setPreview(null);
    setError("");
    localPortal.preview().then(plan => {
      if (!active) { discard(plan); return; }
      if (!plan.confirmation || plan.to !== target || (target === "Provider" && ((!hidden && !plan.providerHost) || plan.from !== "Official"))) {
        discard(plan);
        setError("请重新核对目标线路并生成预览。");
        setStage("failed");
        return;
      }
      ticket.current = plan;
      setPreview({ plan, revision, hidden });
    }).catch(cause => {
      if (active) { setError(operationError(cause)); setStage("failed"); }
    });
    return () => {
      active = false;
      if (ticket.current) { discard(ticket.current); ticket.current = null; }
    };
  }, [ready, revision, hidden, stage, target]);

  async function confirm(plan: SwitchPreview) {
    if (!ready || !selection.ticket || preview?.revision !== revision || preview.hidden !== hidden || ticket.current !== plan) return;
    ticket.current = null;
    setPreview(null);
    setStage("confirming");
    try {
      const applied = await localPortal.confirm(selection.ticket);
      if (!mounted.current) return;
      if (applied !== target) throw new Error();
      setStage("applied");
    } catch (cause) {
      discard(plan);
      if (mounted.current) { setError(operationError(cause)); setStage("failed"); }
    }
  }

  function cancel() {
    if (ticket.current) { discard(ticket.current); ticket.current = null; }
    setPreview(null);
    setStage("cancelled");
  }

  if (stage === "applied") return <p className="panel" role="status">已切换至{slotNames[target]}。</p>;
  if (stage === "cancelled") return <p className="panel" role="status">预览已取消，当前线路保持原样。</p>;
  if (stage === "confirming") return <p role="status">正在切换线路…</p>;
  if (stage === "failed") return <section className="panel"><p role="alert">{error}</p>
    <button type="button" disabled={!ready} onClick={() => setStage("preview")}>重新预览</button></section>;
  const plan = ready && preview?.revision === revision && preview.hidden === hidden ? preview.plan : null;
  return <section className="panel" aria-label="变更预览">
    {plan ? <ConnectionPreviewDetails clientName={clientName} preview={plan} privacyMode={hidden} />
      : <p role="status">正在读取本机变更预览…</p>}
    {plan && target === "Provider" && hidden && !plan.providerHost && <p>已保存的 API 线路 · 目标主机已隐藏</p>}
    {plan?.claudeSessions && <ClaudeSessionPicker options={plan.claudeSessions} selection={selection} hidden={hidden} />}
    <div className="buttons">
      {plan && <button type="button" className="primary" disabled={!selection.ticket} onClick={() => void confirm(plan)}>确认切换</button>}
      <button type="button" onClick={cancel}>取消预览</button>
    </div>
  </section>;
}
