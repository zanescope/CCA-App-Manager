function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function maskSensitive(
  text: string | null,
  privacyMode: boolean,
  secrets: string[] = [],
): string {
  if (!text) return "未检测到";
  if (!privacyMode) return text;

  let masked = text;
  for (const rawSecret of secrets) {
    const secret = rawSecret.trim();
    if (secret.length >= 3) {
      masked = masked.replace(new RegExp(escapeRegExp(secret), "g"), "***");
    }
  }

  return masked
    .replace(/([A-Za-z]:\\{1,2}Users\\{1,2})[^\\\s"']+/gi, "$1***")
    .replace(/(\\{0,1}\/(?:Users|home)\\{0,1}\/)[^/\\\s"']+/gi, "$1***")
    .replace(/https?:\/\/[^\s"'<>()（）【】，,;；]+/gi, "https://***")
    .replace(
      /([?&](?:key|api_key|apikey|token|secret|auth|signature|password)=)[^&\s"'<>()（）]+/gi,
      "$1***",
    )
    .replace(/\b(?:sk-[A-Za-z0-9_-]{6,}|AIza[0-9A-Za-z_-]{8,})\b/g, "***");
}

/**
 * Scrub any echoed occurrence of the exact API key used for a verification request immediately
 * upon receiving the response, so clearing or changing the API key input field later can NEVER
 * re-expose a non-standard-prefix secret from a previous response!
 */
export function scrubReportEchoedSecret<
  T extends {
    message: string;
    finalUrl: string;
    redirectLocation?: string | null;
    sampleModels: string[];
  },
>(report: T, requestSecret: string): T {
  const secret = requestSecret.trim();
  if (secret.length < 3) {
    return report;
  }
  const re = new RegExp(escapeRegExp(secret), "g");
  return {
    ...report,
    message: report.message.replace(re, "***"),
    finalUrl: report.finalUrl.replace(re, "***"),
    redirectLocation: report.redirectLocation ? report.redirectLocation.replace(re, "***") : report.redirectLocation,
    sampleModels: report.sampleModels.map((model) => model.replace(re, "***")),
  };
}

export interface VerifyReportDisplay {
  message: string;
  finalUrl: string;
  redirectLocation: string | null;
  sampleModels: string[];
}

export function formatVerifyReportForDisplay(
  report: {
    message: string;
    finalUrl: string;
    redirectLocation?: string | null;
    sampleModels: string[];
  },
  privacyMode: boolean,
  secrets: string[] = [],
): VerifyReportDisplay {
  return {
    message: maskSensitive(report.message, privacyMode, secrets),
    finalUrl: maskSensitive(report.finalUrl, privacyMode, secrets),
    redirectLocation: report.redirectLocation
      ? maskSensitive(report.redirectLocation, privacyMode, secrets)
      : null,
    sampleModels: report.sampleModels.map((model) => maskSensitive(model, privacyMode, secrets)),
  };
}
