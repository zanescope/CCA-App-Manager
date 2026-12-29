/**
 * Stable machine error-code classification and dual-layer user copy for desktop banners.
 *
 * Keeps primary UI copy concise, localized, and actionable while tucking raw Rust / OS /
 * PowerShell diagnostic text into a collapsible `detail` disclosure (never dumping raw
 * low-level errors as the primary headline).
 *
 * SPDX-License-Identifier: AGPL-3.0-only
 */

import type { ErrorCode } from "./ipc/generated";

export type FailureCode = ErrorCode;

export interface FailureSurface {
  code: FailureCode;
  message: string;
  detail: string | null;
  recoverable: boolean;
}

const FAILURE_COPY: Record<FailureCode, string> = {
  process_running: "目标客户端仍在运行，请先完全退出后再重试。",
  operation_busy: "另一个操作正在占用该安装目录，请等待完成后重试。",
  operation_cancelled: "操作已取消。",
  install_id_conflict: "安装标识已绑定到其他安装目录，已保留原有登记与恢复记录。",
  l4_confirmation_required: "删除 L4 用户配置与聊天记录前，需要先勾选二次确认。",
  manual_review_required: "检测到未完成或需人工核查的历史状态，已保留现场未做覆盖。",
  signature_failed: "应用签名校验未通过，为保护系统安全已中止本次操作。",
  integrity_mismatch: "安装包或关键文件完整性校验未通过，请核对文件后重试。",
  unsafe_path: "目标路径存在符号链接或不在受信任目录范围内，已拦截操作。",
  permission: "缺少读写目标目录的权限，请检查目录归属或改选可写路径。",
  credential_store_full: "系统凭据库空间不足，无法保存连接数据。请释放凭据库空间后重试。",
  credential_store_unavailable: "系统凭据库不可用，请检查解锁状态和访问权限后重试。",
  timeout: "操作超时，请稍后重试。如涉及网络请求，请检查网络或代理设置。",
  network: "网络请求失败或重定向被安全策略拦截，请检查网络后重试。",
  precondition_failed: "当前安装状态不满足操作前提，请刷新扫描或查看详情。",
  unknown: "操作未能完成，请展开技术详情排查后重试。",
};

// Credential diagnostics may contain private data. Use only the public code,
// including for the technical detail of a serialized status banner.
export function credentialStoreError(code: string | null): string | null {
  return code === "credential_store_full" || code === "credential_store_unavailable"
    ? FAILURE_COPY[code]
    : null;
}

const NON_RECOVERABLE_BY_RETRY = new Set<FailureCode>([
  "signature_failed",
  "unsafe_path",
]);

const KNOWN_FAILURE_CODES = new Set<FailureCode>(Object.keys(FAILURE_COPY) as FailureCode[]);

function readFailureCode(value: unknown): FailureCode | null {
  if (typeof value !== "string") return null;
  return KNOWN_FAILURE_CODES.has(value as FailureCode) ? value as FailureCode : "unknown";
}

function extractStructuredError(cause: unknown): { code: FailureCode | null; raw: string } {
  if (typeof cause === "string") {
    const trimmed = cause.trim();
    if (trimmed.startsWith("{") && trimmed.endsWith("}")) {
      try {
        const parsed = JSON.parse(trimmed) as { code?: unknown; message?: unknown };
        if (typeof parsed.message === "string") {
          const code = readFailureCode(parsed.code);
          return { code, raw: parsed.message.trim() };
        }
      } catch {
        // Fall through to plain string.
      }
    }
    return { code: null, raw: trimmed };
  }
  if (cause && typeof cause === "object") {
    const obj = cause as { code?: unknown; message?: unknown };
    const code = readFailureCode(obj.code);
    if (typeof obj.message === "string") {
      return { code, raw: obj.message.trim() };
    }
  }
  return { code: null, raw: String(cause ?? "").trim() };
}

