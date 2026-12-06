import { useEffect, useRef, useState } from "react";
import { useAuditLogs } from "../features/audit/useAuditLogs";
import { useLifecycle } from "../features/lifecycle/useLifecycle";
import { useLocalization } from "../features/localization/useLocalization";
import { useVerification } from "../features/verification/useVerification";
import { parseStatusBanner } from "../shared/errorCopy";
import { listenQuitBlocked } from "../shared/ipc";

// Keep feature state mounted across tab changes, including unfinished verifier inputs.
export function useWorkbench(privacyMode = false) {
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  type Notice = { source: string; message: string; level: "error" | "warning" | "info" };
  const [notices, setNotices] = useState<Notice[]>([]);
  const statusOwnerRef = useRef<{ source: string; message: string } | null>(null);
  const statusGeneration = useRef(0);
  const getStatusGeneration = () => statusGeneration.current;

  function publishStatus(source: string, message: string) {
    statusGeneration.current += 1;
    statusOwnerRef.current = message ? { source, message } : null;
    const level = parseStatusBanner(message).isError ? "error" : source === "quit-guard" ? "warning" : "info";
    setNotices((previous) => {
      const others = previous.filter((notice) => notice.source !== source);
      return message ? [...others, { source, message, level }] : others;
    });
    setStatusMessage(message);
  }

  function clearOwnedStatus(source: string, expectedMessage: string) {
    setNotices((previous) => previous.filter((notice) => notice.source !== source || notice.message !== expectedMessage));
    if (
      statusOwnerRef.current &&
      statusOwnerRef.current.source === source &&
      statusOwnerRef.current.message === expectedMessage
    ) {
      statusOwnerRef.current = null;
      // Clearing the banner a retry repaired does not publish a newer message.
      setStatusMessage("");
    }
  }

  const audit = useAuditLogs({
    getStatusGeneration,
    onStatus: (msg) => publishStatus("audit", msg),
    clearOwnedStatus: (expected) => clearOwnedStatus("audit", expected),
    currentStatus: statusMessage,
    privacyMode,
  });
  const lifecycle = useLifecycle({
    getStatusGeneration,
    onStatus: (msg) => publishStatus("lifecycle", msg),
    clearOwnedStatus: (expected) => clearOwnedStatus("lifecycle", expected),
    refreshAuditLogs: (isCurrent) => audit.refreshAuditLogs(undefined, false, isCurrent),
  });
  const localization = useLocalization({
    onStatus: (msg) => publishStatus("localization", msg),
    refreshAll: lifecycle.refreshAll,
    refreshAuditLogs: (isCurrent) => audit.refreshAuditLogs(undefined, false, isCurrent),
  });
  const verification = useVerification({
    onStatus: (msg) => publishStatus("verification", msg),
    clearOwnedStatus: (expected) => clearOwnedStatus("verification", expected),
    refreshAuditLogs: (isCurrent) => audit.refreshAuditLogs(undefined, isCurrent),
  });

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    void listenQuitBlocked((policy) => {
      if (active) {
        publishStatus("quit-guard", `暂时无法关闭窗口：${policy.reason}`);
      }
    }).then((dispose) => {
      if (active) {
        unlisten = dispose;
      } else {
        dispose();
      }
    });
    return () => {
      active = false;
      if (unlisten) {
        unlisten();
      }
    };
  }, []);

  const priority = { error: 0, warning: 1, info: 2 };
  const notifications = [...notices].reverse().sort((a, b) => priority[a.level] - priority[b.level]);
  return { statusMessage, notifications, dismissNotice: clearOwnedStatus, audit, lifecycle, localization, verification };
}
