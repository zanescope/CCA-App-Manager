function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function isHardUrlStop(ch: string): boolean {
  return (
    /\s/.test(ch) ||
    ch === '"' ||
    ch === "\\" ||
    ch === "<" ||
    ch === ">" ||
    ch === "{" ||
    ch === "}" ||
    ch === "，" ||
    ch === "；" ||
    ch === "。" ||
    ch === "：" ||
    ch === "（" ||
    ch === "）" ||
    ch === "【" ||
    ch === "】"
  );
}

function httpSchemeLenAt(text: string, idx: number): number {
  const slice8 = text.slice(idx, idx + 8).toLowerCase();
  if (slice8 === "https://") return 8;
  if (slice8.startsWith("http://")) return 7;
  return 0;
}

function isTrailingBoundaryAfterPunct(text: string, afterIdx: number): boolean {
  if (afterIdx >= text.length || httpSchemeLenAt(text, afterIdx) > 0) {
    return true;
  }
  const nextCh = text[afterIdx];
  if (
    isHardUrlStop(nextCh) ||
    nextCh === "'" ||
    nextCh === ")" ||
    nextCh === "]" ||
    nextCh === "}" ||
    nextCh === ">"
  ) {
    return true;
  }
  if (nextCh === "," || nextCh === ";") {
    const afterDelim = afterIdx + 1;
    return (
      afterDelim >= text.length ||
      httpSchemeLenAt(text, afterDelim) > 0 ||
      isHardUrlStop(text[afterDelim])
    );
  }
  return false;
}

function isHostTerminator(ch: string): boolean {
  return ch === "," || ch === ";" || ch === "(" || ch === ")" || ch === "]" || ch === "'";
}

function findSensitiveValueEnd(
  text: string,
  start: number,
  stopAtAmpOrHash: boolean,
  openingSingleQuote: boolean,
): number {
  let parenDepth = 0;
  let bracketDepth = 0;
  for (let i = start; i < text.length; i++) {
    const ch = text[i];
    if (isHardUrlStop(ch)) return i;
    if (stopAtAmpOrHash && (ch === "&" || ch === "#")) return i;
    if (ch === "'") {
      if (openingSingleQuote && isTrailingBoundaryAfterPunct(text, i + 1)) return i;
    } else if (ch === "," || ch === ";") {
      if (isTrailingBoundaryAfterPunct(text, i + 1)) return i;
    } else if (ch === "(") {
      parenDepth += 1;
    } else if (ch === ")") {
      if (parenDepth > 0) parenDepth -= 1;
      else if (isTrailingBoundaryAfterPunct(text, i + 1)) return i;
    } else if (ch === "[") {
      bracketDepth += 1;
    } else if (ch === "]") {
      if (bracketDepth > 0) bracketDepth -= 1;
      else if (isTrailingBoundaryAfterPunct(text, i + 1)) return i;
    }
  }
  return text.length;
}

/**
 * Character-level RFC 3986 URL redactor aligned with Rust `audit_store::mask_sensitive`:
 * - Handles full RFC 3986 sub-delims in `userinfo` (`user:p'w@host`, `user:p,w@host`) and
 *   in `?query`/`#fragment` (`?token=x,FICTITIOUS_SUFFIX`) without leaking suffixes.
 * - Stops before `\` so JSON-escaped `\"` is NEVER corrupted if invoked on serialized JSON.
 * - Handles comma/semicolon-separated URL lists and proxy-path nested URLs cleanly.
 */