/**
 * Serialize any thrown Tauri IPC error (including structured `{ code, message }` `IpcError`
 * objects, `Error` instances, or plain strings) for status banners. Preserve structured
 * error codes, replacing private credential diagnostics with their public guidance.
 */
export function serializeErrorForBanner(cause: unknown): string {
  const obj = cause && typeof cause === "object" ? cause as { code?: unknown; message?: unknown } : null;
  const code = obj ? readFailureCode(obj.code) : extractStructuredError(cause).code;
  const safeMessage = credentialStoreError(code);
  if (safeMessage) return JSON.stringify({ code, message: safeMessage });
  if (obj) {
    if (typeof obj.message === "string") {
      if (code !== null) {
        return JSON.stringify({ code, message: obj.message });
      }
      return obj.message.trim() || (cause instanceof Error ? cause.name : "");
    }
    try {
      return JSON.stringify(cause);
    } catch {
      return String(cause);
    }
  }
  return String(cause ?? "").trim();
}

export function formatFailureBanner(actionPrefix: string, cause: unknown): string {
  return `${actionPrefix}：${serializeErrorForBanner(cause)}`;
}

/** Compatibility for legacy plain text. Structured IPC responses carry their own code. */
export function classifyFailureCode(raw: string): FailureCode {
  const lower = raw.toLowerCase();
  if (/未能关闭目标进程/.test(raw) && /权限不足|系统拒绝|拒绝访问/.test(raw)) {
    return "permission";
  }
  if (
    /窗口已关闭，后台进程|关闭期间出现了新的目标进程|目标窗口尚未退出|无法确认同名进程的安装位置|仍有目标进程未能自动关闭/.test(raw) ||
    raw.includes("正在运行") ||
    raw.includes("请先完全退出") ||
    (lower.includes("process") && raw.includes("退出"))
  ) {
    return "process_running";
  }
  if (
    raw.includes("被占用") ||
    raw.includes("目标目录已锁定") ||
    lower.includes("target directory is locked") ||
    lower.includes("locked by another process") ||
    lower.includes("targetlocked")
  ) {
    return "operation_busy";
  }
  if (raw.includes("安装标识") && (raw.includes("已绑定到其他") || raw.includes("复用"))) {
    return "install_id_conflict";
  }
  if (raw.includes("L4") && (raw.includes("二次确认") || raw.includes("确认"))) {
    return "l4_confirmation_required";
  }
  if (
    raw.includes("人工核查") ||
    raw.includes("人工处理") ||
    raw.includes("未解决事务") ||
    lower.includes("recovery_blocked") ||
    lower.includes("manualreview")
  ) {
    return "manual_review_required";
  }
  if (
    raw.includes("Authenticode") ||
    raw.includes("Gatekeeper") ||
    raw.includes("codesign") ||
    raw.includes("签名") ||
    lower.includes("signature")
  ) {
    return "signature_failed";
  }
  if (
    raw.includes("SHA-256") ||
    raw.includes("摘要不匹配") ||
    raw.includes("完整性校验失败") ||
    lower.includes("integrity mismatch") ||
    lower.includes("checksum")
  ) {
    return "integrity_mismatch";
  }
  if (
    raw.includes("符号链接") ||
    raw.includes("重解析点") ||
    raw.includes("白名单") ||
    raw.includes("路径越界") ||
    lower.includes("unsafe path") ||
    lower.includes("symlink")
  ) {
    return "unsafe_path";
  }
  if (
    lower.includes("permission denied") ||
    lower.includes("access is denied") ||
    raw.includes("权限") ||
    raw.includes("拒绝访问")
  ) {
    return "permission";
  }
  if (
    lower.includes("timed out") ||
    lower.includes("exceeded total timeout") ||
    lower.includes("stalled") ||
    raw.includes("超时")
  ) {
    return "timeout";
  }
  if (
    lower.includes("reqwest") ||
    lower.includes("redirect") ||
    raw.includes("网络") ||
    raw.includes("重定向被拦截")
  ) {
    return "network";
  }
  if (
    raw.includes("前置条件") ||
    raw.includes("已拒绝") ||
    raw.includes("已阻止") ||
    lower.includes("unverifiedversionchange") ||
    lower.includes("baselineblocked")
  ) {
    return "precondition_failed";
  }
  return "unknown";
}

