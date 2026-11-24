import { useState } from "react";
import { AuditRecord, getAuditLogs } from "../../shared/ipc";

export function useAuditLogs() {
  const [auditLogs, setAuditLogs] = useState<AuditRecord[]>([]);

  async function refreshAuditLogs() {
    setAuditLogs(await getAuditLogs());
  }

  return { auditLogs, refreshAuditLogs };
}
