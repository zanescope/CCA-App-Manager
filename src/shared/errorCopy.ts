/**
 * Stable machine error-code classification and dual-layer user copy for desktop banners.
 *
 * Keeps primary UI copy concise, localized, and actionable while tucking raw Rust / OS /
 * PowerShell diagnostic text into a collapsible `detail` disclosure (never dumping raw
 * low-level errors as the primary headline).
 *
 * SPDX-License-Identifier: AGPL-3.0-only
 */

export type FailureCode =
  | "process_running"
  | "operation_busy"
  | "install_id_conflict"
  | "l4_confirmation_required"
  | "manual_review_required"
  | "signature_failed"
  | "integrity_mismatch"
  | "unsafe_path"
  | "permission"
  | "timeout"
  | "network"
  | "precondition_failed"
  | "unknown";

export interface FailureSurface {
  code: FailureCode;
  message: string;
  detail: string | null;
  recoverable: boolean;
}

const FAILURE_COPY: Record<FailureCode, string> = {
  process_running: "目标客户端仍在运行，请先完全退出后再重试。",
  operation_busy: "另一个操作正在占用该安装目录，请等待完成后重试。",
  install_id_conflict: "安装标识已绑定到其他安装目录，已保留原有登记与恢复记录。",
  l4_confirmation_required: "删除 L4 用户配置与聊天记录前，需要先勾选二次确认。",
  manual_review_required: "检测到未完成或需人工核查的历史状态，已保留现场未做覆盖。",
  signature_failed: "应用签名校验未通过，为保护系统安全已中止本次操作。",
  integrity_mismatch: "安装包或关键文件完整性校验未通过，请核对文件后重试。",
  unsafe_path: "目标路径存在符号链接或不在受信任目录范围内，已拦截操作。",
  permission: "缺少读写目标目录的权限，请检查目录归属或改选可写路径。",
  timeout: "网络连接超时，请检查网络或代理设置后重试。",
  network: "网络请求失败或重定向被安全策略拦截，请检查网络后重试。",
  precondition_failed: "当前安装状态不满足操作前提，请刷新扫描或查看详情。",
  unknown: "操作未能完成，请展开技术详情排查后重试。",
};

const NON_RECOVERABLE_BY_RETRY = new Set<FailureCode>([
  "signature_failed",
  "unsafe_path",
]);

function extractRawText(cause: unknown): string {
  if (typeof cause === "string") {
    return cause.trim();
  }
  if (cause instanceof Error) {
    return cause.message.trim();
  }
  if (cause && typeof cause === "object" && "message" in cause) {
    const msg = (cause as { message?: unknown }).message;
    if (typeof msg === "string") {
      return msg.trim();
    }
  }
  return String(cause ?? "").trim();
}

export function classifyFailureCode(raw: string): FailureCode {
  const lower = raw.toLowerCase();
  if (raw.includes("正在运行") || raw.includes("请先完全退出") || (lower.includes("process") && raw.includes("退出"))) {
    return "process_running";
  }
  if (raw.includes("被占用") || raw.includes("目标目录已锁定") || lower.includes("targetlocked")) {
    return "operation_busy";
  }
  if (raw.includes("安装标识") && (raw.includes("已绑定到其他") || raw.includes("复用"))) {
    return "install_id_conflict";
  }
  if (raw.includes("L4") && (raw.includes("二次确认") || raw.includes("确认"))) {
    return "l4_confirmation_required";
  }
  if (raw.includes("人工核查") || raw.includes("人工处理") || raw.includes("未解决事务")) {
    return "manual_review_required";
  }
  if (
    raw.includes("Authenticode") ||
    raw.includes("Gatekeeper") ||
    raw.includes("codesign") ||
    raw.includes("签名")
  ) {
    return "signature_failed";
  }
  if (raw.includes("SHA-256") || raw.includes("摘要不匹配") || raw.includes("完整性校验失败")) {
    return "integrity_mismatch";
  }
  if (raw.includes("符号链接") || raw.includes("白名单") || raw.includes("路径越界")) {
    return "unsafe_path";
  }
  if (lower.includes("permission denied") || raw.includes("权限") || raw.includes("拒绝访问")) {
    return "permission";
  }
  if (lower.includes("timed out") || raw.includes("超时")) {
    return "timeout";
  }
  if (lower.includes("reqwest") || raw.includes("网络") || raw.includes("重定向被拦截")) {
    return "network";
  }
  if (raw.includes("前置条件") || raw.includes("已拒绝") || raw.includes("已阻止")) {
    return "precondition_failed";
  }
  return "unknown";
}

export function resolveFailure(cause: unknown, actionPrefix?: string): FailureSurface {
  const raw = extractRawText(cause);
  const code = classifyFailureCode(raw);
  const baseMessage = FAILURE_COPY[code];
  const message = actionPrefix ? `${actionPrefix}：${baseMessage}` : baseMessage;
  const detail = raw && raw !== baseMessage && raw !== message ? raw : null;
  return {
    code,
    message,
    detail,
    recoverable: !NON_RECOVERABLE_BY_RETRY.has(code),
  };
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
  const match = statusMessage.match(/^([^：:\n]{2,24}失败)[：:]\s*([\s\S]+)$/);
  if (!match) {
    return { isError: false, primary: statusMessage, detail: null, code: null };
  }
  const [, prefix, rawDetail] = match;
  const surface = resolveFailure(rawDetail, prefix);
  return {
    isError: true,
    primary: surface.message,
    detail: surface.detail,
    code: surface.code,
  };
}