const interruptedSignature = /^(?:关闭汉化前核对原版[：:]\s*)?官方签名检查暂未完成/;

export function resolveFailure(cause: unknown, actionPrefix?: string): FailureSurface {
  const { code: structuredCode, raw } = extractStructuredError(cause);
  if (
    (structuredCode === null || structuredCode === "precondition_failed") &&
    interruptedSignature.test(raw)
  ) {
    const message = "官方签名检查暂未完成，请稍后重试。";
    return {
      code: "precondition_failed",
      message: actionPrefix ? `${actionPrefix}：${message}` : message,
      detail: raw,
      recoverable: true,
    };
  }
  if (
    (structuredCode === null || structuredCode === "precondition_failed") &&
    /^ambiguous enable_i18n usage \([1-9]\d* unrecognized occurrences\); refusing to patch$/.test(raw)
  ) {
    const reason = "无法确认此版本 Codex 的语言开关，已停止汉化。请查看「版本兼容性」。";
    return {
      code: "precondition_failed",
      message: actionPrefix ? `${actionPrefix}：${reason}` : reason,
      detail: raw,
      recoverable: false,
    };
  }
  const code = structuredCode ?? classifyFailureCode(raw);
  if (code === "process_running" && actionPrefix?.startsWith("关闭 ")) {
    const client = actionPrefix.slice(3).replace(/ 失败$/, "");
    const reason = raw.includes("无法确认同名进程")
      ? "无法确认同名进程属于此安装，未对它执行关闭操作。"
      : raw.includes("关闭期间出现了新的目标进程")
        ? "退出时检测到新进程，请检查是否有程序重新启动了客户端。"
        : raw.includes("窗口已关闭")
          ? "窗口已关闭，后台进程还未退出。请稍后重试。"
          : "尚未完全退出，请检查客户端是否有待确认的提示。";
    return { code, message: client + " " + reason, detail: raw, recoverable: true };
  }
  let baseMessage = FAILURE_COPY[code];
  if (code === "operation_busy" && /\bop=connection-(?:library|read)\b/.test(raw)) {
    baseMessage = "管理器正在处理连接配置，请稍后重试当前操作。";
  } else if (code === "permission" && /(?:未能关闭目标进程|疑似目标进程正在运行)/.test(raw)) {
    baseMessage = raw.includes("疑似目标进程")
      ? "无法确认进程所属的安装位置。请从客户端退出后重试。"
      : "系统拒绝了关闭进程的请求。请从客户端退出后重试。";
  } else if (code === "permission" && actionPrefix?.startsWith("关闭 ")) {
    baseMessage = "退出流程遇到访问限制，请核对技术详情后重试。";
  } else if (code === "permission" && raw.includes("已取消管理员权限授权")) {
    baseMessage = "已取消管理员权限授权（UAC），请允许提权后重试，或改选「便携安装」。";
  } else if (code === "permission" && raw.includes("内置 Administrator")) {
    baseMessage = "Windows 限制在内置 Administrator 账户下部署 MSIX 系统包，建议改选「便携安装」。";
  } else if (code === "permission" && raw.includes("Add-AppxPackage")) {
    baseMessage = "安装 MSIX 系统包需要管理员权限，请允许提权后重试，或改选「便携安装」。";
  }
  const message = actionPrefix ? `${actionPrefix}：${baseMessage}` : baseMessage;
  const detail = raw && raw !== baseMessage && raw !== message && !credentialStoreError(code) ? raw : null;
  return {
    code,
    message,
    detail,
    recoverable: !NON_RECOVERABLE_BY_RETRY.has(code),
  };
}

/**
 * Extract concrete process image names from a `process_running` failure message
 * (e.g. `检测到目标进程正在运行（Antigravity.exe）...` -> `["Antigravity.exe"]`).
 */
