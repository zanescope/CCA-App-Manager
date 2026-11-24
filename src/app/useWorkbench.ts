import { useState } from "react";
import { useAuditLogs } from "../features/audit/useAuditLogs";
import { useLifecycle } from "../features/lifecycle/useLifecycle";
import { useLocalization } from "../features/localization/useLocalization";
import { useVerification } from "../features/verification/useVerification";

// Keep feature state mounted across tab changes, including unfinished verifier inputs.
export function useWorkbench() {
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const audit = useAuditLogs();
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

  return { statusMessage, audit, lifecycle, localization, verification };
}
