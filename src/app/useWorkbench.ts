import { useEffect, useState } from "react";
import { useAuditLogs } from "../features/audit/useAuditLogs";
import { useLifecycle } from "../features/lifecycle/useLifecycle";
import { useLocalization } from "../features/localization/useLocalization";
import { useVerification } from "../features/verification/useVerification";
import { listenQuitBlocked } from "../shared/ipc";

// Keep feature state mounted across tab changes, including unfinished verifier inputs.
export function useWorkbench() {
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const audit = useAuditLogs({ onStatus: setStatusMessage });
  const lifecycle = useLifecycle({
    onStatus: setStatusMessage,
    refreshAuditLogs: audit.refreshAuditLogs,
  });
  const localization = useLocalization({
    onStatus: setStatusMessage,
    refreshAll: lifecycle.refreshAll,
  });
  const verification = useVerification({
    onStatus: setStatusMessage,
    refreshAuditLogs: audit.refreshAuditLogs,
  });

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;
    void listenQuitBlocked((policy) => {
      if (active) {
        setStatusMessage(`暂时无法关闭窗口：${policy.reason}`);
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

  return { statusMessage, audit, lifecycle, localization, verification };
}