function maskHttpUrls(input: string): string {
  let out = "";
  let cursor = 0;
  while (cursor < input.length) {
    // Find earliest `http://` or `https://` (case-insensitive)
    let found = -1;
    let schemeLen = 0;
    for (let i = cursor; i < input.length; i++) {
      const c = input[i];
      if (c === "h" || c === "H") {
        const len = httpSchemeLenAt(input, i);
        if (len > 0) {
          found = i;
          schemeLen = len;
          break;
        }
      }
    }
    if (found < 0) {
      out += input.slice(cursor);
      break;
    }

    out += input.slice(cursor, found);
    const openingSq = found > 0 && input[found - 1] === "'";
    const authStart = found + schemeLen;

    // Step 1: Bound authority candidate before `/`, `?`, `#`, hard stops, or `,http(s)://` / `;http(s)://`.
    let authLimit = input.length;
    for (let i = authStart; i < input.length; i++) {
      const ch = input[i];
      if (ch === "/" || ch === "?" || ch === "#" || isHardUrlStop(ch)) {
        authLimit = i;
        break;
      }
      if ((ch === "," || ch === ";") && httpSchemeLenAt(input, i + 1) > 0) {
        authLimit = i;
        break;
      }
    }
    const cand = input.slice(authStart, authLimit);
    const atPos = cand.lastIndexOf("@");
    let authEnd = authLimit;
    if (atPos >= 0) {
      const afterAt = cand.slice(atPos + 1);
      const ipv6Skip = afterAt.startsWith("[") ? Math.max(0, afterAt.indexOf("]") + 1) : 0;
      for (let j = ipv6Skip; j < afterAt.length; j++) {
        if (isHostTerminator(afterAt[j])) {
          authEnd = authStart + atPos + 1 + j;
          break;
        }
      }
    } else {
      const ipv6Skip = cand.startsWith("[") ? Math.max(0, cand.indexOf("]") + 1) : 0;
      for (let j = ipv6Skip; j < cand.length; j++) {
        if (isHostTerminator(cand[j])) {
          authEnd = authStart + j;
          break;
        }
      }
    }

    // Step 2: Scan path + query/fragment until true URL end (stopping before nested proxy `http(s)://` in path).
    let end = authEnd;
    if (end < input.length && (input[end] === "/" || input[end] === "?" || input[end] === "#")) {
      let sawQf = false;
      let parenDepth = 0;
      let bracketDepth = 0;
      end = input.length;
      for (let i = authEnd; i < input.length; i++) {
        const ch = input[i];
        if (!sawQf && httpSchemeLenAt(input, i) > 0) {
          end = i;
          break;
        }
        if (isHardUrlStop(ch)) {
          end = i;
          break;
        }
        if (!sawQf && (ch === "?" || ch === "#")) {
          sawQf = true;
          continue;
        }
        if (ch === "'") {
          if (openingSq && isTrailingBoundaryAfterPunct(input, i + 1)) {
            end = i;
            break;
          }
        } else if (ch === "," || ch === ";") {
          if (isTrailingBoundaryAfterPunct(input, i + 1)) {
            end = i;
            break;
          }
        } else if (ch === "(") {
          parenDepth += 1;
        } else if (ch === ")") {
          if (parenDepth > 0) parenDepth -= 1;
          else if (isTrailingBoundaryAfterPunct(input, i + 1)) {
            end = i;
            break;
          }
        } else if (ch === "[") {
          bracketDepth += 1;
        } else if (ch === "]") {
          if (bracketDepth > 0) bracketDepth -= 1;
          else if (isTrailingBoundaryAfterPunct(input, i + 1)) {
            end = i;
            break;
          }
        }
      }
    }

    out += "https://***";
    cursor = end;
  }
  return out;
}

const SENSITIVE_PARAMS = [
  "access_token=",
  "api_key=",
  "apikey=",
  "password=",
  "signature=",
  "secret=",
  "token=",
  "auth=",
  "key=",
  "sig=",
];

