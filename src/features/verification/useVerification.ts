import { useState } from "react";
import { formatFailureBanner } from "../../shared/errorCopy";
import { ModelsCheckReport, verifyEndpointModels } from "../../shared/ipc";
import { scrubReportEchoedSecret } from "../../shared/privacy";

interface VerificationDependencies {
  onStatus: (message: string) => void;
  refreshAuditLogs: () => Promise<void>;
}

export type VerificationProtocol = "openai" | "anthropic" | "gemini";

export function useVerification({ onStatus: setStatusMessage, refreshAuditLogs }: VerificationDependencies) {
  const [protocol, setProtocol] = useState<VerificationProtocol>("openai");
  const [baseUrl, setBaseUrl] = useState("https://api.openai.com/v1");
  const [apiKey, setApiKey] = useState("");
  const [checking, setChecking] = useState(false);
  const [verifyReport, setVerifyReport] = useState<ModelsCheckReport | null>(null);

  async function handleVerifyModels() {
    const requestKey = apiKey;
    setChecking(true);
    setVerifyReport(null);
    try {
      const rep = await verifyEndpointModels(baseUrl, requestKey, protocol);
      setVerifyReport(scrubReportEchoedSecret(rep, requestKey));
      await refreshAuditLogs();
    } catch (err) {
      setStatusMessage(formatFailureBanner("接口核验失败", err));
    } finally {
      setChecking(false);
    }
  }

  return { protocol, setProtocol, baseUrl, setBaseUrl, apiKey, setApiKey, checking, verifyReport, handleVerifyModels };
}

export type VerificationController = ReturnType<typeof useVerification>;
