import { credentialStoreError } from "../../shared/errorCopy";

// IPC messages can include operating-system diagnostics. Only stable error codes
// and explicitly allowlisted precondition reasons participate in the UI.
const PRECONDITION_MESSAGES: Record<string, string> = {
  "配置在预览后发生变化，请重新预览或核对未决切换。":
    "本地配置与上次记录不一致。请退出客户端，刷新状态后重新选择配置。",
  "管理员配置接管了 Claude Desktop，或系统无法确认本地配置的优先级。":
    "请检查 Claude Desktop 的管理员配置是否允许切换本地线路。",
};

const PRECONDITION_REASONS: Record<string, string> = {
  config_drift: "本地配置与上次记录不一致。请退出客户端，刷新状态后重新选择配置。",
  managed_desktop: "请检查 Claude Desktop 的管理员配置是否允许切换本地线路。",
};

function parseError(cause: unknown) {
  let data = cause;
  if (typeof data === "string") {
    try { data = JSON.parse(data); } catch { data = null; }
  }
  return data;
}

export function errorCodeOf(cause: unknown): string | null {
  const data = parseError(cause);
  const code = data && typeof data === "object" && "code" in data ? data.code : null;
  return typeof code === "string" ? code : null;
}

export function operationError(cause: unknown): string {
  const code = errorCodeOf(cause);
  const storeError = credentialStoreError(code);
  if (storeError) return storeError;
  switch (code) {
    case "process_running": return "请完全退出目标客户端及其命令行进程后重试。";
    case "operation_busy": return "客户端配置正被其他操作使用，请稍后重试。";
    case "operation_cancelled": return "操作已取消。";
    case "timeout": return "接口连接超时，请检查网络或代理设置后重试。";
    case "network": return "无法连接到接口地址，请检查域名、网络或代理设置。";
    case "permission": return "无法访问本机配置或凭据库，请核对权限后重试。";
    case "unsafe_path": return "客户端配置位置未通过安全检查，请核对本机配置目录。";
    case "manual_review_required": return "客户端存在未决或冲突的配置，请核对状态后恢复。";
    case "precondition_failed": {
      const data = parseError(cause);
      if (data && typeof data === "object") {
        if ("reason" in data && typeof data.reason === "string" && Object.hasOwn(PRECONDITION_REASONS, data.reason)) {
          return PRECONDITION_REASONS[data.reason];
        }
        if ("message" in data && typeof data.message === "string" && Object.hasOwn(PRECONDITION_MESSAGES, data.message)) {
          return PRECONDITION_MESSAGES[data.message];
        }
      }
      return "请核对服务商授权、配置和凭据，然后重试。";
    }
    default: return "本次操作未完成，请核对客户端状态后重试。";
  }
}