export function extractRunningProcessNames(cause: unknown): string[] {
  const surface = resolveFailure(cause);
  const raw = surface.detail ?? surface.message;
  const match = raw.match(/检测到目标进程正在运行[（(]([^）)]+)[）)]/);
  if (!match) return [];
  return match[1]
    .split(/[、,，]/)
    .map((item) => item.trim())
    .filter(Boolean);
}

/**
 * Whether a `process_running` error indicates that only windowless background processes
 * (e.g. tray residents or orphaned sidecar runtimes) remain active.
 */
export function isBackgroundOnlyProcessError(cause: unknown): boolean {
  const surface = resolveFailure(cause);
  const raw = surface.detail ?? surface.message;
  return raw.includes("后台无窗口进程");
}

/**
 * Whether an error represents an `UnverifiedVersionChange` baseline refusal that can be resolved
 * by explicitly accepting the new version as a local baseline (`accept_unverified_version`).
 */
export function isUnverifiedVersionChangeError(cause: unknown): boolean {
  const surface = resolveFailure(cause);
  const raw = `${surface.detail ?? ""} ${surface.message}`;
  const lower = raw.toLowerCase();
  return lower.includes("unverifiedversionchange") || raw.includes("未通过官方来源验签");
}

/**
 * Whether an error carries the structured `signature_failed` code (e.g. signer cert mismatch or
 * verification error, as opposed to an unsigned / unpinned binary).
 */
export function isSignatureFailedError(cause: unknown): boolean {
  return resolveFailure(cause).code === "signature_failed";
}

/**
 * Infer the managed desktop client from a `process_running` failure so generic banners
 * can offer a targeted close action without guessing unrelated apps.
 */
export function inferClientFromProcessError(
  cause: unknown,
): "claude" | "codex" | "antigravity" | null {
  // The user already requested shutdown. A second close-only prompt cannot
  // resume their original operation or identify an unverified process.
  if (typeof cause === "string" && /^关闭 [^：:\n]+失败[：:]/.test(cause)) return null;
  const surface = resolveFailure(cause);
  const names = extractRunningProcessNames(cause).map((name) => name.toLowerCase());
  const hay = `${names.join(" ")} ${surface.message} ${surface.detail ?? ""}`.toLowerCase();
  if (hay.includes("antigravity")) return "antigravity";
  if (hay.includes("claude") || hay.includes("cowork-svc")) return "claude";
  if (hay.includes("codex") || hay.includes("chatgpt.exe")) return "codex";
  return null;
}

/**
 * Inspect a status banner string: if it reports a failure (`...失败：...`), split it into a
 * concise localized primary headline plus optional collapsible technical detail.
 */
export function parseStatusBanner(statusMessage: string): {
  isError: boolean;
  primary: string;
  detail: string | null;
  code: FailureCode | null;
} {
  const info = { isError: false, primary: statusMessage, detail: null, code: null };
  const match = statusMessage.match(/^([^：:\n]+)[：:]\s*([\s\S]+)$/);
  if (!match) return info;
  const [, prefix, rawDetail] = match;
  const action = prefix.match(/^(.{2,24})失败$/)?.[1];
  // A portable copy can finish before localization is cancelled, leaving a retry hint as the prefix.
  const portableRetry = prefix === "环境已就绪，请重试一键汉化";
  if (!action && !portableRetry && !rawDetail.startsWith("{")) return info;
  const surface = resolveFailure(rawDetail, prefix);
  if (surface.code === "operation_cancelled") {
    return {
      isError: false,
      primary: action ? `${action}已取消。` : FAILURE_COPY.operation_cancelled,
      detail: null,
      code: surface.code,
    };
  }
  if (!action && !(portableRetry && surface.code === "precondition_failed" &&
      interruptedSignature.test(surface.detail ?? ""))) return info;
  return {
    isError: true,
    primary: surface.message,
    detail: surface.detail,
    code: surface.code,
  };
}
