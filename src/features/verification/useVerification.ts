import { useState } from "react";
import { formatFailureBanner } from "../../shared/errorCopy";
import { ModelsCheckReport, verifyEndpointModels, type VerificationProfileRef } from "../../shared/ipc";
import { scrubReportEchoedSecret } from "../../shared/privacy";

interface VerificationDependencies {
  onStatus: (message: string) => void;
  clearOwnedStatus?: (expectedMessage: string) => void;
  refreshAuditLogs: (isCurrent: () => boolean) => Promise<void>;
}

export type VerificationProtocol = "openai" | "anthropic" | "gemini";

export const DEFAULT_VERIFICATION_URLS: Record<VerificationProtocol, string> = {
  openai: "https://api.openai.com/v1",
  anthropic: "https://api.anthropic.com",
  gemini: "https://generativelanguage.googleapis.com",
};

/** An edit may keep a manual key only if its original HTTP(S) origin is unchanged. */
export function changesCredentialOrigin(previous: string, next: string): boolean {
  if (!previous.trim() || previous === next) return false;
  try {
    const source = new URL(previous);
    const target = new URL(next);
    return !["https:", "http:"].includes(source.protocol) ||
      target.protocol !== source.protocol || target.origin !== source.origin;
  } catch {
    // An incomplete replacement must not bridge two otherwise distinct origins.
    return true;
  }
}

/**
 * Comparison token for re-entered credentials. Clearing the input leaves no raw key in mounted state.
 */
function fingerprintCredential(raw: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b1;
  for (let i = 0; i < raw.length; i += 1) {
    const code = raw.charCodeAt(i);
    h1 ^= code;
    h1 = Math.imul(h1, 0x01000193) >>> 0;
    h2 = Math.imul(h2 ^ code, 0x85ebca6b) >>> 0;
  }
  return `${raw.length}:${h1.toString(16)}:${h2.toString(16)}`;
}

export function useVerification({
  onStatus: setStatusMessage,
  clearOwnedStatus,
  refreshAuditLogs,
}: VerificationDependencies) {
  const [protocol, setProtocolRaw] = useState<VerificationProtocol>("openai");
  const [baseUrl, setBaseUrlRaw] = useState(DEFAULT_VERIFICATION_URLS.openai);
  const [apiKey, setApiKeyRaw] = useState("");
  const [checking, setChecking] = useState(false);
  const [allowSameOriginRedirects, setAllowSameOriginRedirects] = useState(false);
  const [verifyReport, setVerifyReport] = useState<ModelsCheckReport | null>(null);
  // Keep one tracker per mount. Only the credential fingerprint outlives the request.
  const [tracker] = useState<{
    requestSeq: number;
    lastVerifyError: string | null;
    activeKeyDigest: string | null;
  }>({
    requestSeq: 0,
    lastVerifyError: null,
    activeKeyDigest: null,
  });

  function publishVerifyError(message: string) {
    tracker.lastVerifyError = message;
    setStatusMessage(message);
  }

  function clearOwnedVerifyError() {
    const owned = tracker.lastVerifyError;
    if (owned === null) {
      return;
    }
    tracker.lastVerifyError = null;
    if (clearOwnedStatus) {
      clearOwnedStatus(owned);
    } else {
      setStatusMessage("");
    }
  }

  function invalidateReport() {
    tracker.requestSeq += 1;
    tracker.activeKeyDigest = null;
    setVerifyReport(null);
    setChecking(false);
    clearOwnedVerifyError();
  }

  function setProtocol(next: VerificationProtocol) {
    if (next === protocol) return;
    const trimmedUrl = baseUrl.trim();
    if (!trimmedUrl || trimmedUrl === DEFAULT_VERIFICATION_URLS[protocol]) {
      setBaseUrl(DEFAULT_VERIFICATION_URLS[next]);
    } else {
      invalidateReport();
    }
    setProtocolRaw(next);
  }

  function setBaseUrl(next: string) {
    if (next === baseUrl) return;
    if (changesCredentialOrigin(baseUrl, next)) setApiKeyRaw("");
    setAllowSameOriginRedirects(false);
    invalidateReport();
    setBaseUrlRaw(next);
  }

  function setApiKey(next: string) {
    const trimmed = next.trim();
    if (trimmed !== "") {
      const nextDigest = fingerprintCredential(next);
      if (tracker.activeKeyDigest !== null && nextDigest !== tracker.activeKeyDigest) {
        invalidateReport();
      }
    }
    setApiKeyRaw(next);
  }

  function fillEndpoint(next: VerificationProtocol, url: string) {
    invalidateReport();
    setAllowSameOriginRedirects(false);
    setProtocolRaw(next);
    setBaseUrlRaw(url);
    setApiKeyRaw("");
  }

  async function handleVerifyModels(profile?: VerificationProfileRef) {
    const reqSeq = ++tracker.requestSeq;
    const requestKey = apiKey;
    const requestUrl = baseUrl;
    const requestProtocol = protocol;
    setAllowSameOriginRedirects(false);
    tracker.activeKeyDigest = fingerprintCredential(requestKey);
    setChecking(true);
    setVerifyReport(null);
    try {
      const rep = profile
        ? await verifyEndpointModels(requestUrl, "", requestProtocol, allowSameOriginRedirects, profile)
        : await verifyEndpointModels(requestUrl, requestKey, requestProtocol, allowSameOriginRedirects);
      if (reqSeq === tracker.requestSeq) {
        clearOwnedVerifyError();
        setVerifyReport(scrubReportEchoedSecret(rep, requestKey));
      }
    } catch (err) {
      if (reqSeq === tracker.requestSeq) {
        publishVerifyError(formatFailureBanner("接口核验失败", err));
      }
      return;
    } finally {
      if (reqSeq === tracker.requestSeq) {
        setChecking(false);
      }
    }

    // Every successful backend request persisted an audit row, even if its UI context changed.
    const isCurrent = () => reqSeq === tracker.requestSeq;
    try {
      await refreshAuditLogs(isCurrent);
    } catch (auditErr) {
      if (isCurrent()) {
        setStatusMessage(formatFailureBanner("读取审计日志失败", auditErr));
      }
    }
  }

  return {
    protocol,
    setProtocol,
    baseUrl,
    setBaseUrl,
    apiKey,
    setApiKey,
    checking,
    verifyReport,
    handleVerifyModels,
    fillEndpoint,
    allowSameOriginRedirects,
    setAllowSameOriginRedirects,
  };
}

export type VerificationController = ReturnType<typeof useVerification>;