function maskStandaloneQueryAndBearer(input: string): string {
  // 1. Mask `Bearer <token>` (case-insensitive, comma/semicolon/multi-space safe inside tokens).
  let out = input;
  let searchFrom = 0;
  while (searchFrom < out.length) {
    const idx = out.slice(searchFrom).toLowerCase().indexOf("bearer ");
    if (idx < 0) break;
    const abs = searchFrom + idx;
    let valStart = abs + "bearer ".length;
    while (valStart < out.length && (out[valStart] === " " || out[valStart] === "\t")) {
      valStart += 1;
    }
    const openingSq = abs > 0 && out[abs - 1] === "'";
    const valEnd = findSensitiveValueEnd(out, valStart, false, openingSq);
    if (valEnd > valStart) {
      out = out.slice(0, valStart) + "***" + out.slice(valEnd);
      searchFrom = valStart + 3;
    } else {
      searchFrom = valStart;
    }
  }

  // 2. Mask standalone `?token=...` / `&api_key=...` / `#sig=...` values.
  for (const param of SENSITIVE_PARAMS) {
    let pos = 0;
    while (pos < out.length) {
      const rel = out.slice(pos).toLowerCase().indexOf(param);
      if (rel < 0) break;
      const abs = pos + rel;
      const valStart = abs + param.length;
      const prevCh = abs > 0 ? out[abs - 1] : "";
      if (prevCh === "?" || prevCh === "&" || prevCh === "#") {
        const openingSq = abs >= 2 && out[abs - 2] === "'";
        const valEnd = findSensitiveValueEnd(out, valStart, true, openingSq);
        if (valEnd > valStart) {
          out = out.slice(0, valStart) + "***" + out.slice(valEnd);
          pos = valStart + 3;
          continue;
        }
      }
      pos = valStart;
    }
  }

  return out;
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

  masked = masked
    // Pass 1: separator-terminated user directory segments (handles spaces & apostrophes,
    // e.g. `C:\Users\John O'Connor\AppData`, JSON-escaped `C:\\Users\\John Doe\\AppData`,
    // `/Users/Jane O'Neill/Library`) without crossing into another path or clause.
    .replace(
      /([A-Za-z]:\\{1,2}Users\\{1,2})[^\\/:"*?<>|\r\n\t;,，；。：（）【】]+(?=\\)/gi,
      "$1***",
    )
    .replace(
      /(\\{0,1}\/(?:Users|home)\\{0,1}\/)[^/\\:"*?<>|\r\n\t;,，；。：（）【】]+(?=(?:\\)?\/)/gi,
      "$1***",
    )
    // Pass 2a: double-quoted paths ending directly at the username (`"C:\\Users\\John Doe"`).
    .replace(/("[A-Za-z]:\\{1,2}Users\\{1,2})[^\\/:"*?<>|\r\n\t]+(?=")/gi, "$1***")
    .replace(/("\\{0,1}\/(?:Users|home)\\{0,1}\/)[^/\\:"*?<>|\r\n\t]+(?=")/gi, "$1***")
    // Pass 2b: single-quoted paths ending directly at the username (`failed to open 'C:\Users\Test Surname'`,
    // `'C:\Users\D'Élodie Martin'`, preserving Unicode inner apostrophes while stopping at closing quote).
    .replace(
      /('[A-Za-z]:\\{1,2}Users\\{1,2})(?:[^\\/:"*?<>|\r\n\t']|'(?=[\p{L}\p{N}]))+(?=')/giu,
      "$1***",
    )
    .replace(
      /('\\{0,1}\/(?:Users|home)\\{0,1}\/)(?:[^/\\:"*?<>|\r\n\t']|'(?=[\p{L}\p{N}]))+(?=')/giu,
      "$1***",
    )
    // Pass 2c: unquoted path ending directly at the username at end-of-line / end-of-string,
    // clause punctuation (`,`, `;`, `，；。：`), whitespace before an HTTP(S) URL (`\s+https?://`),
    // or error-reason colon (`:` NOT followed by `\` or `/`, e.g. `无法规范化路径 C:\Users\Test Surname: Access is denied.`,
    // `failed to open C:\Users\Test Surname, retry`, `C:\Users\Test Surname https://example.com/v1/test`)
    // without crossing into another drive path or URL.
    .replace(
      /([A-Za-z]:\\{1,2}Users\\{1,2})(?:[^\\/:"*?<>|\r\n\t;,，；。：（）【】']|'(?=[\p{L}\p{N}]))+?(?=(?:[,;，；。：]|:(?![\\/])|\s+https?:\/\/|\t|\r?\n|$))/giu,
      "$1***",
    )
    .replace(
      /(\\{0,1}\/(?:Users|home)\\{0,1}\/)(?:[^/\\:"*?<>|\r\n\t;,，；。：（）【】']|'(?=[\p{L}\p{N}]))+?(?=(?:[,;，；。：]|:(?![\\/])|\s+https?:\/\/|\t|\r?\n|$))/giu,
      "$1***",
    )
    // Pass 3: unquoted trailing fallback (preserves Unicode inner apostrophes like `O'Connor` / `D'Élodie`
    // while stopping at whitespace, closing single quotes, or punctuation).
    .replace(
      /([A-Za-z]:\\{1,2}Users\\{1,2})(?:[^\\/\s:"*?<>|，,;；：)）\]}'\r\n]|'(?=[\p{L}\p{N}]))+/giu,
      "$1***",
    )
    .replace(
      /(\\{0,1}\/(?:Users|home)\\{0,1}\/)(?:[^/\\\s:"*?<>|，,;；：)）\]}'\r\n]|'(?=[\p{L}\p{N}]))+/giu,
      "$1***",
    );

  masked = maskHttpUrls(masked);
  masked = maskStandaloneQueryAndBearer(masked);
  return masked.replace(/\b(?:sk-[A-Za-z0-9_-]{6,}|AIza[0-9A-Za-z_-]{8,})\b/g, "***");
}

function maskJsonLeafStrings(value: unknown, secrets: string[]): unknown {
  if (typeof value === "string") {
    return value.length === 0 ? "" : maskSensitive(value, true, secrets);
  }
  if (Array.isArray(value)) {
    return value.map((item) => maskJsonLeafStrings(item, secrets));
  }
  if (value && typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value)) {
      out[k] = maskJsonLeafStrings(v, secrets);
    }
    return out;
  }
  return value;
}

/**
 * Structurally mask every string leaf inside a JSON payload and re-serialize cleanly so
 * exported/copied privacy JSON is GUARANTEED to remain valid `JSON.parse()`-able JSON even
 * when notes contain quoted URLs (`GET "https://service.example/v1" failed`) or escapes.
 */
export function maskSensitiveJson(
  jsonText: string,
  privacyMode: boolean,
  secrets: string[] = [],
): string {
  if (!privacyMode) return jsonText;
  try {
    const parsed: unknown = JSON.parse(jsonText);
    return JSON.stringify(maskJsonLeafStrings(parsed, secrets), null, 2);
  } catch {
    return maskSensitive(jsonText, true, secrets);
  }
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
